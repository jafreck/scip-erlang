use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use scip_erlang::elp::ExportOptions;
use scip_erlang::glean::{Facts, ReadOptions};
use scip_erlang::index::{IndexOptions, build, write_atomic};
use scip_erlang::symbols::SymbolOptions;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Index an Erlang project using ELP's semantic analysis.
    Index(IndexArgs),
}

#[derive(Args)]
struct IndexArgs {
    /// Project directory or explicit ELP build_info.json.
    #[arg(long, default_value = ".")]
    project: PathBuf,

    /// Output path (defaults to <project-root>/index.scip; relative paths resolve against the current directory).
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// ELP executable (tested with release 2026-11-30).
    #[arg(long, default_value = "elp")]
    elp: PathBuf,

    /// Path to the `erl` executable forwarded to ELP.
    #[arg(long, conflicts_with = "from_glean")]
    erl: Option<PathBuf>,

    /// Path to the `escript` executable forwarded to ELP.
    #[arg(long, conflicts_with = "from_glean")]
    escript: Option<PathBuf>,

    /// Maximum time in seconds to wait for ELP before aborting.
    #[arg(long, value_name = "SECONDS", conflicts_with = "from_glean", value_parser = positive_seconds)]
    timeout: Option<Duration>,

    /// Convert a saved erlang.2 Glean export instead of invoking ELP.
    #[arg(long, conflicts_with = "elp")]
    from_glean: Option<PathBuf>,

    /// Fail on unrecognized ELP Glean predicates instead of warning and skipping them.
    #[arg(long)]
    strict_schema: bool,

    /// Fail instead of falling back to raw ELP spans when identifier narrowing cannot locate a token.
    #[arg(long)]
    strict_spans: bool,

    /// Proceed with a warning when ELP reports per-file indexing errors instead of aborting.
    #[arg(long, conflicts_with = "from_glean")]
    allow_partial: bool,

    /// Exclude relative paths or glob patterns (e.g. `test/`, `**/*_SUITE.erl`); repeatable.
    #[arg(long, value_name = "PATTERN")]
    exclude: Vec<String>,

    /// Package version for an OTP application; repeat for multiple applications (overrides auto-discovered versions).
    #[arg(long, value_name = "APP=VERSION", value_parser = application_version)]
    application_version: Vec<(String, String)>,

    /// Default package version for Erlang/OTP standard applications (e.g. `27.3`).
    #[arg(long, value_name = "VERSION")]
    otp_version: Option<String>,

    /// Disable automatic version discovery from `.app.src`, `.app`, and `rebar.lock`.
    #[arg(long)]
    no_auto_versions: bool,

    /// Name otherwise unknown owning applications; prefer configuring ELP correctly.
    #[arg(long)]
    application_name: Option<String>,
}

fn positive_seconds(value: &str) -> std::result::Result<Duration, String> {
    let seconds: u64 = value
        .parse()
        .map_err(|_| "expected a positive integer number of seconds".to_string())?;
    if seconds == 0 {
        return Err("timeout must be greater than zero".into());
    }
    Ok(Duration::from_secs(seconds))
}

fn validate_cli_component(label: &str, value: &str) -> std::result::Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if value != value.trim() {
        return Err(format!(
            "{label} must not have leading or trailing whitespace"
        ));
    }
    if value == "." {
        return Err(format!(
            "{label} must not be '.' (reserved SCIP empty placeholder)"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{label} must not contain control characters"));
    }
    Ok(())
}

fn application_version(value: &str) -> std::result::Result<(String, String), String> {
    let (application, version) = value.split_once('=').ok_or("expected APP=VERSION")?;
    validate_cli_component("application", application)?;
    validate_cli_component("version", version)?;
    Ok((application.into(), version.into()))
}

fn resolve_executable(path: PathBuf, flag: &str) -> Result<PathBuf> {
    if path.is_absolute() || path.components().count() == 1 {
        Ok(path)
    } else {
        path.canonicalize()
            .with_context(|| format!("cannot resolve relative {flag} executable"))
    }
}

fn protect_input(output: &Path, input: &Path) -> Result<()> {
    if output.exists() {
        ensure!(
            output.canonicalize()? != input.canonicalize()?,
            "refusing to overwrite input {}",
            input.display()
        );
    }
    Ok(())
}

fn run(args: IndexArgs) -> Result<()> {
    let project = args
        .project
        .canonicalize()
        .context("cannot resolve --project")?;
    let root = if project.is_dir() {
        project.clone()
    } else {
        project
            .parent()
            .context("project manifest has no parent")?
            .to_owned()
    };
    let output = match args.output {
        Some(path) if path.is_absolute() => path,
        Some(path) => std::env::current_dir()
            .context("cannot resolve current working directory")?
            .join(path),
        None => root.join("index.scip"),
    };
    let mut cli_versions = BTreeMap::new();
    for (application, version) in args.application_version {
        ensure!(
            cli_versions
                .insert(application.clone(), version.clone())
                .is_none(),
            "duplicate --application-version for {application}"
        );
    }
    if let Some(otp_version) = &args.otp_version {
        validate_cli_component("--otp-version", otp_version)
            .map_err(|msg| anyhow::anyhow!("{msg}"))?;
    }
    if let Some(application) = &args.application_name {
        validate_cli_component("--application-name", application)
            .map_err(|msg| anyhow::anyhow!("{msg}"))?;
    }
    let read_options = ReadOptions {
        strict_schema: args.strict_schema,
    };
    let facts = match args.from_glean {
        Some(path) => {
            protect_input(&output, &path)?;
            Facts::read_with_options(
                File::open(&path)
                    .with_context(|| format!("cannot open saved Glean facts {}", path.display()))?,
                read_options,
            )?
        }
        None => {
            let executable = resolve_executable(args.elp, "--elp")?;
            let erl = args
                .erl
                .map(|path| resolve_executable(path, "--erl"))
                .transpose()?;
            let escript = args
                .escript
                .map(|path| resolve_executable(path, "--escript"))
                .transpose()?;
            scip_erlang::elp::export_with_options(
                &executable,
                &project,
                &root,
                &ExportOptions {
                    erl,
                    escript,
                    timeout: args.timeout,
                    allow_partial: args.allow_partial,
                    read: read_options,
                },
            )?
        }
    };
    // Discover versions AFTER ELP runs so dependencies fetched by Rebar3 into `_build/`
    // or `rebar.lock` are observed identically on the first and subsequent runs.
    let mut versions = if args.no_auto_versions {
        BTreeMap::new()
    } else {
        scip_erlang::versions::discover(&root)?.applications
    };
    versions.extend(cli_versions);
    if project.is_file() {
        protect_input(&output, &project)?;
    }
    let result = build(
        facts,
        &IndexOptions {
            root: root.clone(),
            symbols: SymbolOptions {
                application_versions: versions,
                otp_version: args.otp_version,
                unknown_application: args.application_name,
            },
            exclude: args.exclude,
            strict_spans: args.strict_spans,
        },
    )?;
    write_atomic(&result.index, &output, &root)?;
    for warning in result.warnings {
        eprintln!("warning: {warning}");
    }
    let occurrences: usize = result
        .index
        .documents
        .iter()
        .map(|doc| doc.occurrences.len())
        .sum();
    let definitions: usize = result
        .index
        .documents
        .iter()
        .map(|doc| doc.symbols.len())
        .sum();
    eprintln!(
        "Indexed {} documents, {definitions} symbols, {occurrences} occurrences, \
         and {} external symbols -> {}",
        result.index.documents.len(),
        result.index.external_symbols.len(),
        output.display()
    );
    Ok(())
}

fn main() -> std::process::ExitCode {
    let Cli { command } = Cli::parse();
    let result = match command {
        Command::Index(args) => run(args),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("scip-erlang: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

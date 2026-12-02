use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use scip_erlang::glean::Facts;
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

    /// Output path, relative to the source root.
    #[arg(short, long, default_value = "index.scip")]
    output: PathBuf,

    /// ELP executable (tested with release 2026-11-30).
    #[arg(long, default_value = "elp")]
    elp: PathBuf,

    /// Convert a saved erlang.2 Glean export instead of invoking ELP.
    #[arg(long, conflicts_with = "elp")]
    from_glean: Option<PathBuf>,

    /// Package version for an OTP application; repeat for multiple applications.
    #[arg(long, value_name = "APP=VERSION", value_parser = application_version)]
    application_version: Vec<(String, String)>,

    /// Name otherwise unknown owning applications; prefer configuring ELP correctly.
    #[arg(long)]
    application_name: Option<String>,
}

fn application_version(value: &str) -> std::result::Result<(String, String), String> {
    let (application, version) = value.split_once('=').ok_or("expected APP=VERSION")?;
    if application.trim().is_empty() || version.trim().is_empty() {
        return Err("application and version must both be nonempty".into());
    }
    Ok((application.into(), version.into()))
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
    let output = root.join(args.output);
    let mut versions = BTreeMap::new();
    for (application, version) in args.application_version {
        ensure!(
            versions.insert(application.clone(), version).is_none(),
            "duplicate --application-version for {application}"
        );
    }
    if let Some(application) = &args.application_name {
        ensure!(
            !application.trim().is_empty(),
            "--application-name must not be empty"
        );
    }
    let facts = match args.from_glean {
        Some(path) => {
            protect_input(&output, &path)?;
            Facts::read(
                File::open(&path)
                    .with_context(|| format!("cannot open saved Glean facts {}", path.display()))?,
            )?
        }
        None => {
            let executable = if args.elp.is_absolute() || args.elp.components().count() == 1 {
                args.elp
            } else {
                args.elp
                    .canonicalize()
                    .context("cannot resolve relative --elp executable")?
            };
            scip_erlang::elp::export(&executable, &project, &root)?
        }
    };
    if project.is_file() {
        protect_input(&output, &project)?;
    }
    let result = build(
        facts,
        &IndexOptions {
            root: root.clone(),
            symbols: SymbolOptions {
                application_versions: versions,
                unknown_application: args.application_name,
            },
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

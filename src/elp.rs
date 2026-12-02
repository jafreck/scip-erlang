use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::glean::{Facts, ReadOptions};

pub const TESTED_ELP_RELEASE: &str = "2026-11-30";

#[derive(Debug, Default)]
pub struct ExportOptions {
    pub erl: Option<PathBuf>,
    pub escript: Option<PathBuf>,
    pub timeout: Option<Duration>,
    pub allow_partial: bool,
    pub read: ReadOptions,
}

#[derive(Debug, Deserialize)]
struct Metrics {
    success: bool,
    files_errored: u64,
    file_count: u64,
    output_bytes: u64,
    error_message: Option<String>,
}

pub fn export(executable: &Path, project: &Path, root: &Path) -> Result<Facts> {
    export_with_options(executable, project, root, &ExportOptions::default())
}

fn run_command_with_timeout(
    command: &mut Command,
    executable: &Path,
    timeout: Option<Duration>,
) -> Result<(ExitStatus, Vec<u8>)> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| {
            format!(
                "cannot execute {}; install ELP (tested release {TESTED_ELP_RELEASE}) \
                 and a matching Erlang/OTP runtime, or use --elp",
                executable.display()
            )
        })?;
    let mut stdout = child
        .stdout
        .take()
        .context("failed to capture ELP stdout pipe")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let res = stdout.read_to_end(&mut buf);
        (buf, res)
    });

    let status = match timeout {
        None => child.wait().context("failed waiting for ELP process")?,
        Some(limit) => {
            let start = Instant::now();
            loop {
                if let Some(status) = child.try_wait().context("failed polling ELP process")? {
                    break status;
                }
                if start.elapsed() >= limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    // Detach stdout reader: grandchild processes (e.g. rebar3/erl) may still hold the pipe.
                    drop(reader);
                    bail!(
                        "ELP timed out after {}s; increase --timeout or inspect build tool hooks",
                        limit.as_secs()
                    );
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };

    let (bytes, read_res) = reader
        .join()
        .map_err(|_| anyhow::anyhow!("ELP stdout reader thread panicked"))?;
    read_res.context("failed reading ELP stdout")?;
    Ok((status, bytes))
}

pub fn export_with_options(
    executable: &Path,
    project: &Path,
    root: &Path,
    options: &ExportOptions,
) -> Result<Facts> {
    let temporary = tempfile::tempdir().context("cannot create ELP export directory")?;
    let destination = temporary.path().join("facts.json");
    let mut command = Command::new(executable);
    command.arg("--color").arg("never");
    if let Some(erl) = &options.erl {
        command.arg("--erl").arg(erl);
    }
    if let Some(escript) = &options.escript {
        command.arg("--escript").arg(escript);
    }
    command
        .arg("glean")
        .arg("--project")
        .arg(project)
        .arg("--to")
        .arg(&destination)
        .arg("--print-metrics")
        .current_dir(root);

    let (status, stdout) = run_command_with_timeout(&mut command, executable, options.timeout)?;
    ensure!(
        status.success(),
        "ELP failed with {status}; no SCIP index was written"
    );
    let actual_bytes = std::fs::metadata(&destination)
        .with_context(|| {
            format!(
                "ELP exited successfully but did not write expected export {}",
                destination.display()
            )
        })?
        .len();
    let metric_warnings =
        validate_metrics_with_options(&stdout, actual_bytes, options.allow_partial)?;
    let mut facts = Facts::read_with_options(
        File::open(&destination).context("cannot open ELP export")?,
        options.read,
    )?;
    facts.warnings.extend(metric_warnings);
    Ok(facts)
}

pub fn validate_metrics(stdout: &[u8], actual_bytes: u64) -> Result<()> {
    validate_metrics_with_options(stdout, actual_bytes, false)?;
    Ok(())
}

pub fn validate_metrics_with_options(
    stdout: &[u8],
    actual_bytes: u64,
    allow_partial: bool,
) -> Result<Vec<String>> {
    let metrics: Metrics = serde_json::from_slice(stdout)
        .context("ELP did not emit compatible indexing metrics; use the documented ELP release")?;
    ensure!(
        metrics.success,
        "ELP reported indexing failure ({} errored files): {}; no SCIP index was written",
        metrics.files_errored,
        metrics
            .error_message
            .as_deref()
            .unwrap_or("see ELP diagnostics")
    );
    let mut warnings = Vec::new();
    if metrics.files_errored > 0 {
        ensure!(
            allow_partial,
            "ELP reported incomplete indexing ({} errored files): {}; no SCIP index was written \
             (pass --allow-partial to emit a partial index)",
            metrics.files_errored,
            metrics
                .error_message
                .as_deref()
                .unwrap_or("see ELP diagnostics")
        );
        warnings.push(format!(
            "ELP reported {} errored file(s); proceeding because --allow-partial was set",
            metrics.files_errored
        ));
    }
    ensure!(metrics.file_count > 0, "ELP indexed no files");
    ensure!(
        actual_bytes > 0 && metrics.output_bytes == actual_bytes,
        "ELP export is incomplete: expected {} bytes, found {actual_bytes}",
        metrics.output_bytes
    );
    Ok(warnings)
}

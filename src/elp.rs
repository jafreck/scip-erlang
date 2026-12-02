use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::glean::Facts;

pub const TESTED_ELP_RELEASE: &str = "2026-11-30";

#[derive(Debug, Deserialize)]
struct Metrics {
    success: bool,
    files_errored: u64,
    file_count: u64,
    output_bytes: u64,
    error_message: Option<String>,
}

pub fn export(executable: &Path, project: &Path, root: &Path) -> Result<Facts> {
    let temporary = tempfile::tempdir().context("cannot create ELP export directory")?;
    let destination = temporary.path().join("facts.json");
    let output = Command::new(executable)
        .arg("--color")
        .arg("never")
        .arg("glean")
        .arg("--project")
        .arg(project)
        .arg("--to")
        .arg(&destination)
        .arg("--print-metrics")
        .current_dir(root)
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| {
            format!(
                "cannot execute {}; install ELP (tested release {TESTED_ELP_RELEASE}) \
                 and a matching Erlang/OTP runtime, or use --elp",
                executable.display()
            )
        })?;
    ensure!(
        output.status.success(),
        "ELP failed with {}; no SCIP index was written",
        output.status
    );
    validate_metrics(&output.stdout, std::fs::metadata(&destination)?.len())?;
    Facts::read(File::open(&destination).context("cannot open ELP export")?)
}

pub fn validate_metrics(stdout: &[u8], actual_bytes: u64) -> Result<()> {
    let metrics: Metrics = serde_json::from_slice(stdout)
        .context("ELP did not emit compatible indexing metrics; use the documented ELP release")?;
    ensure!(
        metrics.success && metrics.files_errored == 0,
        "ELP reported incomplete indexing ({} errored files): {}; no SCIP index was written",
        metrics.files_errored,
        metrics
            .error_message
            .as_deref()
            .unwrap_or("see ELP diagnostics")
    );
    ensure!(metrics.file_count > 0, "ELP indexed no files");
    ensure!(
        actual_bytes > 0 && metrics.output_bytes == actual_bytes,
        "ELP export is incomplete: expected {} bytes, found {actual_bytes}",
        metrics.output_bytes
    );
    Ok(())
}

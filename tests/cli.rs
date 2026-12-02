use std::path::PathBuf;
use std::process::Command;

use protobuf::Message;
use scip::types::Index;
use scip_erlang::elp::{validate_metrics, validate_metrics_with_options};
use serde_json::json;

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace")
}

fn index_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scip-erlang"));
    command
        .arg("index")
        .arg("--project")
        .arg(workspace().join("build_info.json"));
    command
}

#[test]
fn cli_converts_a_saved_export_and_rejects_invalid_package_versions() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("a space.scip");
    let status = index_command()
        .arg("--from-glean")
        .arg(workspace().join("glean.json"))
        .arg("--output")
        .arg(&output)
        .arg("--application-version")
        .arg("alpha=0.1.0")
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let index = Index::parse_from_bytes(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(index.documents.len(), 7);
    let previous = std::fs::read(&output).unwrap();
    for versions in [
        vec!["=invalid"],
        vec!["alpha="],
        vec!["alpha=."],
        vec!["alpha= 1.0.0"],
        vec![".=1.0.0"],
        vec!["alpha=1", "alpha=2"],
    ] {
        let mut command = index_command();
        command
            .arg("--from-glean")
            .arg(workspace().join("glean.json"))
            .arg("--output")
            .arg(&output);
        for version in versions {
            command.arg("--application-version").arg(version);
        }
        assert!(!command.output().unwrap().status.success());
        assert_eq!(std::fs::read(&output).unwrap(), previous);
    }
}

#[test]
fn cli_resolves_explicit_relative_output_against_cwd_and_refuses_input_overwrite() {
    let directory = tempfile::tempdir().unwrap();
    let status = index_command()
        .arg("--from-glean")
        .arg(workspace().join("glean.json"))
        .arg("--output")
        .arg("relative.scip")
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let written = directory.path().join("relative.scip");
    assert!(written.exists());
    let index = Index::parse_from_bytes(&std::fs::read(&written).unwrap()).unwrap();
    assert_eq!(index.documents.len(), 7);

    // Must refuse to overwrite --from-glean or --project manifest.
    let overwrite_glean = index_command()
        .arg("--from-glean")
        .arg(workspace().join("glean.json"))
        .arg("--output")
        .arg(workspace().join("glean.json"))
        .output()
        .unwrap();
    assert!(!overwrite_glean.status.success());
    assert!(
        String::from_utf8_lossy(&overwrite_glean.stderr).contains("refusing to overwrite input")
    );

    let overwrite_manifest = index_command()
        .arg("--from-glean")
        .arg(workspace().join("glean.json"))
        .arg("--output")
        .arg(workspace().join("build_info.json"))
        .output()
        .unwrap();
    assert!(!overwrite_manifest.status.success());
    assert!(
        String::from_utf8_lossy(&overwrite_manifest.stderr).contains("refusing to overwrite input")
    );
}

#[test]
fn missing_elp_is_an_explicit_failure_without_replacing_output() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("index.scip");
    std::fs::write(&output, "previous index").unwrap();
    let result = index_command()
        .arg("--elp")
        .arg(directory.path().join("missing-elp"))
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("cannot execute"));
    assert_eq!(std::fs::read_to_string(output).unwrap(), "previous index");
}

#[test]
fn rejects_partial_exports_even_when_elp_reports_success() {
    let valid = json!({
        "success": true, "files_errored": 0, "file_count": 1,
        "output_bytes": 100, "error_message": null
    });
    assert!(validate_metrics(&serde_json::to_vec(&valid).unwrap(), 100).is_ok());
    for change in [
        json!({"files_errored": 1}),
        json!({"success": false, "error_message": "indexing failed"}),
        json!({"file_count": 0}),
        json!({"output_bytes": 99}),
    ] {
        let mut metrics = valid.clone();
        metrics
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(validate_metrics(&serde_json::to_vec(&metrics).unwrap(), 100).is_err());
    }
    assert!(validate_metrics(b"not metrics", 100).is_err());

    // allow_partial permits files_errored > 0 with a warning, while still rejecting success=false.
    let mut partial = valid.clone();
    partial["files_errored"] = json!(2);
    let warnings =
        validate_metrics_with_options(&serde_json::to_vec(&partial).unwrap(), 100, true).unwrap();
    assert!(warnings.iter().any(|w| w.contains("--allow-partial")));

    let mut failed = valid;
    failed["success"] = json!(false);
    assert!(
        validate_metrics_with_options(&serde_json::to_vec(&failed).unwrap(), 100, true).is_err()
    );
}

#[cfg(unix)]
#[test]
fn invokes_elp_without_a_shell_forwards_runtime_flags_and_preserves_output_on_failure() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("fake elp");
    let captured_args = directory.path().join("captured.args");
    std::fs::write(
        &executable,
        r#"#!/bin/sh
printf '%s\n' "$@" > "$TEST_ELP_ARGS"
destination=
while [ "$#" -gt 0 ]; do
    if [ "$1" = "--to" ]; then
        shift
        destination=$1
    fi
    shift
done
if [ -n "$TEST_ELP_SKIP_WRITE" ]; then
    printf '%s\n' "$TEST_ELP_METRICS"
    exit 0
fi
cp "$TEST_ELP_FACTS" "$destination"
printf '%s\n' "$TEST_ELP_METRICS"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = directory.path().join("index.scip");
    let facts = workspace().join("glean.json");
    for errors in [0, 1] {
        let metrics = json!({
            "success": true, "files_errored": errors, "file_count": 7,
            "output_bytes": std::fs::metadata(&facts).unwrap().len(), "error_message": null
        });
        let result = index_command()
            .arg("--elp")
            .arg("./fake elp")
            .arg("--erl")
            .arg("/custom/bin/erl")
            .arg("--escript")
            .arg("/custom/bin/escript")
            .arg("--output")
            .arg(&output)
            .current_dir(directory.path())
            .env("TEST_ELP_FACTS", &facts)
            .env("TEST_ELP_METRICS", metrics.to_string())
            .env("TEST_ELP_ARGS", &captured_args)
            .output()
            .unwrap();
        if errors == 0 {
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let args = std::fs::read_to_string(&captured_args).unwrap();
            assert!(args.contains("--erl\n/custom/bin/erl\n"), "{args}");
            assert!(args.contains("--escript\n/custom/bin/escript\n"), "{args}");
            let index = Index::parse_from_bytes(&std::fs::read(&output).unwrap()).unwrap();
            assert_eq!(index.documents.len(), 7);
            std::fs::write(&output, "known good index").unwrap();
        } else {
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains("incomplete indexing"));
            assert_eq!(
                std::fs::read_to_string(&output).unwrap(),
                "known good index"
            );
        }
    }

    // ELP exits 0 without writing the facts file -> explicit error, previous output preserved.
    let metrics = json!({
        "success": true, "files_errored": 0, "file_count": 7,
        "output_bytes": 100, "error_message": null
    });
    let missing_export = index_command()
        .arg("--elp")
        .arg("./fake elp")
        .arg("--output")
        .arg(&output)
        .current_dir(directory.path())
        .env("TEST_ELP_FACTS", &facts)
        .env("TEST_ELP_METRICS", metrics.to_string())
        .env("TEST_ELP_ARGS", &captured_args)
        .env("TEST_ELP_SKIP_WRITE", "1")
        .output()
        .unwrap();
    assert!(!missing_export.status.success());
    assert!(
        String::from_utf8_lossy(&missing_export.stderr).contains("did not write expected export")
    );
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "known good index"
    );
}

#[cfg(unix)]
#[test]
fn timeout_aborts_hung_elp_and_strict_schema_flag_rejects_unknown_predicates() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let hanging = directory.path().join("hang-elp");
    std::fs::write(&hanging, "#!/bin/sh\nexec sleep 10\n").unwrap();
    std::fs::set_permissions(&hanging, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = directory.path().join("index.scip");
    std::fs::write(&output, "existing").unwrap();

    // --timeout 0 is rejected by clap.
    let zero = index_command()
        .arg("--elp")
        .arg(&hanging)
        .arg("--timeout")
        .arg("0")
        .output()
        .unwrap();
    assert!(!zero.status.success());

    // --timeout 1 kills the hung process and preserves existing output.
    let timed_out = index_command()
        .arg("--elp")
        .arg(&hanging)
        .arg("--timeout")
        .arg("1")
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!timed_out.status.success());
    assert!(String::from_utf8_lossy(&timed_out.stderr).contains("timed out"));
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "existing");

    // --strict-schema rejects unknown predicates while default mode succeeds with a warning.
    let mut groups: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(workspace().join("glean.json")).unwrap()).unwrap();
    groups.push(json!({"predicate": "erlang.UnknownFuture.9", "facts": []}));
    let future_facts = directory.path().join("future.json");
    std::fs::write(&future_facts, serde_json::to_vec(&groups).unwrap()).unwrap();

    let lenient = index_command()
        .arg("--from-glean")
        .arg(&future_facts)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        lenient.status.success(),
        "{}",
        String::from_utf8_lossy(&lenient.stderr)
    );
    assert!(String::from_utf8_lossy(&lenient.stderr).contains("erlang.UnknownFuture.9"));

    let strict = index_command()
        .arg("--from-glean")
        .arg(&future_facts)
        .arg("--strict-schema")
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!strict.status.success());
    assert!(String::from_utf8_lossy(&strict.stderr).contains("unsupported Glean predicate"));

    // --exclude drops matching documents from the output index.
    let excluded = index_command()
        .arg("--from-glean")
        .arg(workspace().join("glean.json"))
        .arg("--exclude")
        .arg("apps/beta/")
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        excluded.status.success(),
        "{}",
        String::from_utf8_lossy(&excluded.stderr)
    );
    let index = Index::parse_from_bytes(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(index.documents.len(), 4);

    // Auto-version discovery populates alpha=0.1.0 & beta=0.2.0, while --no-auto-versions disables it and --otp-version versions OTP libs.
    let auto_out = directory.path().join("auto.scip");
    let auto = index_command()
        .arg("--from-glean")
        .arg(workspace().join("glean.json"))
        .arg("--otp-version")
        .arg("27.3")
        .arg("--output")
        .arg(&auto_out)
        .output()
        .unwrap();
    assert!(
        auto.status.success(),
        "{}",
        String::from_utf8_lossy(&auto.stderr)
    );
    let auto_index = Index::parse_from_bytes(&std::fs::read(&auto_out).unwrap()).unwrap();
    assert!(
        auto_index
            .documents
            .iter()
            .flat_map(|d| &d.symbols)
            .any(|s| { s.symbol == "scip-erlang hex alpha 0.1.0 alpha/run(1)." })
    );
    assert!(
        auto_index
            .external_symbols
            .iter()
            .any(|s| { s.symbol == "scip-erlang otp stdlib 27.3 lists/reverse(1)." })
    );

    let no_auto_out = directory.path().join("no-auto.scip");
    let no_auto = index_command()
        .arg("--from-glean")
        .arg(workspace().join("glean.json"))
        .arg("--no-auto-versions")
        .arg("--output")
        .arg(&no_auto_out)
        .output()
        .unwrap();
    assert!(
        no_auto.status.success(),
        "{}",
        String::from_utf8_lossy(&no_auto.stderr)
    );
    let no_auto_index = Index::parse_from_bytes(&std::fs::read(&no_auto_out).unwrap()).unwrap();
    assert!(
        no_auto_index
            .documents
            .iter()
            .flat_map(|d| &d.symbols)
            .any(|s| s.symbol == "scip-erlang hex alpha . alpha/run(1).")
    );
}

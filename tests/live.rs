mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{assert_index_integrity, copy_dir_recursive};
use protobuf::Message;
use scip::types::Index;

fn elp_bin() -> OsString {
    std::env::var_os("ELP").unwrap_or_else(|| "elp".into())
}

fn fixture_workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace")
}

fn run_live_index(project: &Path, output: &Path, extra_args: &[&str]) -> Vec<u8> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scip-erlang"));
    command
        .arg("index")
        .arg("--project")
        .arg(project)
        .arg("--elp")
        .arg(elp_bin())
        .arg("--output")
        .arg(output);
    for arg in extra_args {
        command.arg(arg);
    }
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "project {}: {}",
        project.display(),
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::read(output).unwrap()
}

fn verify_with_scip_cli(index_path: &Path, expected_docs: usize, run_lint: bool) {
    let Some(scip) = std::env::var_os("SCIP") else {
        return;
    };
    let print = Command::new(&scip)
        .arg("print")
        .arg("--json")
        .arg(index_path)
        .output()
        .unwrap();
    assert!(
        print.status.success(),
        "scip print failed: {}",
        String::from_utf8_lossy(&print.stderr)
    );
    let decoded: serde_json::Value = serde_json::from_slice(&print.stdout).unwrap();
    assert_eq!(
        decoded["documents"].as_array().unwrap().len(),
        expected_docs
    );

    let stats = Command::new(&scip)
        .arg("stats")
        .arg("--from")
        .arg(index_path)
        .output()
        .unwrap();
    assert!(
        stats.status.success(),
        "scip stats failed: {}",
        String::from_utf8_lossy(&stats.stderr)
    );
    let stats_json: serde_json::Value = serde_json::from_slice(&stats.stdout).unwrap();
    assert_eq!(
        stats_json["documents"].as_u64().unwrap(),
        expected_docs as u64
    );

    if run_lint {
        let lint = Command::new(&scip)
            .arg("lint")
            .arg(index_path)
            .output()
            .unwrap();
        assert!(
            lint.status.success(),
            "scip lint failed: {}{}",
            String::from_utf8_lossy(&lint.stdout),
            String::from_utf8_lossy(&lint.stderr)
        );
    }
}

#[test]
#[ignore = "requires ELP and a matching Erlang/OTP installation"]
fn live_build_info_is_deterministic_and_matches_checked_in_export() {
    let root = fixture_workspace();
    let directory = tempfile::tempdir().unwrap();
    let run1_path = directory.path().join("run1.scip");
    let run2_path = directory.path().join("run2.scip");
    let from_glean_path = directory.path().join("from_glean.scip");
    let versions = [
        "--application-version",
        "alpha=0.1.0",
        "--application-version",
        "beta=0.2.0",
        "--application-version",
        "example_dep=1.2.3",
    ];

    let bytes1 = run_live_index(&root.join("build_info.json"), &run1_path, &versions);
    let bytes2 = run_live_index(&root.join("build_info.json"), &run2_path, &versions);
    assert_eq!(
        bytes1, bytes2,
        "repeated live ELP runs must produce byte-for-byte identical SCIP indexes"
    );

    // Offline conversion of the checked-in glean.json must match live ELP indexing byte-for-byte.
    let from_glean = Command::new(env!("CARGO_BIN_EXE_scip-erlang"))
        .arg("index")
        .arg("--project")
        .arg(root.join("build_info.json"))
        .arg("--from-glean")
        .arg(root.join("glean.json"))
        .arg("--output")
        .arg(&from_glean_path)
        .args(versions)
        .output()
        .unwrap();
    assert!(
        from_glean.status.success(),
        "{}",
        String::from_utf8_lossy(&from_glean.stderr)
    );
    let expected_bytes = std::fs::read(&from_glean_path).unwrap();
    assert_eq!(
        bytes1, expected_bytes,
        "live ELP indexing diverged from checked-in tests/fixtures/workspace/glean.json"
    );

    let index = Index::parse_from_bytes(&bytes1).unwrap();
    assert_index_integrity(&index, &root);
    assert_eq!(index.documents.len(), 7);
    assert!(
        !index
            .documents
            .iter()
            .any(|doc| doc.relative_path.starts_with("deps/"))
    );
    assert!(
        index
            .documents
            .iter()
            .flat_map(|doc| &doc.occurrences)
            .any(|occurrence| occurrence.symbol == "scip-erlang hex beta 0.2.0 beta/twice(1).")
    );
    assert!(
        index
            .documents
            .iter()
            .flat_map(|doc| &doc.symbols)
            .flat_map(|symbol| &symbol.relationships)
            .any(|relationship| relationship.is_implementation && relationship.is_reference)
    );
    verify_with_scip_cli(&run1_path, 7, false);
}

#[test]
#[ignore = "requires ELP, Rebar3, and a matching Erlang/OTP installation"]
fn live_rebar3_workspace_is_hermetic_and_deterministic() {
    let temp = tempfile::tempdir().unwrap();
    let copy_root = temp.path().join("workspace");
    copy_dir_recursive(&fixture_workspace(), &copy_root);
    // Remove build_info.json and glean.json so ELP genuinely discovers the Rebar3 project.
    std::fs::remove_file(copy_root.join("build_info.json")).unwrap();
    std::fs::remove_file(copy_root.join("glean.json")).unwrap();

    let run1_path = temp.path().join("rebar1.scip");
    let run2_path = temp.path().join("rebar2.scip");
    let bytes1 = run_live_index(&copy_root, &run1_path, &[]);
    let bytes2 = run_live_index(&copy_root, &run2_path, &[]);
    assert_eq!(
        bytes1, bytes2,
        "repeated Rebar3 live runs must produce byte-for-byte identical SCIP indexes"
    );

    let index = Index::parse_from_bytes(&bytes1).unwrap();
    assert_index_integrity(&index, &copy_root);
    assert_eq!(index.documents.len(), 7);
    assert!(
        index
            .documents
            .iter()
            .flat_map(|doc| &doc.occurrences)
            .any(|occurrence| occurrence.symbol.ends_with("beta/twice(1)."))
    );
    verify_with_scip_cli(&run1_path, 7, false);
}

#[test]
#[ignore = "requires ELP and a matching Erlang/OTP installation"]
fn live_single_app_with_otp_behaviour_passes_scip_lint_and_is_deterministic() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().join("solo");
    std::fs::create_dir_all(project_root.join("src")).unwrap();
    std::fs::write(
        project_root.join("build_info.json"),
        r#"{
  "apps": [
    {
      "name": "solo",
      "dir": ".",
      "src_dirs": ["src"]
    }
  ],
  "deps": []
}
"#,
    )
    .unwrap();
    std::fs::write(
        project_root.join("src/solo_srv.erl"),
        r#"-module(solo_srv).
-moduledoc "Standalone gen_server fixture.".
-behaviour(gen_server).
-export([start/1, init/1, handle_call/3, handle_cast/2]).

-spec start(term()) -> {ok, pid()} | {error, term()}.
start(Arg) ->
    gen_server:start_link(?MODULE, Arg, []).

init(State) ->
    {ok, State}.

handle_call(_Request, _From, State) ->
    {reply, ok, State}.

handle_cast(_Message, State) ->
    {noreply, State}.
"#,
    )
    .unwrap();

    // Also verify default --output writes <project-root>/index.scip deterministically.
    let status = Command::new(env!("CARGO_BIN_EXE_scip-erlang"))
        .arg("index")
        .arg("--project")
        .arg(project_root.join("build_info.json"))
        .arg("--elp")
        .arg(elp_bin())
        .arg("--application-version")
        .arg("solo=1.0.0")
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let default_output = project_root.join("index.scip");
    let bytes1 = std::fs::read(&default_output).unwrap();

    let second_output = temp.path().join("second.scip");
    let bytes2 = run_live_index(
        &project_root.join("build_info.json"),
        &second_output,
        &["--application-version", "solo=1.0.0"],
    );
    assert_eq!(bytes1, bytes2);

    let index = Index::parse_from_bytes(&bytes1).unwrap();
    assert_index_integrity(&index, &project_root);
    assert_eq!(index.documents.len(), 1);
    assert!(
        index
            .external_symbols
            .iter()
            .any(|symbol| symbol.symbol == "scip-erlang otp stdlib . gen_server/callbacks/init(1).")
    );
    // Single-document index with external OTP behaviour relationships passes `scip lint` cleanly.
    verify_with_scip_cli(&default_output, 1, true);
}

#[test]
#[ignore = "requires ELP and a matching Erlang/OTP installation"]
fn live_latin1_and_otp27_sigils_index_cleanly_and_deterministically() {
    let temp = tempfile::tempdir().unwrap();
    let project_root = temp.path().join("resilient");
    std::fs::create_dir_all(project_root.join("src")).unwrap();
    std::fs::write(
        project_root.join("build_info.json"),
        r#"{
  "apps": [
    {
      "name": "resilient",
      "dir": ".",
      "src_dirs": ["src"]
    }
  ],
  "deps": []
}
"#,
    )
    .unwrap();
    std::fs::write(
        project_root.join("src/latin_mod.erl"),
        b"%% coding: latin-1\n%% caf\xe9 au lait\n-module(latin_mod).\n-export([greet/1]).\n\ngreet(Name) ->\n    {<<\"caf\xe9\">>, Name}.\n",
    )
    .unwrap();
    std::fs::write(
        project_root.join("src/sigil_mod.erl"),
        concat!(
            "-module(sigil_mod).\n",
            "-export([demo/0]).\n",
            "-record(box, {item}).\n\n",
            "demo() ->\n",
            "    A = ~s/slash \\/ #box/,\n",
            "    B = ~S(verbatim #box \"quote),\n",
            "    C = ~B\"\"\"\n",
            "        #box inside triple sigil\n",
            "        \"\"\",\n",
            "    {A, B, C, #box{item = ok}}.\n",
        ),
    )
    .unwrap();

    let out1 = temp.path().join("r1.scip");
    let out2 = temp.path().join("r2.scip");
    let b1 = run_live_index(&project_root.join("build_info.json"), &out1, &[]);
    let b2 = run_live_index(&project_root.join("build_info.json"), &out2, &[]);
    assert_eq!(b1, b2);

    let index = Index::parse_from_bytes(&b1).unwrap();
    assert_index_integrity(&index, &project_root);
    assert_eq!(index.documents.len(), 2);
    verify_with_scip_cli(&out1, 2, true);
}

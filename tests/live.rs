use std::path::PathBuf;
use std::process::Command;

use protobuf::Message;
use scip::types::Index;

#[test]
#[ignore = "requires ELP, Rebar3, and a matching Erlang/OTP installation"]
fn indexes_a_real_workspace_with_elp() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace");
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("index.scip");
    for project in ["build_info.json", "."] {
        let result = Command::new(env!("CARGO_BIN_EXE_scip-erlang"))
            .arg("index")
            .arg("--project")
            .arg(root.join(project))
            .arg("--elp")
            .arg(std::env::var_os("ELP").unwrap_or_else(|| "elp".into()))
            .arg("--output")
            .arg(&output)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "project {project}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let index = Index::parse_from_bytes(&std::fs::read(&output).unwrap()).unwrap();
        assert_eq!(index.documents.len(), 5, "project {project}");
        assert_eq!(
            index
                .documents
                .iter()
                .filter(|doc| doc.relative_path.starts_with("deps/"))
                .count(),
            0
        );
        assert!(
            index
                .documents
                .iter()
                .flat_map(|doc| &doc.occurrences)
                .any(|occurrence| occurrence.symbol.ends_with("beta/twice(1)."))
        );
        assert!(
            index
                .documents
                .iter()
                .flat_map(|doc| &doc.symbols)
                .flat_map(|symbol| &symbol.relationships)
                .any(|relationship| relationship.is_implementation)
        );
        if let Some(scip) = std::env::var_os("SCIP") {
            let result = Command::new(scip)
                .arg("print")
                .arg("--json")
                .arg(&output)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let decoded: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(
                decoded["documents"].as_array().unwrap().len(),
                index.documents.len()
            );
        }
    }
}

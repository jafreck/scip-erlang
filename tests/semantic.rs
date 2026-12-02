use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use protobuf::Message;
use scip::symbol::{format_symbol, parse_symbol};
use scip::types::{Document, Index, PositionEncoding, SymbolRole};
use scip_erlang::glean::{Declaration, Facts, FileLines, Span};
use scip_erlang::index::{IndexOptions, build, write_atomic};
use scip_erlang::source::Source;
use scip_erlang::symbols::SymbolOptions;
use serde_json::{Value, json};

const FACTS: &[u8] = include_bytes!("fixtures/workspace/glean.json");
const ALPHA: &str = "apps/alpha/src/alpha.erl";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace")
}

fn options() -> IndexOptions {
    IndexOptions {
        root: root(),
        symbols: SymbolOptions {
            application_versions: [
                ("alpha".into(), "0.1.0".into()),
                ("beta".into(), "0.2.0".into()),
                ("example_dep".into(), "1.2.3".into()),
            ]
            .into(),
            ..Default::default()
        },
    }
}

fn fixture() -> Index {
    build(Facts::read(FACTS).unwrap(), &options())
        .unwrap()
        .index
}

fn document<'a>(index: &'a Index, path: &str) -> &'a Document {
    index
        .documents
        .iter()
        .find(|doc| doc.relative_path == path)
        .unwrap()
}

fn occurrence_text<'a>(text: &'a str, range: &[i32]) -> &'a str {
    let offsets: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(index, _)| index + 1))
        .collect();
    let (end_line, end_column) = match range {
        [start_line, _, end_column] => (*start_line, *end_column),
        [_, _, end_line, end_column] => (*end_line, *end_column),
        _ => panic!("malformed SCIP range {range:?}"),
    };
    let start = offsets[range[0] as usize] + range[1] as usize;
    let end = offsets[end_line as usize] + end_column as usize;
    assert!(end > start, "empty or reversed occurrence range");
    &text[start..end]
}

fn assert_integrity(index: &Index) {
    let external: BTreeSet<_> = index.external_symbols.iter().map(|x| &x.symbol).collect();
    let global: BTreeSet<_> = index
        .documents
        .iter()
        .flat_map(|doc| &doc.symbols)
        .filter(|symbol| !symbol.symbol.starts_with("local "))
        .map(|symbol| &symbol.symbol)
        .collect();
    assert!(external.is_disjoint(&global));
    for doc in &index.documents {
        assert_eq!(
            doc.position_encoding.enum_value().unwrap(),
            PositionEncoding::UTF8CodeUnitOffsetFromLineStart
        );
        let text = std::fs::read_to_string(root().join(&doc.relative_path)).unwrap();
        let local: BTreeSet<_> = doc.symbols.iter().map(|symbol| &symbol.symbol).collect();
        for information in &doc.symbols {
            assert_eq!(
                format_symbol(parse_symbol(&information.symbol).unwrap()),
                information.symbol
            );
            for relationship in &information.relationships {
                assert!(
                    global.contains(&relationship.symbol)
                        || external.contains(&relationship.symbol)
                        || local.contains(&relationship.symbol),
                    "unresolved relationship to {}",
                    relationship.symbol
                );
            }
        }
        for occurrence in &doc.occurrences {
            assert!(
                local.contains(&occurrence.symbol)
                    || global.contains(&occurrence.symbol)
                    || external.contains(&occurrence.symbol),
                "unresolved occurrence {}",
                occurrence.symbol
            );
            assert_eq!(
                format_symbol(parse_symbol(&occurrence.symbol).unwrap()),
                occurrence.symbol
            );
            occurrence_text(&text, &occurrence.range);
        }
    }
}

#[test]
fn indexes_real_elp_facts_with_cross_application_and_dependency_identities() {
    let index = fixture();
    assert_integrity(&index);
    assert_eq!(index.documents.len(), 5);
    assert!(
        !index
            .documents
            .iter()
            .any(|doc| doc.relative_path.starts_with("deps/"))
    );
    let alpha = document(&index, ALPHA);
    let run: BTreeSet<_> = alpha
        .symbols
        .iter()
        .filter(|symbol| symbol.display_name == "run")
        .map(|symbol| symbol.symbol.as_str())
        .collect();
    assert_eq!(
        run,
        BTreeSet::from([
            "scip-erlang hex alpha 0.1.0 alpha/run(1).",
            "scip-erlang hex alpha 0.1.0 alpha/run(2).",
        ])
    );
    assert!(alpha.occurrences.iter().any(|occurrence| {
        occurrence.symbol == "scip-erlang hex beta 0.2.0 beta/twice(1)."
            && occurrence.symbol_roles & SymbolRole::Definition as i32 == 0
    }));
    assert!(index.external_symbols.iter().any(|symbol| {
        symbol.symbol == "scip-erlang hex example_dep 1.2.3 example_dep/decorate(1)."
    }));
    assert!(
        index
            .external_symbols
            .iter()
            .any(|symbol| { symbol.symbol == "scip-erlang otp stdlib . lists/reverse(1)." })
    );
}

#[test]
fn emits_precise_utf8_ranges_quoted_atoms_and_function_enclosing_ranges() {
    let index = fixture();
    let alpha = document(&index, ALPHA);
    let text = std::fs::read_to_string(root().join(ALPHA)).unwrap();
    let quoted = alpha
        .occurrences
        .iter()
        .find(|occurrence| occurrence.symbol.contains("`with space`"))
        .unwrap();
    assert_eq!(occurrence_text(&text, &quoted.range), "'with space'");
    let line = text.lines().nth(quoted.range[0] as usize).unwrap();
    let expected_column = line.find("'with space'").unwrap();
    assert_eq!(quoted.range[1] as usize, expected_column);
    assert_ne!(
        expected_column,
        line[..expected_column].encode_utf16().count()
    );
    assert!(!quoted.enclosing_range.is_empty());
    for occurrence in &alpha.occurrences {
        if occurrence.symbol.contains("alpha/run(")
            && occurrence.symbol_roles & SymbolRole::Definition as i32 != 0
        {
            assert_eq!(occurrence_text(&text, &occurrence.range), "run");
            assert!(occurrence_text(&text, &occurrence.enclosing_range).contains("->"));
        }
    }
}

#[test]
fn preserves_headers_macro_overloads_types_records_and_callback_implementations() {
    let index = fixture();
    let header = document(&index, "apps/alpha/include/shared.hrl");
    let macro_symbols: BTreeSet<_> = header
        .symbols
        .iter()
        .filter(|symbol| symbol.display_name == "VALUE")
        .map(|symbol| symbol.symbol.as_str())
        .collect();
    assert_eq!(macro_symbols.len(), 2);
    assert!(
        macro_symbols
            .iter()
            .any(|symbol| symbol.ends_with("/VALUE!"))
    );
    assert!(
        macro_symbols
            .iter()
            .any(|symbol| symbol.ends_with("/`VALUE/0`!"))
    );
    let alpha = document(&index, ALPHA);
    assert!(alpha.occurrences.iter().any(|occurrence| {
        occurrence.symbol_roles & SymbolRole::Import as i32 != 0
            && occurrence.symbol.contains("headers/")
    }));
    assert!(alpha.occurrences.iter().any(|occurrence| {
        occurrence.symbol.contains("ADD") && !occurrence.override_documentation.is_empty()
    }));
    assert!(alpha.symbols.iter().any(|symbol| {
        symbol.symbol.ends_with("/types/`state/0`#")
            && symbol
                .signature_documentation
                .as_ref()
                .unwrap()
                .text
                .contains("-type state()")
    }));
    assert!(
        alpha
            .symbols
            .iter()
            .any(|symbol| { symbol.symbol.ends_with("/records/local#value.") })
    );
    let implementation = alpha
        .symbols
        .iter()
        .find(|symbol| symbol.symbol.ends_with("alpha/handle(1)."))
        .unwrap();
    assert!(implementation.relationships.iter().any(|relationship| {
        relationship.is_implementation
            && relationship
                .symbol
                .ends_with("alpha_behaviour/callbacks/handle(1).")
    }));
}

#[test]
fn keeps_shadowed_variables_scoped_and_marks_binding_and_read_occurrences() {
    let index = fixture();
    let alpha = document(&index, ALPHA);
    let variables: Vec<_> = alpha
        .symbols
        .iter()
        .filter(|symbol| {
            symbol.display_name == "Value" && symbol.enclosing_symbol.ends_with("/shadow(1).")
        })
        .collect();
    assert_eq!(variables.len(), 2);
    assert_ne!(variables[0].symbol, variables[1].symbol);
    for variable in variables {
        let occurrences: Vec<_> = alpha
            .occurrences
            .iter()
            .filter(|occurrence| occurrence.symbol == variable.symbol)
            .collect();
        assert_eq!(
            occurrences
                .iter()
                .filter(|occurrence| {
                    occurrence.symbol_roles & SymbolRole::Definition as i32 != 0
                })
                .count(),
            1
        );
        assert!(
            occurrences
                .iter()
                .any(|occurrence| { occurrence.symbol_roles & SymbolRole::ReadAccess as i32 != 0 })
        );
    }
}

#[test]
fn output_is_independent_of_glean_fact_order() {
    let expected = fixture().write_to_bytes().unwrap();
    let mut groups: Vec<Value> = serde_json::from_slice(FACTS).unwrap();
    groups.reverse();
    for group in &mut groups {
        group["facts"].as_array_mut().unwrap().reverse();
    }
    let input = serde_json::to_vec(&groups).unwrap();
    let actual = build(Facts::read(input.as_slice()).unwrap(), &options()).unwrap();
    assert_eq!(actual.index.write_to_bytes().unwrap(), expected);
}

#[test]
fn rejects_unknown_schema_stale_sources_and_invalid_fact_offsets() {
    let mut groups: Vec<Value> = serde_json::from_slice(FACTS).unwrap();
    groups.push(json!({"predicate": "erlang.NewThing.3", "facts": []}));
    let input = serde_json::to_vec(&groups).unwrap();
    assert!(
        Facts::read(input.as_slice())
            .unwrap_err()
            .to_string()
            .contains("unsupported")
    );

    for corrupt_offset in [false, true] {
        let mut facts = Facts::read(FACTS).unwrap();
        if corrupt_offset {
            facts.locations[0].span.start = u32::MAX;
        } else {
            facts.lines.values_mut().next().unwrap().lengths[0] += 1;
        }
        let error = build(facts, &options()).err().unwrap();
        assert!(
            error.to_string().contains("span") || error.to_string().contains("does not match"),
            "{error:#}"
        );
    }
    let mut facts = Facts::read(FACTS).unwrap();
    facts.xrefs[0].file = u32::MAX;
    assert!(
        build(facts, &options())
            .err()
            .unwrap()
            .to_string()
            .contains("unknown file")
    );
}

#[test]
fn handles_crlf_missing_final_newlines_and_escaped_atom_names() {
    let source = Source::new("example.erl".into(), "%% café\r\n'it\\'s'(X) -> X.".into()).unwrap();
    let declaration: Declaration = serde_json::from_value(json!({
        "func": {"key": {"fqn": {"module": "example", "name": "it's", "arity": 1}, "app": "example"}}
    })).unwrap();
    let span = Span {
        start: "%% café\r\n".len() as u32,
        length: "'it\\'s'(X) -> X.".len() as u32,
    };
    let name = source
        .identifier_span(span, &declaration, true)
        .unwrap()
        .unwrap();
    assert_eq!(source.range(name).unwrap(), vec![1, 0, 7]);
    assert_eq!(source.slice(name).unwrap(), "'it\\'s'");
    assert!(
        source
            .slice(Span {
                start: 7,
                length: 1
            })
            .is_err()
    );
}

#[test]
fn rejects_missing_source_metadata_instead_of_silently_omitting_a_document() {
    let mut facts = Facts::read(FACTS).unwrap();
    let file = facts.locations[0].file;
    facts.lines.remove(&file);
    assert!(
        build(facts, &options())
            .err()
            .unwrap()
            .to_string()
            .contains("missing src.FileLines")
    );
}

#[test]
fn accepts_empty_sources_and_rejects_paths_escaping_the_root() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    std::fs::write(root.join("empty.erl"), "").unwrap();
    let metadata = FileLines {
        file: 1,
        lengths: vec![0],
        ends_in_newline: false,
    };
    assert!(
        Source::load(&root, "empty.erl", &metadata)
            .unwrap()
            .is_some()
    );
    assert!(Source::load(&root, "../outside.erl", &metadata).is_err());
    let outside = tempfile::NamedTempFile::new().unwrap();
    assert!(
        Source::load(&root, outside.path().to_str().unwrap(), &metadata)
            .unwrap()
            .is_none()
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), root.join("escape.erl")).unwrap();
        assert!(
            Source::load(&root, "escape.erl", &metadata)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn chooses_field_names_without_confusing_same_named_records_or_values() {
    let declaration: Declaration = serde_json::from_value(json!({
        "record_field": {"key": {"record_name": "same", "field_name": "same", "module": "example", "app": "example"}}
    })).unwrap();
    for (text, expected) in [
        ("#same.same", 6),
        ("#same{same = same()}", 6),
        ("same = same()", 0),
    ] {
        let source = Source::new("example.erl".into(), text.into()).unwrap();
        let selected = source
            .identifier_span(
                Span {
                    start: 0,
                    length: text.len() as u32,
                },
                &declaration,
                false,
            )
            .unwrap()
            .unwrap();
        assert_eq!(selected.start, expected);
        assert_eq!(source.slice(selected).unwrap(), "same");
    }
}

#[test]
fn refuses_to_overwrite_a_source_and_writes_decodable_protobuf_atomically() {
    let index = fixture();
    let source = root().join(ALPHA);
    let original = std::fs::read(&source).unwrap();
    assert!(write_atomic(&index, &source, &root()).is_err());
    assert_eq!(std::fs::read(source).unwrap(), original);
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("index.scip");
    std::fs::write(&output, "previous index").unwrap();
    write_atomic(&index, &output, &root()).unwrap();
    let decoded = Index::parse_from_bytes(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(decoded, index);
}

#[test]
fn unknown_application_names_require_an_explicit_identity() {
    let declaration: Declaration = serde_json::from_value(json!({
        "func": {"key": {"fqn": {"module": "example", "name": "run", "arity": 0}, "app": "unknown"}}
    }))
    .unwrap();
    let apps = BTreeMap::new();
    let mut options = SymbolOptions::default();
    assert!(
        scip_erlang::symbols::Symbols {
            options: &options,
            apps: &apps
        }
        .information(&declaration)
        .is_err()
    );
    options.unknown_application = Some("my app".into());
    let information = scip_erlang::symbols::Symbols {
        options: &options,
        apps: &apps,
    }
    .information(&declaration)
    .unwrap();
    assert_eq!(
        parse_symbol(&information.symbol)
            .unwrap()
            .package
            .as_ref()
            .unwrap()
            .name,
        "my app"
    );
}

#[cfg(unix)]
#[test]
fn source_overwrite_protection_resolves_symlinked_project_roots() {
    let directory = tempfile::tempdir().unwrap();
    let actual = directory.path().join("actual");
    let alias = directory.path().join("alias");
    std::fs::create_dir(&actual).unwrap();
    std::os::unix::fs::symlink(&actual, &alias).unwrap();
    let source = actual.join("example.erl");
    std::fs::write(&source, "do not replace").unwrap();
    let index = Index {
        documents: vec![Document {
            relative_path: "example.erl".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(write_atomic(&index, &source, &alias).is_err());
    assert_eq!(std::fs::read_to_string(source).unwrap(), "do not replace");
}

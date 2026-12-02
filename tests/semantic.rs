mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use common::{assert_index_integrity, occurrence_text};
use protobuf::Message;
use scip::symbol::parse_symbol;
use scip::types::{Document, Index, SymbolRole};
use scip_erlang::glean::{Declaration, Facts, FileLines, ReadOptions, Span};
use scip_erlang::index::{IndexOptions, build, is_excluded, write_atomic};
use scip_erlang::source::Source;
use scip_erlang::symbols::SymbolOptions;
use serde_json::{Value, json};

const FACTS: &[u8] = include_bytes!("fixtures/workspace/glean.json");
const ALPHA: &str = "apps/alpha/src/alpha.erl";
const ALPHA_SERVER: &str = "apps/alpha/src/alpha_server.erl";
const BETA: &str = "apps/beta/src/beta.erl";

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
        ..Default::default()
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

#[test]
fn indexes_real_elp_facts_with_cross_application_and_dependency_identities() {
    let index = fixture();
    assert_index_integrity(&index, &root());
    assert_eq!(index.documents.len(), 7);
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
    // Cross-app call (beta:twice/1) and -import(beta, [wrap/1]) call.
    assert!(alpha.occurrences.iter().any(|occurrence| {
        occurrence.symbol == "scip-erlang hex beta 0.2.0 beta/twice(1)."
            && occurrence.symbol_roles & SymbolRole::Definition as i32 == 0
    }));
    assert!(alpha.occurrences.iter().any(|occurrence| {
        occurrence.symbol == "scip-erlang hex beta 0.2.0 beta/wrap(1)."
            && occurrence.symbol_roles & SymbolRole::Definition as i32 == 0
    }));
    // Third-party dependency and OTP stdlib symbols are external.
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
fn emits_precise_utf8_ranges_quoted_atoms_and_definition_only_enclosing_ranges() {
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
    // References must NOT carry an enclosing_range; only definitions do.
    assert!(quoted.enclosing_range.is_empty());
    for occurrence in &alpha.occurrences {
        let is_def = occurrence.symbol_roles & SymbolRole::Definition as i32 != 0;
        if !is_def {
            assert!(
                occurrence.enclosing_range.is_empty(),
                "reference {} should not carry enclosing_range",
                occurrence.symbol
            );
        }
        if occurrence.symbol.contains("alpha/run(") && is_def {
            assert_eq!(occurrence_text(&text, &occurrence.range), "run");
            assert!(occurrence_text(&text, &occurrence.enclosing_range).contains("->"));
        }
    }
}

#[test]
fn preserves_headers_macros_types_records_docs_deprecations_and_callbacks() {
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
    // Header record gets its signature promoted from DeclarationComment without duplicating in documentation.
    let shared_record = header
        .symbols
        .iter()
        .find(|symbol| symbol.symbol.ends_with("`shared.hrl`/records/shared#"))
        .unwrap();
    assert!(
        shared_record
            .signature_documentation
            .as_ref()
            .unwrap()
            .text
            .contains("-record(shared,")
    );
    assert!(shared_record.documentation.is_empty());

    let alpha = document(&index, ALPHA);
    let alpha_text = std::fs::read_to_string(root().join(ALPHA)).unwrap();
    // Both -include and -include_lib narrow to their quoted path string literal.
    let imports: BTreeSet<_> = alpha
        .occurrences
        .iter()
        .filter(|occurrence| occurrence.symbol_roles & SymbolRole::Import as i32 != 0)
        .map(|occurrence| {
            (
                occurrence.symbol.as_str(),
                occurrence_text(&alpha_text, &occurrence.range),
            )
        })
        .collect();
    assert_eq!(
        imports,
        BTreeSet::from([
            (
                "scip-erlang hex alpha 0.1.0 headers/`shared.hrl`:",
                "\"shared.hrl\""
            ),
            (
                "scip-erlang hex beta 0.2.0 headers/`beta.hrl`:",
                "\"beta/include/beta.hrl\""
            ),
        ])
    );

    // Macro expansion override_documentation.
    assert!(alpha.occurrences.iter().any(|occurrence| {
        occurrence.symbol.contains("ADD") && !occurrence.override_documentation.is_empty()
    }));
    // Function signature is not duplicated as a fenced block in documentation, while -doc prose is cleaned.
    let run1 = alpha
        .symbols
        .iter()
        .find(|symbol| symbol.symbol.ends_with("alpha/run(1)."))
        .unwrap();
    assert_eq!(
        run1.signature_documentation.as_ref().unwrap().text,
        "-spec run(integer()) -> state()."
    );
    assert!(
        !run1
            .documentation
            .iter()
            .any(|doc| doc.contains("```erlang")),
        "signature should not be duplicated in documentation: {:?}",
        run1.documentation
    );
    assert!(
        run1.documentation
            .iter()
            .any(|doc| doc == "Entry point delegating across modules and dependencies."),
        "expected cleaned -doc prose, got {:?}",
        run1.documentation
    );

    // Header record fields are synthesized as definitions inside `.hrl` documents, not stranded in external_symbols.
    assert!(header.symbols.iter().any(|symbol| {
        symbol.symbol == "scip-erlang hex alpha 0.1.0 `shared.hrl`/records/shared#value."
    }));
    assert!(
        !index
            .external_symbols
            .iter()
            .any(|symbol| symbol.symbol.contains("records/shared#value."))
    );
    let beta_hrl = document(&index, "apps/beta/include/beta.hrl");
    assert!(beta_hrl.symbols.iter().any(|symbol| {
        symbol.symbol == "scip-erlang hex beta 0.2.0 `beta.hrl`/records/beta_box#item."
    }));

    // Multi-clause function `clauses/1` marks BOTH clause heads as Definition occurrences.
    let clause_defs: Vec<_> = alpha
        .occurrences
        .iter()
        .filter(|occ| {
            occ.symbol == "scip-erlang hex alpha 0.1.0 alpha/clauses(1)."
                && occ.symbol_roles & SymbolRole::Definition as i32 != 0
        })
        .collect();
    assert_eq!(clause_defs.len(), 2);
    assert!(!clause_defs[0].enclosing_range.is_empty());
    assert!(clause_defs[1].enclosing_range.is_empty());

    // Remote calls/types emit module qualifier references (`beta/`, `strange-module/`, `lists/`, `example_dep/`).
    let beta_mod_refs: Vec<_> = alpha
        .occurrences
        .iter()
        .filter(|occ| occ.symbol == "scip-erlang hex beta 0.2.0 beta/")
        .collect();
    assert_eq!(beta_mod_refs.len(), 4);
    for occ in beta_mod_refs {
        assert_eq!(occurrence_text(&alpha_text, &occ.range), "beta");
    }
    assert!(alpha.occurrences.iter().any(|occ| {
        occ.symbol == "scip-erlang hex beta 0.2.0 strange-module/"
            && occurrence_text(&alpha_text, &occ.range) == "'strange-module'"
    }));
    assert!(
        index
            .external_symbols
            .iter()
            .any(|sym| sym.symbol == "scip-erlang otp stdlib . lists/")
    );
    assert!(
        index
            .external_symbols
            .iter()
            .any(|sym| sym.symbol == "scip-erlang hex example_dep 1.2.3 example_dep/")
    );

    // Deprecation metadata on legacy/1.
    let legacy = alpha
        .symbols
        .iter()
        .find(|symbol| symbol.symbol.ends_with("alpha/legacy(1)."))
        .unwrap();
    assert!(
        legacy
            .documentation
            .iter()
            .any(|doc| doc.contains("Deprecated: use run/1"))
    );

    // Local & remote types and opaque types.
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
            .occurrences
            .iter()
            .any(|occurrence| occurrence.symbol
                == "scip-erlang hex beta 0.2.0 beta/types/`tagged/1`#")
    );
    let beta = document(&index, BETA);
    let secret = beta
        .symbols
        .iter()
        .find(|symbol| symbol.symbol.ends_with("beta/types/`secret/0`#"))
        .unwrap();
    assert!(secret.documentation.iter().any(|doc| doc == "Opaque type."));
    assert!(
        beta.symbols
            .iter()
            .find(|symbol| symbol.symbol.ends_with("beta/"))
            .unwrap()
            .documentation
            .iter()
            .any(|doc| doc == "Beta helper module.")
    );
    // eqWAlizer-typed local variable in beta.erl gets signature_documentation.
    let typed_local = beta
        .symbols
        .iter()
        .find(|symbol| symbol.display_name == "Value" && symbol.symbol.starts_with("local "))
        .unwrap();
    assert_eq!(
        typed_local.signature_documentation.as_ref().unwrap().text,
        "Value :: integer()"
    );

    // Local behaviour callback relationship (with is_implementation + is_reference, no duplicate occurrence).
    let implementation = alpha
        .symbols
        .iter()
        .find(|symbol| symbol.symbol.ends_with("alpha/handle(1)."))
        .unwrap();
    assert!(implementation.relationships.iter().any(|relationship| {
        relationship.is_implementation
            && relationship.is_reference
            && relationship
                .symbol
                .ends_with("alpha_behaviour/callbacks/handle(1).")
    }));
    assert!(
        !alpha.occurrences.iter().any(|occurrence| occurrence
            .symbol
            .ends_with("alpha_behaviour/callbacks/handle(1).")),
        "callback implementation must not emit an overlapping occurrence"
    );

    // External OTP gen_server behaviour callback relationships.
    let server = document(&index, ALPHA_SERVER);
    let init = server
        .symbols
        .iter()
        .find(|symbol| symbol.symbol.ends_with("alpha_server/init(1)."))
        .unwrap();
    assert!(init.relationships.iter().any(|relationship| {
        relationship.is_implementation
            && relationship.is_reference
            && relationship.symbol == "scip-erlang otp stdlib . gen_server/callbacks/init(1)."
    }));
    assert!(index.external_symbols.iter().any(|symbol| {
        symbol.symbol == "scip-erlang otp stdlib . gen_server/callbacks/init(1)."
    }));

    // Same-named function, record, and record field in `(same())#same.same` resolve distinctly.
    let same_line = alpha_text
        .lines()
        .position(|line| line.contains("(same())#same.same"))
        .unwrap() as i32;
    let same_symbols: BTreeSet<_> = alpha
        .occurrences
        .iter()
        .filter(|occurrence| occurrence.range[0] == same_line)
        .filter(|occurrence| occurrence_text(&alpha_text, &occurrence.range) == "same")
        .map(|occurrence| occurrence.symbol.as_str())
        .collect();
    assert_eq!(
        same_symbols,
        BTreeSet::from([
            "scip-erlang hex alpha 0.1.0 alpha/same(0).",
            "scip-erlang hex alpha 0.1.0 alpha/records/same#",
            "scip-erlang hex alpha 0.1.0 alpha/records/same#same.",
        ])
    );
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
fn attaches_narrowed_local_types_to_override_documentation_deterministically() {
    let mut facts = Facts::read(FACTS).unwrap();
    // Mutate the read occurrence of Value in beta.erl to have a narrowed type.
    let read_start = facts
        .var_locations
        .iter()
        .filter(|loc| loc.var_.key.module == "beta" && loc.var_.key.name == "Value")
        .map(|loc| loc.span.start)
        .max()
        .unwrap();
    let read_loc = facts
        .var_locations
        .iter_mut()
        .find(|loc| {
            loc.var_.key.module == "beta"
                && loc.var_.key.name == "Value"
                && loc.span.start == read_start
        })
        .unwrap();
    read_loc.var_.key.type_text = Some("Value :: pos_integer()".into());

    let forward = build(facts, &options()).unwrap().index;
    let beta = document(&forward, BETA);
    let local = beta
        .symbols
        .iter()
        .find(|symbol| symbol.display_name == "Value" && symbol.symbol.starts_with("local "))
        .unwrap();
    assert_eq!(
        local.signature_documentation.as_ref().unwrap().text,
        "Value :: integer()"
    );
    let narrowed = beta
        .occurrences
        .iter()
        .find(|occ| {
            occ.symbol == local.symbol && occ.symbol_roles & SymbolRole::ReadAccess as i32 != 0
        })
        .unwrap();
    assert_eq!(
        narrowed.override_documentation,
        vec!["```erlang\nValue :: pos_integer()\n```"]
    );

    // Reversing var_locations produces the exact same bytes.
    let mut reversed_facts = Facts::read(FACTS).unwrap();
    for loc in &mut reversed_facts.var_locations {
        if loc.span.start == read_start && loc.var_.key.module == "beta" {
            loc.var_.key.type_text = Some("Value :: pos_integer()".into());
        }
    }
    reversed_facts.var_locations.reverse();
    let reversed = build(reversed_facts, &options()).unwrap().index;
    assert_eq!(
        reversed.write_to_bytes().unwrap(),
        forward.write_to_bytes().unwrap()
    );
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
fn streaming_reader_warns_on_unknown_predicates_by_default_and_handles_reversed_object_keys() {
    let mut groups: Vec<Value> = serde_json::from_slice(FACTS).unwrap();
    groups.push(json!({"predicate": "erlang.FuturePredicate.3", "facts": [{"key": {"x": 1}}]}));
    let input = serde_json::to_vec(&groups).unwrap();

    // Default forward-compatible mode warns and skips unknown predicates.
    let facts = Facts::read(input.as_slice()).unwrap();
    assert!(
        facts
            .warnings
            .iter()
            .any(|warning| warning.contains("erlang.FuturePredicate.3"))
    );
    let output = build(facts, &options()).unwrap();
    assert_eq!(
        output.index.write_to_bytes().unwrap(),
        fixture().write_to_bytes().unwrap()
    );

    // Strict schema mode rejects unknown predicates.
    assert!(
        Facts::read_with_options(
            input.as_slice(),
            ReadOptions {
                strict_schema: true
            }
        )
        .unwrap_err()
        .to_string()
        .contains("unsupported")
    );

    // Reversed object keys ("facts" before "predicate") produce identical output.
    let mut reversed_keys = String::from("[");
    for (idx, group) in serde_json::from_slice::<Vec<Value>>(FACTS)
        .unwrap()
        .iter()
        .enumerate()
    {
        if idx > 0 {
            reversed_keys.push(',');
        }
        reversed_keys.push_str("{\"facts\":");
        reversed_keys.push_str(&serde_json::to_string(&group["facts"]).unwrap());
        reversed_keys.push_str(",\"predicate\":");
        reversed_keys.push_str(&serde_json::to_string(&group["predicate"]).unwrap());
        reversed_keys.push('}');
    }
    reversed_keys.push(']');
    let reversed_index = build(Facts::read(reversed_keys.as_bytes()).unwrap(), &options())
        .unwrap()
        .index;
    assert_eq!(
        reversed_index.write_to_bytes().unwrap(),
        fixture().write_to_bytes().unwrap()
    );
}

#[test]
fn rejects_unknown_schema_conflicts_stale_sources_and_invalid_fact_offsets() {
    let mut groups: Vec<Value> = serde_json::from_slice(FACTS).unwrap();
    groups.push(json!({"predicate": "erlang.NewThing.3", "facts": []}));
    let input = serde_json::to_vec(&groups).unwrap();
    assert!(
        Facts::read_with_options(
            input.as_slice(),
            ReadOptions {
                strict_schema: true
            }
        )
        .unwrap_err()
        .to_string()
        .contains("unsupported")
    );

    // Conflicting src.File path for the same id.
    let mut bad_files: Vec<Value> = serde_json::from_slice(FACTS).unwrap();
    bad_files
        .iter_mut()
        .find(|g| g["predicate"] == "src.File")
        .unwrap()["facts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": 1, "key": "conflict.erl"}));
    assert!(
        Facts::read(serde_json::to_vec(&bad_files).unwrap().as_slice())
            .unwrap_err()
            .to_string()
            .contains("conflicting paths")
    );

    // Unsupported AppType value.
    let mut bad_app: Vec<Value> = serde_json::from_slice(FACTS).unwrap();
    bad_app
        .iter_mut()
        .find(|g| g["predicate"] == "erlang.AppInfo.2")
        .unwrap()["facts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"key": {"name": "weird", "type_": 99}}));
    assert!(Facts::read(serde_json::to_vec(&bad_app).unwrap().as_slice()).is_err());

    // Non-empty ErlangToThrift emits an explicit warning instead of silently dropping.
    let mut with_thrift: Vec<Value> = serde_json::from_slice(FACTS).unwrap();
    with_thrift.push(json!({"predicate": "erlang.ErlangToThrift.2", "facts": [{"key": {}}]}));
    let thrift_facts = Facts::read(serde_json::to_vec(&with_thrift).unwrap().as_slice()).unwrap();
    let thrift_out = build(thrift_facts, &options()).unwrap();
    assert!(
        thrift_out
            .warnings
            .iter()
            .any(|warning| warning.contains("Erlang-to-Thrift"))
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
fn warns_when_var_locations_lack_resolved_scope_facts() {
    let mut facts = Facts::read(FACTS).unwrap();
    facts.var_xrefs.clear();
    let output = build(facts, &options()).unwrap();
    assert!(
        output
            .warnings
            .iter()
            .any(|warning| warning.contains("lacked resolved scope facts"))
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
fn lexer_handles_triple_quoted_strings_sigils_base_literals_and_char_escapes() {
    // Triple-quoted strings, OTP 27 sigils, base-16 literals, and char escapes must not confuse tokenizing.
    let code = concat!(
        "f() -> \"\"\"\n  #ff ?M\n  \"\"\", ",
        "~s/escaped \\/ #ff/, ",
        "~S(verbatim #ff \"unclosed), ",
        "~b{#ff}, ~s[#ff], ~s<#ff>, ~s|#ff|, ",
        "~B\"\"\"\n  #ff\n  \"\"\", ",
        "16#ff + $\\x{61} + $\\^a + $\\' + #ff.ff."
    );
    let source = Source::new("example.erl".into(), code.into()).unwrap();
    let full = Span {
        start: 0,
        length: code.len() as u32,
    };
    let record_decl: Declaration = serde_json::from_value(json!({
        "record_": {"key": {"name": "ff", "module": "example", "app": "example"}}
    }))
    .unwrap();
    let rec_span = source
        .identifier_span(full, &record_decl, false)
        .unwrap()
        .unwrap();
    assert_eq!(rec_span.start as usize, code.rfind("#ff.ff").unwrap() + 1);

    let field_decl: Declaration = serde_json::from_value(json!({
        "record_field": {"key": {"record_name": "ff", "field_name": "ff", "module": "example", "app": "example"}}
    }))
    .unwrap();
    let field_span = source
        .identifier_span(full, &field_decl, false)
        .unwrap()
        .unwrap();
    assert_eq!(field_span.start as usize, code.rfind(".ff").unwrap() + 1);
}

#[test]
fn transcodes_latin1_sources_matching_elp_decoded_byte_offsets() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    std::fs::write(
        root.join("lat.erl"),
        b"%% coding: latin-1\n%% caf\xe9\n-module(lat).\n",
    )
    .unwrap();
    // ELP decodes Latin-1 into UTF-8, so `%% caf\xe9\n` has 9 UTF-8 bytes.
    let metadata = FileLines {
        file: 1,
        lengths: vec![19, 9, 14],
        ends_in_newline: true,
    };
    let source = Source::load(&root, "lat.erl", &metadata).unwrap().unwrap();
    assert!(source.text.contains("café"));
    let module_decl: Declaration = serde_json::from_value(json!({
        "module_": {"key": {"file": 1, "name": "lat", "app": "lat"}}
    }))
    .unwrap();
    let span = source
        .identifier_span(
            Span {
                start: 28,
                length: 13,
            },
            &module_decl,
            true,
        )
        .unwrap()
        .unwrap();
    assert_eq!(source.slice(span).unwrap(), "lat");
    assert_eq!(source.range(span).unwrap(), vec![2, 8, 11]);
}

#[test]
fn span_narrowing_falls_back_with_warning_unless_strict_spans_is_enabled() {
    let mut facts = Facts::read(FACTS).unwrap();
    // Point a function xref at a valid UTF-8 span that does not contain the target function name.
    let alpha_xrefs = facts
        .xrefs
        .iter_mut()
        .find(|x| facts.files.get(&x.file).map(String::as_str) == Some(ALPHA))
        .unwrap();
    let target_xref = alpha_xrefs
        .xrefs
        .iter_mut()
        .find(|x| matches!(&x.target, Declaration::Function(f) if f.key.fqn.name == "twice"))
        .unwrap();
    // Bytes 0..7 in alpha.erl are "-module" (valid UTF-8, does not contain "twice").
    target_xref.source = Span {
        start: 0,
        length: 7,
    };

    let mut strict_opts = options();
    strict_opts.strict_spans = true;
    assert!(build(Facts::read(FACTS).unwrap(), &strict_opts).is_ok());

    let lenient = build(facts, &options()).unwrap();
    assert!(
        lenient
            .warnings
            .iter()
            .any(|warning| warning.contains("falling back to raw ELP span"))
    );

    // Re-create mutated facts to verify strict_spans fails.
    let mut strict_facts = Facts::read(FACTS).unwrap();
    let alpha_xrefs = strict_facts
        .xrefs
        .iter_mut()
        .find(|x| strict_facts.files.get(&x.file).map(String::as_str) == Some(ALPHA))
        .unwrap();
    let target_xref = alpha_xrefs
        .xrefs
        .iter_mut()
        .find(|x| matches!(&x.target, Declaration::Function(f) if f.key.fqn.name == "twice"))
        .unwrap();
    target_xref.source = Span {
        start: 0,
        length: 7,
    };
    assert!(
        build(strict_facts, &strict_opts)
            .err()
            .unwrap()
            .to_string()
            .contains("cannot locate identifier")
    );
}

#[test]
fn excludes_matching_paths_and_promotes_referenced_symbols_to_external() {
    assert!(is_excluded(
        "apps/beta/src/beta.erl",
        &["apps/beta/".into()]
    ));
    assert!(is_excluded(
        "apps/alpha/src/alpha_server.erl",
        &["**/*_server.erl".into()]
    ));
    assert!(!is_excluded(
        "apps/alpha/src/alpha.erl",
        &["apps/beta/".into(), "**/*_server.erl".into()]
    ));

    let mut opts = options();
    opts.exclude = vec!["apps/beta/".into(), "**/*_server.erl".into()];
    let output = build(Facts::read(FACTS).unwrap(), &opts).unwrap();
    assert_index_integrity(&output.index, &root());
    assert!(
        !output
            .index
            .documents
            .iter()
            .any(|doc| doc.relative_path.starts_with("apps/beta/")
                || doc.relative_path.ends_with("_server.erl"))
    );
    // References from alpha.erl into excluded beta.erl must appear in external_symbols.
    assert!(
        output
            .index
            .external_symbols
            .iter()
            .any(|sym| sym.symbol == "scip-erlang hex beta 0.2.0 beta/twice(1).")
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
fn accepts_empty_sources_symlinked_roots_and_rejects_paths_escaping_the_root() {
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
        // Symlinked absolute path pointing inside root should resolve cleanly.
        let alias = directory.path().join("alias_root");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert!(
            Source::load(&root, alias.join("empty.erl").to_str().unwrap(), &metadata)
                .unwrap()
                .is_some()
        );
        // Symlink inside root pointing outside root must be excluded.
        std::os::unix::fs::symlink(outside.path(), root.join("escape.erl")).unwrap();
        assert!(
            Source::load(&root, "escape.erl", &metadata)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn chooses_field_and_record_names_without_confusing_same_named_entities() {
    let field: Declaration = serde_json::from_value(json!({
        "record_field": {"key": {"record_name": "same", "field_name": "same", "module": "example", "app": "example"}}
    })).unwrap();
    for (text, expected) in [
        ("#same.same", 6),
        ("#same{same = same()}", 6),
        ("same = same()", 0),
        ("same :: same:same()", 0),
        ("(same())#same.same", 14),
        ("same()#same.same", 12),
    ] {
        let source = Source::new("example.erl".into(), text.into()).unwrap();
        let selected = source
            .identifier_span(
                Span {
                    start: 0,
                    length: text.len() as u32,
                },
                &field,
                false,
            )
            .unwrap()
            .unwrap();
        assert_eq!(selected.start, expected, "text: {text}");
        assert_eq!(source.slice(selected).unwrap(), "same");
    }

    let record: Declaration = serde_json::from_value(json!({
        "record_": {"key": {"name": "same", "module": "example", "app": "example"}}
    }))
    .unwrap();
    let text = "(same())#same.same";
    let source = Source::new("example.erl".into(), text.into()).unwrap();
    let selected = source
        .identifier_span(
            Span {
                start: 0,
                length: text.len() as u32,
            },
            &record,
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(selected.start, 9);
    assert_eq!(source.slice(selected).unwrap(), "same");
}

#[test]
fn refuses_to_overwrite_a_source_or_directory_and_writes_decodable_protobuf_atomically() {
    let index = fixture();
    let source = root().join(ALPHA);
    let original = std::fs::read(&source).unwrap();
    assert!(write_atomic(&index, &source, &root()).is_err());
    assert_eq!(std::fs::read(source).unwrap(), original);
    let directory = tempfile::tempdir().unwrap();
    // Directory target must be rejected clearly.
    assert!(write_atomic(&index, directory.path(), &root()).is_err());
    let output = directory.path().join("index.scip");
    std::fs::write(&output, "previous index").unwrap();
    write_atomic(&index, &output, &root()).unwrap();
    let decoded = Index::parse_from_bytes(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(decoded, index);
}

#[test]
fn unknown_application_names_and_invalid_package_components_are_validated() {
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
    for invalid in [".", " leading", "trailing ", "bad\nname"] {
        options.unknown_application = Some(invalid.into());
        assert!(
            scip_erlang::symbols::Symbols {
                options: &options,
                apps: &apps
            }
            .information(&declaration)
            .is_err(),
            "should reject invalid application name {invalid:?}"
        );
    }
    options.unknown_application = Some("my app".into());
    options
        .application_versions
        .insert("my app".into(), ".".into());
    assert!(
        scip_erlang::symbols::Symbols {
            options: &options,
            apps: &apps
        }
        .information(&declaration)
        .is_err(),
        "should reject '.' as version"
    );
    options
        .application_versions
        .insert("my app".into(), "1.0.0".into());
    let information = scip_erlang::symbols::Symbols {
        options: &options,
        apps: &apps,
    }
    .information(&declaration)
    .unwrap();
    let parsed = parse_symbol(&information.symbol).unwrap();
    assert_eq!(parsed.package.as_ref().unwrap().name, "my app");
    assert_eq!(parsed.package.as_ref().unwrap().version, "1.0.0");
}

#[test]
fn discovers_versions_from_app_src_and_rebar_lock_with_otp_version_support() {
    use scip_erlang::versions::{discover, parse_app_file, parse_rebar_lock};

    assert_eq!(
        parse_app_file("{application, demo, [{vsn, \"1.2.3\"}, {applications, [stdlib]}]}."),
        Some(("demo".into(), "1.2.3".into()))
    );
    assert_eq!(
        parse_app_file("{application, dynamic, [{vsn, git}]}."),
        None
    );

    let lock = r#"{"1.2.0",
[{<<"cowlib">>,{pkg,<<"cowlib">>,<<"2.13.0">>},1},
 {<<"custom_git">>,{git,"https://example.com/custom.git",{tag,"v0.9.1"}},0},
 {<<"ref_git">>,{git,"https://example.com/ref.git",{ref,"abcdef1234"}},0}]}.
"#;
    let parsed_lock = parse_rebar_lock(lock);
    assert_eq!(
        parsed_lock.get("cowlib").map(String::as_str),
        Some("2.13.0")
    );
    assert_eq!(
        parsed_lock.get("custom_git").map(String::as_str),
        Some("v0.9.1")
    );
    assert_eq!(
        parsed_lock.get("ref_git").map(String::as_str),
        Some("abcdef1234")
    );

    // Workspace discovery reads alpha=0.1.0 and beta=0.2.0 from their .app.src files.
    let discovered = discover(&root()).unwrap();
    assert_eq!(
        discovered.applications.get("alpha").map(String::as_str),
        Some("0.1.0")
    );
    assert_eq!(
        discovered.applications.get("beta").map(String::as_str),
        Some("0.2.0")
    );

    // otp_version populates OTP packages while preserving per-app overrides.
    let mut opts = options();
    opts.symbols.otp_version = Some("27.3".into());
    let index = build(Facts::read(FACTS).unwrap(), &opts).unwrap().index;
    assert!(
        index
            .external_symbols
            .iter()
            .any(|sym| sym.symbol == "scip-erlang otp stdlib 27.3 lists/reverse(1).")
    );
}

#[test]
fn parses_multi_clause_heads_and_record_fields_across_guards_cases_and_binaries() {
    let code = concat!(
        "-record(complex, {a = <<1, 2>>, b = {3, 4} :: {integer(), integer()}, 'c-field'}).\n",
        "f(X) when X > 0; X < -5 ->\n",
        "    case X of\n",
        "        1 -> ok;\n",
        "        _ -> f(0)\n",
        "    end;\n",
        "f(_) ->\n",
        "    F = fun Step(0) -> 0; Step(N) -> Step(N - 1) end,\n",
        "    F(1).\n"
    );
    let source = Source::new("complex.erl".into(), code.into()).unwrap();
    let rec_end = code.find('\n').unwrap();
    let fields = source
        .record_field_spans(Span {
            start: 0,
            length: rec_end as u32,
        })
        .unwrap();
    let names: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["a", "b", "c-field"]);

    let fn_start = rec_end + 1;
    let heads = source
        .function_clause_head_spans(
            Span {
                start: fn_start as u32,
                length: (code.len() - fn_start) as u32,
            },
            "f",
        )
        .unwrap();
    assert_eq!(heads.len(), 2);
    for head in heads {
        assert_eq!(source.slice(head).unwrap(), "f");
    }
}

#[test]
fn handles_macro_named_records_and_fields_and_avoids_header_anchor_collisions() {
    // Idiomatic RabbitMQ/OTP patterns: `-record(?MODULE, ...)`, `-record(?STATE, ...)`, `State#?MODULE.?FUNCTION_NAME`.
    let code = concat!(
        "-record(?MODULE, {cfg}).\n",
        "-record(?STATE, {cfg}).\n",
        "f(S) -> {S#?MODULE.?FUNCTION_NAME, #?MODULE{cfg = 1}}.\n"
    );
    let source = Source::new("ra_log.erl".into(), code.into()).unwrap();
    let rec_mod: Declaration = serde_json::from_value(json!({
        "record_": {"key": {"name": "ra_log", "module": "ra_log", "app": "ra"}}
    }))
    .unwrap();
    let line0_end = code.find('\n').unwrap();
    let s1 = source
        .identifier_span(
            Span {
                start: 0,
                length: line0_end as u32,
            },
            &rec_mod,
            true,
        )
        .unwrap()
        .unwrap();
    assert_eq!(source.slice(s1).unwrap(), "MODULE");

    let rec_state: Declaration = serde_json::from_value(json!({
        "record_": {"key": {"name": "[missing name]", "module": "ra_log", "app": "ra"}}
    }))
    .unwrap();
    let line1_start = line0_end + 1;
    let line1_end = code[line1_start..].find('\n').unwrap();
    let s2 = source
        .identifier_span(
            Span {
                start: line1_start as u32,
                length: line1_end as u32,
            },
            &rec_state,
            true,
        )
        .unwrap()
        .unwrap();
    assert_eq!(source.slice(s2).unwrap(), "STATE");

    let macro_field: Declaration = serde_json::from_value(json!({
        "record_field": {"key": {"record_name": "ra_log", "field_name": "?FUNCTION_NAME", "module": "ra_log", "app": "ra"}}
    }))
    .unwrap();
    let field_pos = code.find(".?FUNCTION_NAME").unwrap();
    let s3 = source
        .identifier_span(
            Span {
                start: field_pos as u32,
                length: ".?FUNCTION_NAME".len() as u32,
            },
            &macro_field,
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(source.slice(s3).unwrap(), "FUNCTION_NAME");

    // Header file starting immediately with a 1-char function `a() -> ok.` must NOT collide with synthetic header anchor `[0,0,1]`.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("t.hrl"), "a() -> ok.\n").unwrap();
    let minimal = json!([
        {"predicate": "src.File", "facts": [{"id": 1, "key": "t.hrl"}]},
        {"predicate": "src.FileLines", "facts": [{"key": {"file": 1, "lengths": [11], "endsInNewline": true}}]},
        {"predicate": "erlang.DeclarationLocation.2", "facts": [
            {"key": {"declaration": {"header_": {"key": {"name": "t.hrl", "app": "demo"}}}, "file": 1, "span": {"start": 0, "length": 11}}},
            {"key": {"declaration": {"func": {"key": {"fqn": {"module": "t.hrl", "name": "a", "arity": 0}, "app": "demo"}}}, "file": 1, "span": {"start": 0, "length": 10}}}
        ]}
    ]);
    let facts = Facts::read(serde_json::to_vec(&minimal).unwrap().as_slice()).unwrap();
    let index = build(
        facts,
        &IndexOptions {
            root: root.clone(),
            ..Default::default()
        },
    )
    .unwrap()
    .index;
    assert_index_integrity(&index, &root);
    let doc = &index.documents[0];
    assert!(
        doc.symbols
            .iter()
            .any(|s| s.symbol == "scip-erlang hex demo . headers/`t.hrl`:")
    );
    assert!(
        doc.symbols
            .iter()
            .any(|s| s.symbol == "scip-erlang hex demo . `t.hrl`/a(0).")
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

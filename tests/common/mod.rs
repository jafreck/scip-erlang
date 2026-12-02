use std::collections::BTreeSet;
use std::path::Path;

use scip::symbol::{format_symbol, parse_symbol};
use scip::types::{Index, PositionEncoding};

pub fn occurrence_text<'a>(text: &'a str, range: &[i32]) -> &'a str {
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
    assert!(end > start, "empty or reversed occurrence range {range:?}");
    &text[start..end]
}

pub fn assert_index_integrity(index: &Index, root: &Path) {
    let external: BTreeSet<_> = index.external_symbols.iter().map(|x| &x.symbol).collect();
    let global: BTreeSet<_> = index
        .documents
        .iter()
        .flat_map(|doc| &doc.symbols)
        .filter(|symbol| !symbol.symbol.starts_with("local "))
        .map(|symbol| &symbol.symbol)
        .collect();
    assert!(
        external.is_disjoint(&global),
        "external and defined symbols overlap"
    );
    for ext in &index.external_symbols {
        assert_eq!(
            format_symbol(parse_symbol(&ext.symbol).unwrap()),
            ext.symbol,
            "non-canonical external symbol {}",
            ext.symbol
        );
    }
    let mut seen_paths = BTreeSet::new();
    for doc in &index.documents {
        assert!(
            seen_paths.insert(doc.relative_path.as_str()),
            "duplicate document {}",
            doc.relative_path
        );
        assert_eq!(
            doc.position_encoding.enum_value().unwrap(),
            PositionEncoding::UTF8CodeUnitOffsetFromLineStart
        );
        let raw = std::fs::read(root.join(&doc.relative_path)).unwrap();
        let text = match String::from_utf8(raw) {
            Ok(s) => s,
            Err(err) => err.into_bytes().into_iter().map(char::from).collect(),
        };
        let local: BTreeSet<_> = doc.symbols.iter().map(|symbol| &symbol.symbol).collect();
        for information in &doc.symbols {
            assert_eq!(
                format_symbol(parse_symbol(&information.symbol).unwrap()),
                information.symbol,
                "non-canonical symbol {}",
                information.symbol
            );
            for relationship in &information.relationships {
                assert!(
                    relationship.is_definition
                        || relationship.is_reference
                        || relationship.is_implementation
                        || relationship.is_type_definition,
                    "relationship without flags on {}",
                    information.symbol
                );
                assert!(
                    global.contains(&relationship.symbol)
                        || external.contains(&relationship.symbol)
                        || local.contains(&relationship.symbol),
                    "unresolved relationship to {} from {}",
                    relationship.symbol,
                    information.symbol
                );
            }
        }
        let mut seen_ranges = BTreeSet::new();
        for occurrence in &doc.occurrences {
            assert!(
                local.contains(&occurrence.symbol)
                    || global.contains(&occurrence.symbol)
                    || external.contains(&occurrence.symbol),
                "unresolved occurrence {} in {}",
                occurrence.symbol,
                doc.relative_path
            );
            assert_eq!(
                format_symbol(parse_symbol(&occurrence.symbol).unwrap()),
                occurrence.symbol,
                "non-canonical occurrence symbol {}",
                occurrence.symbol
            );
            assert!(
                seen_ranges.insert(occurrence.range.clone()),
                "duplicate occurrence range {:?} in {} (symbol {})",
                occurrence.range,
                doc.relative_path,
                occurrence.symbol
            );
            occurrence_text(&text, &occurrence.range);
            if !occurrence.enclosing_range.is_empty() {
                occurrence_text(&text, &occurrence.enclosing_range);
            }
        }
    }
}

#[allow(dead_code)]
pub fn copy_dir_recursive(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

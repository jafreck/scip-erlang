use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use scip::types::symbol_information::Kind;
use scip::types::{
    Document, Index, Metadata, Occurrence, PositionEncoding, Relationship, Signature,
    SymbolInformation, SymbolRole, SyntaxKind, TextEncoding, ToolInfo,
};

use crate::glean::{Declaration, Facts, Key, Module, Named, RecordField, Span};
use crate::source::Source;
use crate::symbols::{SymbolOptions, Symbols, syntax_kind};

#[derive(Debug, Default)]
pub struct IndexOptions {
    pub root: PathBuf,
    pub symbols: SymbolOptions,
    /// Relative path prefixes or glob patterns (`*`, `**`, `?`) to omit from indexed documents.
    pub exclude: Vec<String>,
    /// Fail instead of warning and falling back when identifier span narrowing cannot locate a token.
    pub strict_spans: bool,
}

pub struct IndexOutput {
    pub index: Index,
    pub warnings: Vec<String>,
}

type LocalTypesBySpan = BTreeMap<(u32, u32), BTreeSet<String>>;

struct Scope {
    declaration: Declaration,
    symbol: String,
    span: Span,
}

struct IndexedDocument {
    source: Source,
    occurrences: BTreeMap<(u32, u32, String), Occurrence>,
    defined: BTreeSet<String>,
    locals: BTreeMap<String, SymbolInformation>,
    scopes: Vec<Scope>,
}

impl IndexedDocument {
    fn enclosing(&self, span: Span) -> Option<&Scope> {
        self.scopes
            .iter()
            .filter(|scope| scope.span.contains(span))
            .min_by_key(|scope| scope.span.length)
    }

    fn occurrence(
        &mut self,
        span: Span,
        symbol: &str,
        roles: i32,
        syntax: SyntaxKind,
        documentation: Option<String>,
        enclosing: Option<Span>,
    ) -> Result<()> {
        ensure!(span.length > 0, "cannot emit an empty SCIP occurrence");
        let range = self.source.range(span)?;
        let enclosing_range = enclosing
            .map(|range| self.source.range(range))
            .transpose()?
            .unwrap_or_default();
        let occurrence = self
            .occurrences
            .entry((span.start, span.length, symbol.into()))
            .or_insert_with(|| Occurrence {
                range,
                symbol: symbol.into(),
                syntax_kind: syntax.into(),
                enclosing_range,
                ..Default::default()
            });
        occurrence.symbol_roles |= roles;
        if roles & SymbolRole::Definition as i32 != 0 {
            occurrence.syntax_kind = syntax.into();
        }
        if let Some(documentation) = documentation {
            occurrence.override_documentation.push(documentation);
        }
        Ok(())
    }
}

fn known_file(facts: &Facts, file: u32) -> Result<&str> {
    facts
        .files
        .get(&file)
        .map(String::as_str)
        .with_context(|| format!("ELP fact references unknown file id {file}"))
}

fn remember(
    pool: &mut BTreeMap<String, SymbolInformation>,
    symbols: &Symbols<'_>,
    declaration: &Declaration,
) -> Result<String> {
    let information = symbols.information(declaration)?;
    let symbol = information.symbol.clone();
    pool.entry(symbol.clone()).or_insert(information);
    Ok(symbol)
}

fn add_signature(signatures: &mut BTreeMap<String, BTreeSet<String>>, symbol: &str, text: &str) {
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        signatures
            .entry(symbol.into())
            .or_default()
            .insert(trimmed.into());
    }
}

fn strip_erlang_code_fence(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("```erlang")?;
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    let inner = rest.strip_suffix("```")?.trim();
    (!inner.is_empty() && !inner.contains("```")).then_some(inner)
}

fn unescape_erlang_string(inner: &str) -> Option<String> {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let esc = chars.next()?;
        let decoded = match esc {
            'b' => '\u{8}',
            'd' => '\u{7f}',
            'e' => '\u{1b}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            's' => ' ',
            't' => '\t',
            'v' => '\u{b}',
            '\\' | '"' | '\'' => esc,
            '\n' => continue,
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                continue;
            }
            _ => return None,
        };
        out.push(decoded);
    }
    Some(out)
}

fn clean_doc_attribute(text: &str) -> String {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("-doc") else {
        return trimmed.to_string();
    };
    if !rest
        .chars()
        .next()
        .is_some_and(|ch| ch.is_whitespace() || ch == '(')
    {
        return trimmed.to_string();
    }
    let Some(body) = rest.trim().strip_suffix('.') else {
        return trimmed.to_string();
    };
    let mut body = body.trim();
    if let Some(inner) = body.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        body = inner.trim();
    }
    // OTP 27 triple-quoted -doc """...""".
    if body.starts_with("\"\"\"") {
        let open_quotes = body.bytes().take_while(|&b| b == b'"').count();
        let after_open = &body[open_quotes..];
        if let Some(after_nl) = after_open
            .trim_start_matches([' ', '\t'])
            .strip_prefix("\r\n")
            .or_else(|| {
                after_open
                    .trim_start_matches([' ', '\t'])
                    .strip_prefix('\n')
            })
        {
            if let Some(before_close) = after_nl.strip_suffix(&"\"".repeat(open_quotes)) {
                let indent = before_close
                    .rsplit('\n')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches('\r');
                if indent.chars().all(|c| c == ' ' || c == '\t') {
                    let content = before_close
                        .strip_suffix(indent)
                        .unwrap_or(before_close)
                        .trim_end_matches(['\r', '\n']);
                    let dedented: Vec<&str> = content
                        .lines()
                        .map(|line| {
                            let line = line.strip_suffix('\r').unwrap_or(line);
                            line.strip_prefix(indent).unwrap_or(line)
                        })
                        .collect();
                    let joined = dedented.join("\n").trim().to_string();
                    if !joined.is_empty() {
                        return joined;
                    }
                }
            }
        }
        return trimmed.to_string();
    }
    // Single-quoted-pair string literal -doc "...".
    if let Some(inner) = body.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        if let Some(unescaped) = unescape_erlang_string(inner) {
            let cleaned = unescaped.trim();
            if !cleaned.is_empty() {
                return cleaned.to_string();
            }
        }
    }
    trimmed.to_string()
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    fn rec(p: &[char], t: &[char], memo: &mut BTreeMap<(usize, usize), bool>) -> bool {
        if let Some(&cached) = memo.get(&(p.len(), t.len())) {
            return cached;
        }
        let matched = match p {
            [] => t.is_empty(),
            ['*', '*', '/', rest @ ..] => {
                rec(rest, t, memo) || (!t.is_empty() && rec(p, &t[1..], memo))
            }
            ['*', '*', rest @ ..] => rec(rest, t, memo) || (!t.is_empty() && rec(p, &t[1..], memo)),
            ['*', rest @ ..] => {
                rec(rest, t, memo) || (!t.is_empty() && t[0] != '/' && rec(p, &t[1..], memo))
            }
            ['?', rest @ ..] => !t.is_empty() && t[0] != '/' && rec(rest, &t[1..], memo),
            [c, rest @ ..] => !t.is_empty() && t[0] == *c && rec(rest, &t[1..], memo),
        };
        memo.insert((p.len(), t.len()), matched);
        matched
    }
    let mut memo = BTreeMap::new();
    rec(&pat, &txt, &mut memo)
}

pub fn is_excluded(relative_path: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|raw| {
        let normalized = raw.replace('\\', "/");
        let pattern = normalized.trim_start_matches("./");
        if pattern.is_empty() {
            return false;
        }
        if pattern.contains('*') || pattern.contains('?') {
            glob_matches(pattern, relative_path)
        } else if let Some(prefix) = pattern.strip_suffix('/') {
            relative_path.starts_with(pattern) || relative_path.contains(&format!("/{prefix}/"))
        } else {
            relative_path == pattern || relative_path.starts_with(&format!("{pattern}/"))
        }
    })
}

fn narrow_span(
    source: &Source,
    span: Span,
    declaration: &Declaration,
    definition: bool,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<Option<Span>> {
    match source.identifier_span(span, declaration, definition) {
        Ok(narrowed) => Ok(narrowed),
        Err(err) if !strict => {
            // Still require the raw ELP span to be a valid, non-empty UTF-8 slice.
            source.slice(span)?;
            if span.length == 0 {
                return Ok(None);
            }
            warnings.push(format!(
                "{err}; falling back to raw ELP span in {}",
                source.relative_path
            ));
            Ok(Some(span))
        }
        Err(err) => Err(err),
    }
}

fn narrow_var_span(
    source: &Source,
    span: Span,
    name: &str,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<Span> {
    match source.variable_span(span, name) {
        Ok(narrowed) => Ok(narrowed),
        Err(err) if !strict => {
            source.slice(span)?;
            ensure!(span.length > 0, "{err}");
            warnings.push(format!(
                "{err}; falling back to raw ELP span in {}",
                source.relative_path
            ));
            Ok(span)
        }
        Err(err) => Err(err),
    }
}

fn is_outside_root(path: &Path, root: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    match path.canonicalize() {
        Ok(canonical) => !canonical.starts_with(root),
        Err(_) => !path.starts_with(root),
    }
}

pub fn build(facts: Facts, options: &IndexOptions) -> Result<IndexOutput> {
    let root = options
        .root
        .canonicalize()
        .context("cannot resolve project root")?;
    ensure!(root.is_dir(), "project root is not a directory");
    let symbols = Symbols {
        options: &options.symbols,
        apps: &facts.apps,
    };
    for file in facts
        .locations
        .iter()
        .map(|location| location.file)
        .chain(facts.xrefs.iter().map(|file| file.file))
        .chain(facts.var_xrefs.iter().map(|file| file.file))
        .chain(facts.var_locations.iter().map(|location| location.file))
        .chain(facts.comments.iter().map(|comment| comment.file))
        .chain(facts.macro_usages.iter().map(|usage| usage.file))
    {
        let path = Path::new(known_file(&facts, file)?);
        ensure!(
            is_outside_root(path, &root) || facts.lines.contains_key(&file),
            "missing src.FileLines for indexed source {}; ELP export may be incomplete",
            path.display()
        );
    }
    let mut warnings = facts.warnings.clone();
    let mut documents: BTreeMap<String, IndexedDocument> = BTreeMap::new();
    let mut file_documents = BTreeMap::new();
    for (file, lines) in &facts.lines {
        let path = known_file(&facts, *file)?;
        if let Some(source) = Source::load(&root, path, lines)? {
            if is_excluded(&source.relative_path, &options.exclude) {
                continue;
            }
            file_documents.insert(*file, source.relative_path.clone());
            documents
                .entry(source.relative_path.clone())
                .or_insert_with(|| IndexedDocument {
                    source,
                    occurrences: BTreeMap::new(),
                    defined: BTreeSet::new(),
                    locals: BTreeMap::new(),
                    scopes: Vec::new(),
                });
        }
    }
    ensure!(
        !documents.is_empty(),
        "no indexed Erlang sources lie inside project root {}",
        root.display()
    );
    let mut pool = BTreeMap::new();
    let mut signatures = BTreeMap::new();
    let mut referenced = BTreeSet::new();
    for declaration in &facts.declarations {
        remember(&mut pool, &symbols, declaration)?;
    }
    for definition in &facts.definitions {
        let symbol = remember(&mut pool, &symbols, &definition.declaration)?;
        pool.get_mut(&symbol)
            .context("missing normalized declaration")?
            .documentation
            .extend(definition.documentation.iter().cloned());
        if let Some(signature) = &definition.signature {
            add_signature(&mut signatures, &symbol, signature);
        }
    }
    for definition in &facts.module_definitions {
        let declaration = Declaration::Module(definition.declaration.clone());
        let symbol = remember(&mut pool, &symbols, &declaration)?;
        let information = pool
            .get_mut(&symbol)
            .context("missing module declaration")?;
        if !definition.behaviours.is_empty() {
            let mut behaviours = definition.behaviours.clone();
            behaviours.sort();
            behaviours.dedup();
            information
                .documentation
                .push(format!("Behaviours: {}.", behaviours.join(", ")));
        }
        if let Some(link) = &definition.exdoc_link {
            information
                .documentation
                .push(format!("[Module documentation]({link})"));
        }
    }
    let mut deferred_headers: Vec<(String, String, Span)> = Vec::new();
    for location in &facts.locations {
        known_file(&facts, location.file)?;
        let symbol = remember(&mut pool, &symbols, &location.declaration)?;
        let Some(path) = file_documents.get(&location.file) else {
            continue;
        };
        let document = documents.get_mut(path).context("missing source document")?;
        document.source.slice(location.span)?;
        document.defined.insert(symbol.clone());
        if matches!(location.declaration, Declaration::Header(_)) {
            deferred_headers.push((path.clone(), symbol, location.span));
            continue;
        }
        if matches!(location.declaration, Declaration::Function(_)) {
            document.scopes.push(Scope {
                declaration: location.declaration.clone(),
                symbol: symbol.clone(),
                span: location.span,
            });
        }
        if let Some(span) = narrow_span(
            &document.source,
            location.span,
            &location.declaration,
            true,
            options.strict_spans,
            &mut warnings,
        )? {
            document.occurrence(
                span,
                &symbol,
                SymbolRole::Definition as i32,
                syntax_kind(&location.declaration, true),
                None,
                Some(location.span),
            )?;
            // Emit Definition occurrences on subsequent heads of multi-clause functions.
            if let Declaration::Function(function) = &location.declaration {
                if let Ok(clause_heads) = document
                    .source
                    .function_clause_head_spans(location.span, &function.key.fqn.name)
                {
                    for head in clause_heads {
                        if head != span {
                            document.occurrence(
                                head,
                                &symbol,
                                SymbolRole::Definition as i32,
                                syntax_kind(&location.declaration, true),
                                None,
                                None,
                            )?;
                        }
                    }
                }
            }
        }
        // Synthesize record-field definitions for records defined in `.hrl` headers,
        // where ELP omits `RecordFieldDeclaration` locations.
        if path.ends_with(".hrl") {
            if let Declaration::Record(record) = &location.declaration {
                if let Ok(fields) = document.source.record_field_spans(location.span) {
                    for (field_name, field_span) in fields {
                        let field_decl = Declaration::RecordField(Key {
                            key: RecordField {
                                record_name: record.key.name.clone(),
                                field_name,
                                module: record.key.module.clone(),
                                app: record.key.app.clone(),
                            },
                        });
                        let field_symbol = remember(&mut pool, &symbols, &field_decl)?;
                        if document.defined.insert(field_symbol.clone()) {
                            document.occurrence(
                                field_span,
                                &field_symbol,
                                SymbolRole::Definition as i32,
                                syntax_kind(&field_decl, true),
                                None,
                                None,
                            )?;
                        }
                    }
                }
            }
        }
    }
    for (path, symbol, location_span) in deferred_headers {
        let document = documents
            .get_mut(&path)
            .context("missing header document")?;
        if let Some(span) = document.source.text.chars().next().map(|ch| Span {
            start: 0,
            length: ch.len_utf8() as u32,
        }) {
            // Skip the synthetic first-character anchor if a real declaration already occupies that exact span.
            let occupied = document
                .occurrences
                .keys()
                .any(|(start, length, _)| *start == span.start && *length == span.length);
            if !occupied {
                document.occurrence(
                    span,
                    &symbol,
                    SymbolRole::Definition as i32,
                    SyntaxKind::StringLiteral,
                    None,
                    Some(location_span),
                )?;
            }
        }
    }
    for comment in &facts.comments {
        known_file(&facts, comment.file)?;
        let symbol = remember(&mut pool, &symbols, &comment.declaration)?;
        let text = match &comment.text {
            Some(text) => Some(text.as_str()),
            None => file_documents
                .get(&comment.file)
                .and_then(|path| documents.get(path))
                .map(|document| document.source.slice(comment.span))
                .transpose()?,
        };
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            if let Some(code) = strip_erlang_code_fence(text) {
                add_signature(&mut signatures, &symbol, code);
            } else {
                pool.get_mut(&symbol)
                    .context("missing documented declaration")?
                    .documentation
                    .push(clean_doc_attribute(text));
            }
        }
    }
    for file in &facts.xrefs {
        known_file(&facts, file.file)?;
        let Some(path) = file_documents.get(&file.file) else {
            continue;
        };
        let document = documents
            .get_mut(path)
            .context("missing reference document")?;
        for xref in &file.xrefs {
            let symbol = remember(&mut pool, &symbols, &xref.target)?;
            referenced.insert(symbol.clone());
            let mut implemented_callback = false;
            if let Declaration::Callback(callback) = &xref.target {
                for scope in &document.scopes {
                    if let Declaration::Function(function) = &scope.declaration {
                        if scope.span.contains(xref.source)
                            && function.key.fqn.name == callback.key.name
                            && Some(function.key.fqn.arity) == callback.key.arity
                        {
                            pool.get_mut(&scope.symbol)
                                .context("missing behaviour implementation")?
                                .relationships
                                .push(Relationship {
                                    symbol: symbol.clone(),
                                    is_reference: true,
                                    is_implementation: true,
                                    ..Default::default()
                                });
                            implemented_callback = true;
                        }
                    }
                }
            }
            if implemented_callback {
                continue;
            }
            if let Some(span) = narrow_span(
                &document.source,
                xref.source,
                &xref.target,
                false,
                options.strict_spans,
                &mut warnings,
            )? {
                document.occurrence(
                    span,
                    &symbol,
                    if matches!(xref.target, Declaration::Header(_)) {
                        SymbolRole::Import as i32
                    } else {
                        0
                    },
                    syntax_kind(&xref.target, false),
                    None,
                    None,
                )?;
                // Emit a module reference on the qualifier in remote calls/types (e.g. `beta` in `beta:twice(X)`).
                let remote_module = match &xref.target {
                    Declaration::Function(f) => Some((&f.key.fqn.module, &f.key.app)),
                    Declaration::Type(t) => Some((&t.key.module, &t.key.app)),
                    _ => None,
                };
                if let Some((module_name, app_name)) = remote_module {
                    if let Ok(Some(mod_span)) =
                        document
                            .source
                            .remote_module_span(xref.source, module_name, &xref.target)
                    {
                        if mod_span != span {
                            let mod_decl = Declaration::Module(Key {
                                key: Module {
                                    file: 0,
                                    name: module_name.clone(),
                                    app: app_name.clone(),
                                },
                            });
                            let mod_symbol = remember(&mut pool, &symbols, &mod_decl)?;
                            referenced.insert(mod_symbol.clone());
                            document.occurrence(
                                mod_span,
                                &mod_symbol,
                                0,
                                SyntaxKind::IdentifierModule,
                                None,
                                None,
                            )?;
                        }
                    }
                }
            }
        }
    }
    let mut local_bindings: BTreeMap<(String, String), Span> = BTreeMap::new();
    for file in &facts.var_xrefs {
        known_file(&facts, file.file)?;
        let Some(path) = file_documents.get(&file.file) else {
            continue;
        };
        let document = documents
            .get_mut(path)
            .context("missing variable document")?;
        for xref in &file.xrefs {
            ensure!(
                !xref.target_name.is_empty(),
                "ELP emitted an unnamed local variable"
            );
            let symbol = format!("local {}", xref.target_span_start);
            let binding = narrow_var_span(
                &document.source,
                Span {
                    start: xref.target_span_start,
                    length: u32::try_from(xref.target_name.len())?,
                },
                &xref.target_name,
                options.strict_spans,
                &mut warnings,
            )?;
            local_bindings.insert((path.clone(), symbol.clone()), binding);
            let enclosing_symbol = document
                .enclosing(binding)
                .map(|scope| scope.symbol.clone())
                .unwrap_or_default();
            let information =
                document
                    .locals
                    .entry(symbol.clone())
                    .or_insert_with(|| SymbolInformation {
                        symbol: symbol.clone(),
                        display_name: xref.target_name.clone(),
                        kind: Kind::Variable.into(),
                        enclosing_symbol,
                        ..Default::default()
                    });
            ensure!(
                information.display_name == xref.target_name,
                "ELP emitted conflicting local bindings at {} in {path}",
                xref.target_span_start
            );
            document.occurrence(
                binding,
                &symbol,
                SymbolRole::Definition as i32 | SymbolRole::WriteAccess as i32,
                SyntaxKind::IdentifierLocal,
                None,
                None,
            )?;
            for source in &xref.sources {
                let span = narrow_var_span(
                    &document.source,
                    *source,
                    &xref.target_name,
                    options.strict_spans,
                    &mut warnings,
                )?;
                if span != binding {
                    document.occurrence(
                        span,
                        &symbol,
                        SymbolRole::ReadAccess as i32,
                        SyntaxKind::IdentifierLocal,
                        None,
                        None,
                    )?;
                }
            }
        }
    }
    let mut unscoped_types = 0;
    let mut local_occurrence_types: BTreeMap<(String, String), LocalTypesBySpan> = BTreeMap::new();
    for location in &facts.var_locations {
        known_file(&facts, location.file)?;
        let Some(path) = file_documents.get(&location.file) else {
            continue;
        };
        let document = documents
            .get_mut(path)
            .context("missing typed variable document")?;
        let variable = &location.var_.key;
        let span = narrow_var_span(
            &document.source,
            location.span,
            &variable.name,
            options.strict_spans,
            &mut warnings,
        )?;
        let symbol = document
            .occurrences
            .iter()
            .find(|((start, length, symbol), _)| {
                *start == span.start && *length == span.length && symbol.starts_with("local ")
            })
            .map(|((_, _, symbol), _)| symbol.clone());
        if let Some(symbol) = symbol {
            if let Some(type_text) = variable
                .type_text
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                local_occurrence_types
                    .entry((path.clone(), symbol))
                    .or_default()
                    .entry((span.start, span.length))
                    .or_default()
                    .insert(type_text.into());
            }
        } else {
            unscoped_types += 1;
        }
    }
    for ((path, symbol), by_span) in local_occurrence_types {
        let document = documents
            .get_mut(&path)
            .context("missing typed variable document")?;
        let binding = local_bindings.get(&(path, symbol.clone())).copied();
        let primary_types: BTreeSet<String> = binding
            .and_then(|b| by_span.get(&(b.start, b.length)))
            .cloned()
            .unwrap_or_else(|| by_span.values().flatten().cloned().collect());
        let primary_text = primary_types.into_iter().collect::<Vec<_>>().join("\n");
        if !primary_text.is_empty() {
            let local = document
                .locals
                .get_mut(&symbol)
                .context("missing local metadata")?;
            local.signature_documentation = Some(Signature {
                language: "Erlang".into(),
                text: primary_text.clone(),
                ..Default::default()
            })
            .into();
        }
        for ((start, length), types) in by_span {
            let text = types.into_iter().collect::<Vec<_>>().join("\n");
            if !text.is_empty() && text != primary_text {
                if let Some(occurrence) =
                    document
                        .occurrences
                        .get_mut(&(start, length, symbol.clone()))
                {
                    occurrence
                        .override_documentation
                        .push(format!("```erlang\n{text}\n```"));
                }
            }
        }
    }
    if unscoped_types > 0 {
        warnings.push(format!(
            "{unscoped_types} variable type annotations lacked resolved scope facts and were omitted"
        ));
    }
    for location in &facts.macro_usages {
        known_file(&facts, location.file)?;
        let Some(path) = file_documents.get(&location.file) else {
            continue;
        };
        let usage = &location.usage.key;
        let declaration = Declaration::Macro(Key {
            key: Named {
                name: usage.name.clone(),
                module: usage.module.clone(),
                app: usage.app.clone(),
                arity: usage.arity,
            },
        });
        let symbol = remember(&mut pool, &symbols, &declaration)?;
        referenced.insert(symbol.clone());
        let document = documents.get_mut(path).context("missing macro document")?;
        if let Some(span) = narrow_span(
            &document.source,
            location.span,
            &declaration,
            false,
            options.strict_spans,
            &mut warnings,
        )? {
            document.occurrence(
                span,
                &symbol,
                0,
                SyntaxKind::IdentifierMacro,
                usage.expansion.clone(),
                None,
            )?;
        }
    }
    for (symbol, texts) in signatures {
        pool.get_mut(&symbol)
            .context("signature has no declaration")?
            .signature_documentation = Some(Signature {
            language: "Erlang".into(),
            text: texts.into_iter().collect::<Vec<_>>().join("\n\n"),
            ..Default::default()
        })
        .into();
    }
    for information in pool.values_mut() {
        normalize_information(information);
    }
    let defined: BTreeSet<_> = documents
        .values()
        .flat_map(|document| document.defined.iter().cloned())
        .collect();
    let external_symbols = referenced
        .difference(&defined)
        .map(|symbol| pool.get(symbol).cloned().context("missing external symbol"))
        .collect::<Result<_>>()?;
    let documents = documents
        .into_values()
        .map(|mut document| -> Result<_> {
            let mut symbols = document
                .defined
                .iter()
                .map(|symbol| pool.get(symbol).cloned().context("missing defined symbol"))
                .collect::<Result<Vec<_>>>()?;
            for local in document.locals.values_mut() {
                normalize_information(local);
            }
            symbols.extend(document.locals.into_values());
            symbols.sort_by(|left, right| left.symbol.cmp(&right.symbol));
            let occurrences = document
                .occurrences
                .into_values()
                .map(|mut occurrence| {
                    occurrence.override_documentation.sort();
                    occurrence.override_documentation.dedup();
                    occurrence
                })
                .collect();
            Ok(Document {
                language: "Erlang".into(),
                relative_path: document.source.relative_path,
                position_encoding: PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into(),
                symbols,
                occurrences,
                ..Default::default()
            })
        })
        .collect::<Result<_>>()?;
    warnings.sort();
    warnings.dedup();
    Ok(IndexOutput {
        index: Index {
            metadata: Some(Metadata {
                project_root: url::Url::from_directory_path(&root)
                    .map_err(|()| anyhow::anyhow!("cannot form project root URI"))?
                    .into(),
                text_document_encoding: TextEncoding::UTF8.into(),
                tool_info: Some(ToolInfo {
                    name: "scip-erlang".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    ..Default::default()
                })
                .into(),
                ..Default::default()
            })
            .into(),
            documents,
            external_symbols,
            ..Default::default()
        },
        warnings,
    })
}

fn normalize_information(information: &mut SymbolInformation) {
    information.documentation.sort();
    information.documentation.dedup();
    information
        .relationships
        .sort_by(|left, right| left.symbol.cmp(&right.symbol));
    information
        .relationships
        .dedup_by(|left, right| left == right);
}

pub fn write_atomic(index: &Index, output: &Path, root: &Path) -> Result<()> {
    use protobuf::Message;

    let root = root.canonicalize().context("cannot resolve project root")?;
    let parent = match output.parent() {
        Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
        Some(parent) => parent,
        None => anyhow::bail!("output path has no parent directory"),
    };
    let parent = parent
        .canonicalize()
        .context("output directory does not exist")?;
    let filename = output.file_name().context("output path has no filename")?;
    let destination = parent.join(filename);
    ensure!(
        !destination.is_dir(),
        "output path is a directory: {}",
        destination.display()
    );
    let resolved = if destination.exists() {
        destination
            .canonicalize()
            .context("cannot resolve output path")?
    } else {
        destination.clone()
    };
    ensure!(
        !index
            .documents
            .iter()
            .any(|document| root.join(&document.relative_path) == resolved),
        "refusing to overwrite an indexed source file"
    );
    let mut temporary =
        tempfile::NamedTempFile::new_in(&parent).context("cannot create temporary output")?;
    index
        .write_to_writer(temporary.as_file_mut())
        .context("cannot encode SCIP protobuf")?;
    temporary
        .as_file()
        .sync_all()
        .context("cannot flush SCIP output")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // NamedTempFile defaults to 0600; make the persisted index world-readable (0644)
        // so artifacts produced inside containers or CI runners are readable by downstream steps.
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))
            .context("cannot set SCIP output permissions")?;
    }
    temporary.persist(&destination).with_context(|| {
        format!(
            "cannot atomically replace SCIP index {}",
            destination.display()
        )
    })?;
    Ok(())
}

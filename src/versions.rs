use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;

/// Automatically discovered Erlang/OTP application versions from workspace files.
#[derive(Debug, Default)]
pub struct DiscoveredVersions {
    /// Application name -> version string (from `.app.src`, `.app`, and `rebar.lock`).
    pub applications: BTreeMap<String, String>,
}

/// Walk `root` deterministically to discover literal versions from `.app.src`,
/// `.app`, and `rebar.lock` files.
///
/// Precedence (lowest to highest):
/// 1. `rebar.lock` Hex package versions (and git tags/refs)
/// 2. Dependency `.app` / `.app.src` files (under `deps/` or `_build/`)
/// 3. First-party `.app.src` / `.app` files
pub fn discover(root: &Path) -> Result<DiscoveredVersions> {
    let root = root.canonicalize()?;
    let mut lock_versions = BTreeMap::new();
    let mut dep_versions = BTreeMap::new();
    let mut app_versions = BTreeMap::new();

    let lock_path = root.join("rebar.lock");
    if lock_path.is_file() {
        if let Ok(text) = std::fs::read_to_string(&lock_path) {
            for (name, version) in parse_rebar_lock(&text) {
                lock_versions.insert(name, version);
            }
        }
    }

    let mut files = Vec::new();
    collect_app_files(&root, &root, &mut files);
    files.sort();

    for path in files {
        let Ok(raw) = std::fs::read(&path) else {
            continue;
        };
        let text = match String::from_utf8(raw) {
            Ok(utf8) => utf8,
            Err(err) => err.into_bytes().into_iter().map(char::from).collect(),
        };
        let Some((name, version)) = parse_app_file(&text) else {
            continue;
        };
        let Ok(rel) = path.strip_prefix(&root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let is_dep = rel_str.starts_with("deps/")
            || rel_str.starts_with("_build/")
            || rel_str.contains("/deps/");
        let is_app_src = rel_str.ends_with(".app.src");
        let target = if is_dep {
            &mut dep_versions
        } else {
            &mut app_versions
        };
        if is_app_src || !target.contains_key(&name) {
            target.insert(name, version);
        }
    }

    let mut applications = lock_versions;
    applications.extend(dep_versions);
    applications.extend(app_versions);
    Ok(DiscoveredVersions { applications })
}

fn collect_app_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if path.is_dir() {
            if matches!(name, ".git" | "target" | "node_modules" | ".rebar3" | "rel") {
                continue;
            }
            // Avoid recursing through symlinks that could loop or escape the project.
            if path
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                continue;
            }
            collect_app_files(root, &path, out);
        } else if name.ends_with(".app.src") || name.ends_with(".app") {
            if let Ok(canonical) = path.canonicalize() {
                if canonical.starts_with(root) {
                    out.push(canonical);
                }
            }
        }
    }
}

fn is_valid_version(version: &str) -> bool {
    !version.trim().is_empty()
        && version == version.trim()
        && version != "."
        && !version.chars().any(char::is_control)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TermToken {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Atom(String),
    Str(String),
    BinStr(String),
    Other,
}

fn lex_term(text: &str) -> Vec<TermToken> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_whitespace() {
            continue;
        }
        if ch == '%' {
            while chars.peek().is_some_and(|&(_, c)| c != '\n') {
                chars.next();
            }
            continue;
        }
        match ch {
            '{' => out.push(TermToken::LBrace),
            '}' => out.push(TermToken::RBrace),
            '[' => out.push(TermToken::LBracket),
            ']' => out.push(TermToken::RBracket),
            ',' => out.push(TermToken::Comma),
            '"' => {
                if let Some(s) = consume_quoted(&mut chars, '"') {
                    out.push(TermToken::Str(s));
                }
            }
            '\'' => {
                if let Some(s) = consume_quoted(&mut chars, '\'') {
                    out.push(TermToken::Atom(s));
                }
            }
            '<' if chars.peek().is_some_and(|&(_, c)| c == '<') => {
                chars.next();
                while chars.peek().is_some_and(|&(_, c)| c.is_whitespace()) {
                    chars.next();
                }
                if chars.peek().is_some_and(|&(_, c)| c == '"') {
                    chars.next();
                    if let Some(s) = consume_quoted(&mut chars, '"') {
                        while chars.peek().is_some_and(|&(_, c)| c.is_whitespace()) {
                            chars.next();
                        }
                        if chars.next().is_some_and(|(_, c)| c == '>')
                            && chars.next().is_some_and(|(_, c)| c == '>')
                        {
                            out.push(TermToken::BinStr(s));
                            continue;
                        }
                    }
                }
                out.push(TermToken::Other);
            }
            c if c.is_ascii_lowercase() => {
                let mut end = start + c.len_utf8();
                while let Some(&(idx, next)) = chars.peek() {
                    if next.is_ascii_alphanumeric() || next == '_' || next == '@' {
                        chars.next();
                        end = idx + next.len_utf8();
                    } else {
                        break;
                    }
                }
                out.push(TermToken::Atom(text[start..end].to_string()));
            }
            _ => out.push(TermToken::Other),
        }
    }
    out
}

fn consume_quoted(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    quote: char,
) -> Option<String> {
    let mut s = String::new();
    while let Some((_, ch)) = chars.next() {
        if ch == '\\' {
            if let Some((_, esc)) = chars.next() {
                match esc {
                    'n' => s.push('\n'),
                    'r' => s.push('\r'),
                    't' => s.push('\t'),
                    other => s.push(other),
                }
            }
        } else if ch == quote {
            return Some(s);
        } else {
            s.push(ch);
        }
    }
    None
}

/// Extract `(app_name, version)` from an Erlang `.app.src` or `.app` term when `vsn` is a literal string.
pub fn parse_app_file(text: &str) -> Option<(String, String)> {
    let tokens = lex_term(text);
    // Find `{application, <Atom>, [ ... ]}`
    let mut i = 0;
    while i + 5 < tokens.len() {
        if tokens[i] == TermToken::LBrace
            && matches!(&tokens[i + 1], TermToken::Atom(a) if a == "application")
            && tokens[i + 2] == TermToken::Comma
        {
            if let TermToken::Atom(app_name) = &tokens[i + 3] {
                if tokens[i + 4] == TermToken::Comma && tokens[i + 5] == TermToken::LBracket {
                    if let Some(vsn) = find_vsn_in_props(&tokens[i + 6..]) {
                        if is_valid_version(app_name) && is_valid_version(&vsn) {
                            return Some((app_name.clone(), vsn));
                        }
                    }
                    return None;
                }
            }
        }
        i += 1;
    }
    None
}

fn find_vsn_in_props(tokens: &[TermToken]) -> Option<String> {
    let mut depth = 1usize; // inside top-level `[`
    let mut i = 0;
    while i < tokens.len() && depth > 0 {
        match &tokens[i] {
            TermToken::LBracket | TermToken::LBrace => {
                // Top-level property tuple `{vsn, "..."}` starts at depth 1.
                if depth == 1
                    && tokens[i] == TermToken::LBrace
                    && i + 4 < tokens.len()
                    && matches!(&tokens[i + 1], TermToken::Atom(a) if a == "vsn")
                    && tokens[i + 2] == TermToken::Comma
                    && tokens[i + 4] == TermToken::RBrace
                {
                    if let TermToken::Str(vsn) = &tokens[i + 3] {
                        return Some(vsn.clone());
                    }
                }
                depth += 1;
            }
            TermToken::RBracket | TermToken::RBrace => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Extract `(dep_name, version)` entries from a Rebar3 `rebar.lock` file.
///
/// Supports both Hex package locks `{<<"dep">>, {pkg, <<"pkg">>, <<"1.2.3">>}, Level}`
/// and Git ref/tag locks `{<<"dep">>, {git, "...", {tag|ref, "..."}}, Level}`.
pub fn parse_rebar_lock(text: &str) -> BTreeMap<String, String> {
    let tokens = lex_term(text);
    let mut versions = BTreeMap::new();
    let mut i = 0;
    while i + 8 < tokens.len() {
        // Match `{ <<"dep">>, { pkg, <<"pkg">>, <<"1.2.3">> } ...`
        if tokens[i] == TermToken::LBrace {
            if let TermToken::BinStr(dep) = &tokens[i + 1] {
                if tokens[i + 2] == TermToken::Comma && tokens[i + 3] == TermToken::LBrace {
                    match &tokens[i + 4] {
                        TermToken::Atom(kind) if kind == "pkg" => {
                            if i + 8 < tokens.len()
                                && tokens[i + 5] == TermToken::Comma
                                && matches!(tokens[i + 6], TermToken::BinStr(_))
                                && tokens[i + 7] == TermToken::Comma
                            {
                                if let TermToken::BinStr(vsn) = &tokens[i + 8] {
                                    if is_valid_version(dep) && is_valid_version(vsn) {
                                        versions.insert(dep.clone(), vsn.clone());
                                    }
                                }
                            }
                        }
                        TermToken::Atom(kind) if kind == "git" || kind == "git_subdir" => {
                            // Scan within the inner brace for `{tag, "..."}` or `{ref, "..."}`.
                            let mut j = i + 5;
                            let mut inner_depth = 1usize;
                            while j < tokens.len() && inner_depth > 0 {
                                match &tokens[j] {
                                    TermToken::LBrace => {
                                        if j + 4 < tokens.len()
                                            && matches!(&tokens[j + 1], TermToken::Atom(k) if k == "tag" || k == "ref")
                                            && tokens[j + 2] == TermToken::Comma
                                            && tokens[j + 4] == TermToken::RBrace
                                        {
                                            if let TermToken::Str(vsn) = &tokens[j + 3] {
                                                if is_valid_version(dep) && is_valid_version(vsn) {
                                                    versions.insert(dep.clone(), vsn.clone());
                                                }
                                                break;
                                            }
                                        }
                                        inner_depth += 1;
                                    }
                                    TermToken::RBrace => {
                                        inner_depth = inner_depth.saturating_sub(1);
                                    }
                                    _ => {}
                                }
                                j += 1;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        i += 1;
    }
    versions
}

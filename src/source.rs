use std::path::{Component, Path};

use anyhow::{Context, Result, bail, ensure};

use crate::glean::{Declaration, FileLines, Span};

#[derive(Debug)]
pub struct Source {
    pub relative_path: String,
    pub text: String,
    line_starts: Vec<usize>,
}

impl Source {
    pub fn load(root: &Path, path: &str, expected: &FileLines) -> Result<Option<Self>> {
        let path = Path::new(path);
        ensure!(
            !path
                .components()
                .any(|part| matches!(part, Component::ParentDir)),
            "ELP source path contains a parent-directory traversal: {}",
            path.display()
        );
        let path = if path.is_absolute() {
            match path.canonicalize() {
                Ok(canonical) if canonical.starts_with(root) => canonical,
                Ok(_) => return Ok(None),
                Err(_) if !path.starts_with(root) => return Ok(None),
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("cannot resolve indexed source {}", path.display())
                    });
                }
            }
        } else {
            let joined = root.join(path);
            joined
                .canonicalize()
                .with_context(|| format!("cannot resolve indexed source {}", joined.display()))?
        };
        let Ok(relative) = path.strip_prefix(root) else {
            return Ok(None);
        };
        let relative_path = relative
            .to_str()
            .context("SCIP document paths must be valid UTF-8")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let raw_bytes = std::fs::read(&path)
            .with_context(|| format!("cannot read source {}", path.display()))?;
        let text = match String::from_utf8(raw_bytes) {
            Ok(utf8) => utf8,
            // Match ELP's ISO-8859-1 fallback so Latin-1 Erlang files retain exact byte offsets.
            Err(err) => err.into_bytes().into_iter().map(char::from).collect(),
        };
        let source = Self::new(relative_path, text)?;
        let mut lengths: Vec<u32> = source
            .text
            .split_inclusive('\n')
            .map(|line| u32::try_from(line.len()).context("source line exceeds 4 GiB"))
            .collect::<Result<_>>()?;
        if source.text.is_empty() {
            lengths.push(0);
        }
        ensure!(
            lengths == expected.lengths && source.text.ends_with('\n') == expected.ends_in_newline,
            "ELP line metadata does not match {}; regenerate facts against unchanged sources",
            source.relative_path
        );
        Ok(Some(source))
    }

    pub fn new(relative_path: String, text: String) -> Result<Self> {
        ensure!(
            text.len() <= i32::MAX as usize,
            "source exceeds SCIP's supported offset range: {relative_path}"
        );
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(index, _)| index + 1));
        Ok(Self {
            relative_path,
            text,
            line_starts,
        })
    }

    pub fn slice(&self, span: Span) -> Result<&str> {
        self.text
            .get(span.start as usize..span.end()? as usize)
            .with_context(|| {
                format!(
                    "invalid UTF-8 byte span {}+{} in {}; facts may be stale",
                    span.start, span.length, self.relative_path
                )
            })
    }

    pub fn range(&self, span: Span) -> Result<Vec<i32>> {
        self.slice(span)?;
        let (start_line, start_column) = self.position(span.start as usize);
        let (end_line, end_column) = self.position(span.end()? as usize);
        Ok(if start_line == end_line {
            vec![start_line, start_column, end_column]
        } else {
            vec![start_line, start_column, end_line, end_column]
        })
    }

    fn position(&self, byte: usize) -> (i32, i32) {
        let line = self.line_starts.partition_point(|start| *start <= byte) - 1;
        (line as i32, (byte - self.line_starts[line]) as i32)
    }

    pub fn identifier_span(
        &self,
        span: Span,
        declaration: &Declaration,
        definition: bool,
    ) -> Result<Option<Span>> {
        if matches!(declaration, Declaration::Header(_)) {
            if !definition {
                let text = self.slice(span)?;
                if let Some((start, len)) = first_string_literal(text) {
                    return Ok(Some(Span {
                        start: span.start + start as u32,
                        length: len as u32,
                    }));
                }
                return Ok(Some(span));
            }
            return Ok(self.text.chars().next().map(|ch| Span {
                start: 0,
                length: ch.len_utf8() as u32,
            }));
        }
        self.named_span(span, declaration.name(), Some(declaration), definition)
            .map(Some)
    }

    pub fn variable_span(&self, span: Span, name: &str) -> Result<Span> {
        self.named_span(span, name, None, false)
    }

    fn named_span(
        &self,
        span: Span,
        name: &str,
        declaration: Option<&Declaration>,
        definition: bool,
    ) -> Result<Span> {
        let text = self.slice(span)?;
        let tokens = tokens(text)?;
        let attribute = definition
            && !matches!(
                declaration,
                None | Some(Declaration::Function(_) | Declaration::RecordField(_))
            )
            && tokens.first().is_some_and(|x| x.raw == "-");
        let skip = if attribute
            && matches!(
                declaration,
                Some(Declaration::Type(_) | Declaration::Callback(_))
            ) {
            2
        } else if attribute {
            tokens
                .iter()
                .position(|token| token.raw == "(")
                .map_or(0, |index| index + 1)
        } else {
            0
        };
        let candidates: Vec<_> = tokens
            .iter()
            .enumerate()
            .skip(skip)
            .filter(|(_, token)| token.name.as_deref() == Some(name) || token.raw == name)
            .collect();
        let found = candidates.iter().copied().find(|(index, _)| {
            let prev = index.checked_sub(1).map(|i| tokens[i].raw);
            let next = tokens.get(index + 1).map(|token| token.raw);
            match declaration {
                Some(
                    Declaration::Function(_) | Declaration::Type(_) | Declaration::Callback(_),
                ) => {
                    matches!(next, Some("(" | "/") | None)
                }
                Some(Declaration::Record(_)) if !definition => prev == Some("#"),
                Some(Declaration::Macro(_)) if !definition => prev == Some("?"),
                Some(Declaration::RecordField(_)) if candidates.len() > 1 => {
                    if prev == Some(".") {
                        !matches!(next, Some("("))
                    } else {
                        (*index == 0 || matches!(prev, Some("{" | ",")))
                            && !matches!(next, Some("(" | ":"))
                    }
                }
                _ => true,
            }
        });
        let found = found.or_else(|| {
            matches!(
                declaration,
                Some(Declaration::Record(_) | Declaration::Macro(_))
            )
            .then(|| candidates.first().copied())
            .flatten()
        });
        let (_, token) = found.with_context(|| {
            format!(
                "cannot locate identifier {name:?} in ELP span {}+{} of {}; \
                 facts may be stale or the ELP schema incompatible",
                span.start, span.length, self.relative_path
            )
        })?;
        Ok(Span {
            start: span.start + token.start as u32,
            length: token.raw.len() as u32,
        })
    }
}

fn first_string_literal(text: &str) -> Option<(usize, usize)> {
    let mut chars = text.char_indices();
    while let Some((start, ch)) = chars.next() {
        if ch == '%' {
            for (_, next) in chars.by_ref() {
                if next == '\n' {
                    break;
                }
            }
            continue;
        }
        if ch == '"' {
            while let Some((index, next)) = chars.next() {
                if next == '\\' {
                    chars.next();
                } else if next == '"' {
                    return Some((start, index + 1 - start));
                }
            }
            return None;
        }
    }
    None
}

struct Token<'a> {
    start: usize,
    raw: &'a str,
    name: Option<String>,
}

fn consume_triple_quoted_string(
    text: &str,
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    open_quotes: usize,
) -> Result<()> {
    // EEP-64 (OTP 27): triple-quoted strings end on a line containing only
    // horizontal whitespace followed by the exact opening quote count.
    let mut at_line_indent = false;
    while let Some((index, ch)) = chars.next() {
        if ch == '\n' {
            at_line_indent = true;
            continue;
        }
        if at_line_indent {
            if ch == ' ' || ch == '\t' || ch == '\r' {
                continue;
            }
            if ch == '"' {
                let mut count = 1;
                while chars.peek().is_some_and(|&(_, next)| next == '"') {
                    chars.next();
                    count += 1;
                }
                if count == open_quotes {
                    return Ok(());
                }
            }
            at_line_indent = false;
        } else if ch == '"' && !text[index..].contains('\n') {
            let mut count = 1;
            while chars.peek().is_some_and(|&(_, next)| next == '"') {
                chars.next();
                count += 1;
            }
            if count == open_quotes {
                return Ok(());
            }
        }
    }
    bail!("unterminated triple-quoted Erlang string")
}

fn consume_char_literal(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>) {
    if let Some((_, '\\')) = chars.next() {
        match chars.next().map(|(_, c)| c) {
            Some('^') => {
                chars.next();
            }
            Some('x') => {
                if chars.peek().is_some_and(|&(_, c)| c == '{') {
                    chars.next();
                    for (_, c) in chars.by_ref() {
                        if c == '}' {
                            break;
                        }
                    }
                } else {
                    for _ in 0..2 {
                        if chars.peek().is_some_and(|&(_, c)| c.is_ascii_hexdigit()) {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
            }
            Some('0'..='7') => {
                for _ in 0..2 {
                    if chars.peek().is_some_and(|&(_, c)| matches!(c, '0'..='7')) {
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

fn consume_sigil(
    text: &str,
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
) -> Result<bool> {
    // EEP-66 (OTP 27): ~[bBsS] followed by """...""" or a single paired/symmetric delimiter.
    let mut lookahead = chars.clone();
    let verbatim = match lookahead.peek().copied() {
        Some((_, 'B' | 'S')) => {
            lookahead.next();
            true
        }
        Some((_, 'b' | 's')) => {
            lookahead.next();
            false
        }
        _ => false,
    };
    let Some((_, open)) = lookahead.next() else {
        return Ok(false);
    };
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        '/' | '|' | '\'' | '"' | '`' | '#' => open,
        _ => return Ok(false),
    };
    *chars = lookahead;
    if open == '"' {
        let mut quote_run = 1;
        while chars.peek().is_some_and(|&(_, next)| next == '"') {
            chars.next();
            quote_run += 1;
        }
        if quote_run >= 3 {
            consume_triple_quoted_string(text, chars, quote_run)?;
            return Ok(true);
        }
        if quote_run == 2 {
            return Ok(true);
        }
    }
    let mut closed = false;
    while let Some((_, next)) = chars.next() {
        if !verbatim && next == '\\' {
            chars.next();
        } else if next == close {
            closed = true;
            break;
        }
    }
    ensure!(closed, "unterminated Erlang sigil literal");
    Ok(true)
}

fn tokens(text: &str) -> Result<Vec<Token<'_>>> {
    let mut result = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_whitespace() {
            continue;
        }
        if ch == '%' {
            while chars.peek().is_some_and(|(_, next)| *next != '\n') {
                chars.next();
            }
            continue;
        }
        if ch == '~' && consume_sigil(text, &mut chars)? {
            continue;
        }
        if ch == '"' {
            let mut quote_run = 1;
            while chars.peek().is_some_and(|&(_, next)| next == '"') {
                chars.next();
                quote_run += 1;
            }
            if quote_run >= 3 {
                consume_triple_quoted_string(text, &mut chars, quote_run)?;
                continue;
            }
            if quote_run == 2 {
                // Empty string literal "".
                continue;
            }
            let mut closed = false;
            while let Some((_, next)) = chars.next() {
                if next == '\\' {
                    chars.next();
                } else if next == '"' {
                    closed = true;
                    break;
                }
            }
            ensure!(closed, "unterminated quoted Erlang token");
            continue;
        }
        if ch == '\'' {
            let mut closed = false;
            let mut end = start + 1;
            while let Some((index, next)) = chars.next() {
                end = index + next.len_utf8();
                if next == '\\' {
                    if let Some((index, escaped)) = chars.next() {
                        end = index + escaped.len_utf8();
                    }
                } else if next == '\'' {
                    closed = true;
                    break;
                }
            }
            ensure!(closed, "unterminated quoted Erlang token");
            let raw = &text[start..end];
            result.push(Token {
                start,
                raw,
                name: Some(unquote_atom(raw)?),
            });
            continue;
        }
        if ch == '$' {
            consume_char_literal(&mut chars);
            continue;
        }
        if ch.is_ascii_digit() {
            let mut end = start + 1;
            while let Some(&(index, next)) = chars.peek() {
                if next.is_ascii_digit() || next == '_' {
                    chars.next();
                    end = index + 1;
                } else {
                    break;
                }
            }
            if chars.peek().is_some_and(|&(_, next)| next == '#') {
                if let Some((index, _)) = chars.next() {
                    end = index + 1;
                }
                while let Some(&(index, next)) = chars.peek() {
                    if next.is_ascii_alphanumeric() || next == '_' {
                        chars.next();
                        end = index + 1;
                    } else {
                        break;
                    }
                }
            } else if chars.peek().is_some_and(|&(_, next)| next == '.')
                && text[end + 1..]
                    .chars()
                    .next()
                    .is_some_and(|after| after.is_ascii_digit())
            {
                if let Some((index, _)) = chars.next() {
                    end = index + 1;
                }
                while let Some(&(index, next)) = chars.peek() {
                    if next.is_ascii_digit() || next == '_' {
                        chars.next();
                        end = index + 1;
                    } else {
                        break;
                    }
                }
                if chars
                    .peek()
                    .is_some_and(|&(_, next)| matches!(next, 'e' | 'E'))
                {
                    if let Some((index, _)) = chars.next() {
                        end = index + 1;
                    }
                    if chars
                        .peek()
                        .is_some_and(|&(_, next)| matches!(next, '+' | '-'))
                    {
                        if let Some((index, _)) = chars.next() {
                            end = index + 1;
                        }
                    }
                    while let Some(&(index, next)) = chars.peek() {
                        if next.is_ascii_digit() || next == '_' {
                            chars.next();
                            end = index + 1;
                        } else {
                            break;
                        }
                    }
                }
            }
            result.push(Token {
                start,
                raw: &text[start..end],
                name: None,
            });
            continue;
        }
        if ch == ':' && chars.peek().is_some_and(|&(_, next)| next == ':') {
            let (index, _) = chars.next().unwrap();
            result.push(Token {
                start,
                raw: &text[start..index + 1],
                name: None,
            });
            continue;
        }
        let identifier = ch.is_alphabetic() || ch == '_';
        let mut end = start + ch.len_utf8();
        if identifier {
            while let Some(&(index, next)) = chars.peek() {
                if !(next.is_alphanumeric() || next == '_' || next == '@') {
                    break;
                }
                chars.next();
                end = index + next.len_utf8();
            }
        }
        let raw = &text[start..end];
        result.push(Token {
            start,
            raw,
            name: identifier.then(|| raw.into()),
        });
    }
    Ok(result)
}

fn unquote_atom(raw: &str) -> Result<String> {
    let mut result = String::new();
    let mut chars = raw[1..raw.len() - 1].chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            result.push(ch);
            continue;
        }
        let escaped = chars.next().context("incomplete quoted-atom escape")?;
        let decoded = match escaped {
            'b' => '\u{8}',
            'd' => '\u{7f}',
            'e' => '\u{1b}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            's' => ' ',
            't' => '\t',
            'v' => '\u{b}',
            '^' => {
                let value = chars.next().context("incomplete control escape")?;
                char::from_u32(u32::from(value) & 31).context("invalid control escape")?
            }
            'x' => {
                let mut digits = String::new();
                if chars.peek() == Some(&'{') {
                    chars.next();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(digit) => digits.push(digit),
                            None => bail!("unterminated hexadecimal atom escape"),
                        }
                    }
                } else {
                    digits.push(chars.next().context("incomplete hexadecimal atom escape")?);
                    digits.push(chars.next().context("incomplete hexadecimal atom escape")?);
                }
                char::from_u32(u32::from_str_radix(&digits, 16)?)
                    .context("invalid Unicode scalar in atom escape")?
            }
            '0'..='7' => {
                let mut digits = escaped.to_string();
                for _ in 0..2 {
                    if let Some(next @ '0'..='7') = chars.peek().copied() {
                        digits.push(next);
                        chars.next();
                    } else {
                        break;
                    }
                }
                char::from_u32(u32::from_str_radix(&digits, 8)?)
                    .context("invalid Unicode scalar in octal atom escape")?
            }
            other => other,
        };
        result.push(decoded);
    }
    Ok(result)
}

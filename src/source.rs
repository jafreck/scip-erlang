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
            if !path.starts_with(root) {
                return Ok(None);
            }
            path.to_owned()
        } else {
            root.join(path)
        };
        let path = path
            .canonicalize()
            .with_context(|| format!("cannot resolve indexed source {}", path.display()))?;
        let Ok(relative) = path.strip_prefix(root) else {
            return Ok(None);
        };
        let relative_path = relative
            .to_str()
            .context("SCIP document paths must be valid UTF-8")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read UTF-8 source {}", path.display()))?;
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
                self.slice(span)?;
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
            let next = tokens.get(index + 1).map(|token| token.raw);
            match declaration {
                Some(
                    Declaration::Function(_) | Declaration::Type(_) | Declaration::Callback(_),
                ) => {
                    matches!(next, Some("(" | "/") | None)
                }
                Some(Declaration::RecordField(_)) if candidates.len() > 1 => {
                    *index == 0 || matches!(tokens[index - 1].raw, "." | "{" | ",")
                }
                _ => true,
            }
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

struct Token<'a> {
    start: usize,
    raw: &'a str,
    name: Option<String>,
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
        if ch == '"' || ch == '\'' {
            let mut closed = false;
            let mut end = start + 1;
            while let Some((index, next)) = chars.next() {
                end = index + next.len_utf8();
                if next == '\\' {
                    if let Some((index, escaped)) = chars.next() {
                        end = index + escaped.len_utf8();
                    }
                } else if next == ch {
                    closed = true;
                    break;
                }
            }
            ensure!(closed, "unterminated quoted Erlang token");
            let raw = &text[start..end];
            if ch == '\'' {
                result.push(Token {
                    start,
                    raw,
                    name: Some(unquote_atom(raw)?),
                });
            }
            continue;
        }
        if ch == '$' {
            if chars.next().is_some_and(|(_, next)| next == '\\') {
                chars.next();
            }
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

//! Conservative whole-file formatter for HOI4 script (`.txt`).
//!
//! Opt-in (`hoi4.formatting.script.enabled`, default off). The formatter is a
//! pure layout pass: it never reorders, reflows or rewrites a token, never
//! moves a comment, and never joins lines the author split. It refuses the
//! whole file (`None`) when the script does not parse cleanly, when a string
//! literal is unterminated, or when the re-lexed result disagrees with the
//! input token stream.
//!
//! Rules (matching the modding ecosystem's dominant vanilla style):
//!
//! 1. strip trailing whitespace on every line (comments lose trailing blanks)
//! 2. line endings follow the file: CRLF files keep CRLF, LF files keep LF,
//!    mixed files take the majority (tie -> LF)
//! 3. exactly one trailing newline at EOF (an empty file stays empty)
//! 4. runs of 2+ blank lines collapse to one; leading blank lines are dropped;
//!    a single interior blank line is preserved
//! 5. one tab per block depth; a `}` line sits at the parent depth
//! 6. one space around operators (`key = value`, `key ?= value`) and between
//!    tokens on a line; inline blocks render `{ ... }`
//! 7. comments are preserved verbatim (including `#[...]` pragma text)
//! 8. a leading UTF-8 BOM is stripped before lexing and never emitted
//!    (the editor restores the file encoding on save, like the loc formatter)

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Open,
    Close,
    Op,
    Word,
    Str,
    Comment,
}

struct Token<'a> {
    kind: Kind,
    text: &'a str,
    /// Newlines between the previous token and this one (0 = same line).
    newlines_before: usize,
}

/// Format `input` as HOI4 script. `None` means "leave the document alone".
pub(crate) fn format_script(input: &str) -> Option<String> {
    let body = input.strip_prefix('\u{feff}').unwrap_or(input);
    if body.trim().is_empty() && body.is_empty() {
        return Some(String::new());
    }

    // Refuse anything the parser does not accept cleanly.
    let (_, errors) = crate::parser::parser::parse_script(body);
    if !errors.is_empty() {
        return None;
    }

    let eol = detect_eol(body);
    let tokens = tokenize(body)?;
    if tokens.is_empty() {
        return Some(String::new());
    }

    let mut out = String::with_capacity(body.len() + 16);
    let mut depth: usize = 0;

    for (i, tok) in tokens.iter().enumerate() {
        let first = i == 0;
        let starts_line = first || tok.newlines_before > 0;

        if !first {
            if starts_line {
                out.push_str(eol);
                if tok.newlines_before >= 2 {
                    out.push_str(eol);
                }
            } else if needs_space(&tokens[i - 1], tok) {
                out.push(' ');
            }
        }

        if starts_line {
            let indent = if tok.kind == Kind::Close {
                depth.saturating_sub(1)
            } else {
                depth
            };
            for _ in 0..indent {
                out.push('\t');
            }
        }

        out.push_str(tok.text);

        match tok.kind {
            Kind::Open => depth += 1,
            Kind::Close => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    out.push_str(eol);

    // Round-trip guard: the token stream (kinds + exact text, comments
    // included) and the parse diagnostics must both be unchanged. Any
    // divergence means the printer touched content rather than layout.
    let after = tokenize(&out)?;
    if after.len() != tokens.len()
        || after
            .iter()
            .zip(tokens.iter())
            .any(|(a, b)| a.kind != b.kind || a.text != b.text)
    {
        return None;
    }
    let (_, errors_after) = crate::parser::parser::parse_script(&out);
    if !errors_after.is_empty() {
        return None;
    }

    Some(out)
}

/// Majority line ending of the file; tie resolves to LF.
fn detect_eol(src: &str) -> &'static str {
    let bytes = src.as_bytes();
    let mut crlf = 0usize;
    let mut lf = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            crlf += 1;
            i += 2;
        } else {
            if bytes[i] == b'\n' {
                lf += 1;
            }
            i += 1;
        }
    }
    if crlf > lf { "\r\n" } else { "\n" }
}

/// True when two tokens sharing a line need a separating space.
///
/// A word that begins with a comma is a list separator: the parser accepts
/// `a, b` but NOT `a , b` (the comma must follow the entry directly), so it
/// glues to the previous token.
fn needs_space(prev: &Token<'_>, cur: &Token<'_>) -> bool {
    if cur.kind == Kind::Word && cur.text.starts_with(',') {
        return false;
    }
    match (prev.kind, cur.kind) {
        (Kind::Open, _) => true,
        (_, Kind::Close) => true,
        (Kind::Op, _) | (_, Kind::Op) => true,
        (_, Kind::Comment) => true,
        _ => true,
    }
}

/// Operator length at `bytes[i]`, if an operator starts there.
fn op_at(bytes: &[u8], i: usize) -> Option<usize> {
    let two = |a: u8, b: u8| i + 1 < bytes.len() && bytes[i] == a && bytes[i + 1] == b;
    if two(b'<', b'=') || two(b'>', b'=') || two(b'!', b'=') || two(b'=', b'=') || two(b'?', b'=') {
        return Some(2);
    }
    match bytes.get(i) {
        Some(b'=') | Some(b'<') | Some(b'>') => Some(1),
        _ => None,
    }
}

fn tokenize(src: &str) -> Option<Vec<Token<'_>>> {
    let bytes = src.as_bytes();
    let mut tokens: Vec<Token<'_>> = Vec::new();
    let mut newlines = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            newlines += 1;
            i += 1;
            continue;
        }
        if b == b'\r' || b == b' ' || b == b'\t' {
            i += 1;
            continue;
        }
        if b == b'{' {
            tokens.push(Token {
                kind: Kind::Open,
                text: &src[i..i + 1],
                newlines_before: std::mem::take(&mut newlines),
            });
            i += 1;
            continue;
        }
        if b == b'}' {
            tokens.push(Token {
                kind: Kind::Close,
                text: &src[i..i + 1],
                newlines_before: std::mem::take(&mut newlines),
            });
            i += 1;
            continue;
        }
        if b == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            let mut end = i;
            while end > start && (bytes[end - 1] == b' ' || bytes[end - 1] == b'\t') {
                end -= 1;
            }
            tokens.push(Token {
                kind: Kind::Comment,
                text: &src[start..end],
                newlines_before: std::mem::take(&mut newlines),
            });
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => {
                        // Skip the backslash and the escaped char (multi-byte safe).
                        i += 1;
                        if i < bytes.len() {
                            let step = src[i..].chars().next().map_or(1, |c| c.len_utf8());
                            i += step;
                        }
                    }
                    b'"' => {
                        i += 1;
                        closed = true;
                        break;
                    }
                    _ => i += 1,
                }
            }
            if !closed {
                return None;
            }
            tokens.push(Token {
                kind: Kind::Str,
                text: &src[start..i],
                newlines_before: std::mem::take(&mut newlines),
            });
            continue;
        }
        if let Some(len) = op_at(bytes, i) {
            tokens.push(Token {
                kind: Kind::Op,
                text: &src[i..i + len],
                newlines_before: std::mem::take(&mut newlines),
            });
            i += len;
            continue;
        }

        // Word: everything up to whitespace, brace, quote, comment or operator.
        let start = i;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_whitespace() || b == b'{' || b == b'}' || b == b'"' || b == b'#' {
                break;
            }
            if op_at(bytes, i).is_some() {
                break;
            }
            let step = src[i..].chars().next().map_or(1, |c| c.len_utf8());
            i += step;
        }
        if i == start {
            // A stray byte that starts no token (e.g. lone '!') — consume one
            // char as a word so the loop always advances; the parser will
            // have rejected such input anyway.
            let step = src[start..].chars().next().map_or(1, |c| c.len_utf8());
            i += step;
        }
        tokens.push(Token {
            kind: Kind::Word,
            text: &src[start..i],
            newlines_before: std::mem::take(&mut newlines),
        });
    }

    Some(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_spacing_and_indentation() {
        let input = "a={\n  b   =   1\n      c=yes\n}\n";
        let expected = "a = {\n\tb = 1\n\tc = yes\n}\n";
        assert_eq!(format_script(input).as_deref(), Some(expected));
    }

    #[test]
    fn preserves_comments_and_blank_lines() {
        let input = "# header comment  \n\n\n\nkey = value # trailing   \n";
        let expected = "# header comment\n\nkey = value # trailing\n";
        assert_eq!(format_script(input).as_deref(), Some(expected));
    }

    #[test]
    fn keeps_crlf_for_crlf_files_only() {
        let crlf = "a = {\r\n\tb = 1\r\n}\r\n";
        assert_eq!(format_script(crlf), Some(crlf.to_string()));
        let mixed = "a = {\r\n\tb = 1\n}\n";
        // 1 CRLF vs 2 LF -> LF wins for mixed files.
        assert_eq!(format_script(mixed).as_deref(), Some("a = {\n\tb = 1\n}\n"));
    }

    #[test]
    fn strips_bom_and_normalizes_eof() {
        let input = "\u{feff}a = 1";
        assert_eq!(format_script(input).as_deref(), Some("a = 1\n"));
    }

    #[test]
    fn refuses_unparseable_script() {
        assert_eq!(format_script("a = {\n\tb = 1\n"), None);
        assert_eq!(format_script("a = 1 = 2\n"), None);
        assert_eq!(format_script("garbage \"unterminated\n"), None);
    }

    #[test]
    fn is_idempotent() {
        let input = "a={ b = 1 c = { d = 2 } }\n# c\n";
        let once = format_script(input).expect("formats");
        let twice = format_script(&once).expect("formats");
        assert_eq!(once, twice);
    }

    #[test]
    fn comma_list_stays_glued() {
        let input = "tags = { \"A\",   \"B\",\n\t\"C\" }\n";
        assert_eq!(
            format_script(input).as_deref(),
            Some("tags = { \"A\", \"B\",\n\t\"C\" }\n")
        );
    }

    #[test]
    fn preserves_strings_verbatim() {
        let input = "name = \"café  {not a block}\"  \ntitle = \"x\"\n";
        assert_eq!(
            format_script(input).as_deref(),
            Some("name = \"café  {not a block}\"\ntitle = \"x\"\n")
        );
    }
}

use std::sync::Arc;

use crate::parser::ast::{self, ByteSpan, Range, Value};
use crate::validation::advanced_validation::{
    DOUBLE_ASSIGNMENT, IMPLICIT_EOF_CLOSE, MALFORMED_LEADING_DOT_NUMBER, SECTION_SIGN_IN_VALUE,
    STRAY_BRACE,
};
use nom::{
    IResult, Input, Parser,
    branch::alt,
    bytes::complete::{tag, take_while, take_while1},
    character::complete::{anychar, char, multispace0},
    combinator::{map, opt, peek, recognize},
    multi::many0,
    sequence::preceded,
};
use nom_locate::LocatedSpan;

type Span<'a> = LocatedSpan<&'a str>;

fn to_byte_span(span: Span) -> ByteSpan {
    ByteSpan {
        start: span.location_offset(),
        end: span.location_offset() + span.len(),
    }
}

fn to_range(span: Span) -> Range {
    let start_line = span.location_line() - 1;
    let start_col = span.get_column() as u32 - 1;
    let fragment = span.fragment();

    let mut end_line = start_line;
    let mut last_line_len = 0u32;
    for c in fragment.chars() {
        if c == '\n' {
            end_line += 1;
            last_line_len = 0;
        } else {
            last_line_len += c.len_utf8() as u32;
        }
    }

    let end_col = if end_line == start_line {
        start_col + fragment.len() as u32
    } else {
        last_line_len
    };

    Range {
        start_line,
        start_col,
        end_line,
        end_col,
    }
}

/// Precomputed lookup table for ASCII identifier characters.
///
/// `true` at byte value `b` means `b` can appear inside a HOI4 identifier.
/// Covers alphanumeric ASCII plus the special chars HOI4 allows.
static IDENTIFIER_CHARS: [bool; 128] = {
    let mut table = [false; 128];
    let mut i = 0;
    while i < 128 {
        let b = i as u8;
        if b.is_ascii_alphanumeric() {
            table[i] = true;
        }
        i += 1;
    }
    table[b'_' as usize] = true;
    table[b'.' as usize] = true;
    table[b':' as usize] = true;
    table[b'@' as usize] = true;
    table[b'[' as usize] = true;
    table[b']' as usize] = true;
    table[b'?' as usize] = true;
    table[b'^' as usize] = true;
    table[b'$' as usize] = true;
    table[b'/' as usize] = true;
    table[b'-' as usize] = true;
    table[b'\'' as usize] = true;
    table[b'%' as usize] = true;
    table[b'|' as usize] = true;
    table[b'*' as usize] = true;
    table
};

/// Returns `true` if `c` can appear inside a HOI4 identifier.
///
/// **Fast path** — ASCII chars via a precomputed 128-element lookup table
/// (single branch + array access, no Unicode tables consulted).
///
/// **Slow path** — non-ASCII chars fall back to `char::is_alphanumeric`
/// for rare identifiers like `jean_jaurès` found in some HOI4 files.
#[inline]
pub fn is_identifier_char(c: char) -> bool {
    if c.is_ascii() {
        IDENTIFIER_CHARS[c as usize]
    } else {
        // Non-ASCII alphanumeric (accents like é, à, è from HOI4 names/characters).
        // Also allow curly/smart quotes (\u{201c} \u{201d}) and curly apostrophe (\u{2019})
        // — they appear in vanilla 00_names.txt and the engine treats them as plain text.
        c.is_alphanumeric()
            || c == '\u{201c}'
            || c == '\u{201d}'
            || c == '\u{2019}'
            || c == '\u{00a7}'
    }
}

/// Match an identifier and return (ByteSpan, Range).
fn ident(input: Span) -> IResult<Span, (ByteSpan, Range)> {
    map(take_while1(is_identifier_char), |s: Span| {
        (to_byte_span(s), to_range(s))
    })
    .parse(input)
}

/// Parse a quoted string and return (resolved_content, ByteSpan_of_full_match, Range).
/// The ByteSpan covers the entire match including the surrounding quotes.
fn quoted_string(input: Span) -> IResult<Span, (String, ByteSpan, Range)> {
    let (input, opening) = recognize(char('\"')).parse(input)?;
    let opening_offset = opening.location_offset();
    let opening_line = opening.location_line();
    let opening_col = opening.get_column();

    let mut s = String::new();
    let mut current = input;

    loop {
        // Take all characters until we hit a closing quote or backslash escape.
        // For the common case (no escapes), this grabs the entire string content
        // in one go — a single `push_str` instead of N per-char pushes.
        let (next, content) = take_while(|c: char| c != '"' && c != '\\')(current)?;
        s.push_str(content.fragment());
        current = next;

        // Try to match the closing quote (opt + ? lets the error type be inferred)
        let (next, maybe_quote) = opt(char('"')).parse(current)?;
        if maybe_quote.is_some() {
            let range = Range {
                start_line: opening_line - 1,
                start_col: opening_col as u32 - 1,
                end_line: next.location_line() - 1,
                end_col: next.get_column() as u32 - 1,
            };
            let full_span = ByteSpan {
                start: opening_offset,
                end: next.location_offset(),
            };
            return Ok((next, (s, full_span, range)));
        }

        // Not a closing quote — must be an escape sequence
        let (next, _) = char('\\').parse(current)?;
        let (next, escaped) = anychar(next)?;
        s.push(escaped);
        current = next;
    }
}

fn number(input: Span) -> IResult<Span, (f64, Range)> {
    let (input, s) = recognize((
        opt(alt((char('-'), char('+')))),
        alt((
            recognize((
                take_while1(|c: char| c.is_ascii_digit()),
                opt((char('.'), take_while(|c: char| c.is_ascii_digit()))),
            )),
            recognize((char('.'), take_while1(|c: char| c.is_ascii_digit()))),
        )),
    ))
    .parse(input)?;

    let next_char = input.fragment().chars().next();
    if let Some(c) = next_char {
        // Same prefix-splitting guard as boolean(): a number must not run into
        // more identifier chars (`5_something`, `5.5` is already consumed here).
        // Keep the `%` carve-out (`50%` follows a number with no space).
        if is_identifier_char(c) && c != '%' {
            return Err(nom::Err::Error(nom::error::Error::new(
                input,
                nom::error::ErrorKind::Tag,
            )));
        }
    }

    Ok((input, (s.fragment().parse().unwrap(), to_range(s))))
}

fn boolean(input: Span) -> IResult<Span, (bool, Range)> {
    let (input, s) = alt((tag("yes"), tag("no"))).parse(input)?;
    let next_char = input.fragment().chars().next();
    if let Some(c) = next_char {
        // Reject when the `yes`/`no` is only a prefix of a longer identifier
        // (e.g. `no_focus`, `yes_picture`). `is_alphanumeric()` alone let `_`,
        // `.`, `-`, etc. through, mis-parsing `no_focus` as false + dangling
        // `_focus`. Identifier chars cover the full HOI4 identifier set.
        if is_identifier_char(c) {
            return Err(nom::Err::Error(nom::error::Error::new(
                input,
                nom::error::ErrorKind::Tag,
            )));
        }
    }

    Ok((input, (*s.fragment() == "yes", to_range(s))))
}

/// Parse a comment after `#`. Returns (ByteSpan_for_text_after_hash, Range).
fn comment(input: Span) -> IResult<Span, (ByteSpan, Range)> {
    let (input, s) =
        recognize(preceded(char('#'), take_while(|c| c != '\n' && c != '\r'))).parse(input)?;
    let span = to_byte_span(s);
    let range = to_range(s);
    // Skip the '#' prefix
    let span = ByteSpan {
        start: span.start + 1,
        end: span.end,
    };
    Ok((input, (span, range)))
}

fn operator(input: Span) -> IResult<Span, (ast::Operator, Range)> {
    alt((
        map(tag("<="), |s| (ast::Operator::LessOrEqual, to_range(s))),
        map(tag(">="), |s| (ast::Operator::GreaterOrEqual, to_range(s))),
        map(tag("!="), |s| (ast::Operator::NotEquals, to_range(s))),
        map(tag("="), |s| (ast::Operator::Equals, to_range(s))),
        map(tag("<"), |s| (ast::Operator::LessThan, to_range(s))),
        map(tag(">"), |s| (ast::Operator::GreaterThan, to_range(s))),
    ))
    .parse(input)
}

fn parse_tagged_block(input: Span) -> IResult<Span, (ByteSpan, Vec<ast::Entry>, Range, Range)> {
    let (input, (tag_span, tag_range)) = ident(input)?;
    let (input, (entries, block_range)) = preceded(skip_ws_comments, parse_block).parse(input)?;

    let range = Range {
        start_line: tag_range.start_line,
        start_col: tag_range.start_col,
        end_line: block_range.end_line,
        end_col: block_range.end_col,
    };

    Ok((input, (tag_span, entries, block_range, range)))
}

/// Parse an identifier value with numeric fallback.
/// This is a standalone function (not a combinator) because we need
/// access to the raw span fragment for number checking.
fn parse_identifier_value(input: Span) -> IResult<Span, ast::NodeedValue> {
    let (input, raw) = recognize(take_while1(is_identifier_char)).parse(input)?;
    let range = to_range(raw);
    let byte_span = to_byte_span(raw);
    let text = raw.fragment();

    // Fast-path: only try f64 parsing if the string starts with a digit, '-', or '+'.
    // NOTE: NOT '.' — HOI4 rejects leading-dot numbers (empirically verified:
    // `Malformed token: .5`). A `.5` stays a String and is flagged by the
    // leading-dot-number scan (HOM6004) instead. This avoids the expensive
    // str::parse::<f64> call on every identifier.
    if let Some(first_byte) = text.as_bytes().first() {
        if first_byte.is_ascii_digit() || *first_byte == b'-' || *first_byte == b'+' {
            if let Ok(n) = text.parse::<f64>() {
                if n.is_finite() {
                    return Ok((
                        input,
                        ast::NodeedValue {
                            value: Value::Number(n),
                            range,
                        },
                    ));
                }
            }
        }
    }

    Ok((
        input,
        ast::NodeedValue {
            value: Value::String(byte_span),
            range,
        },
    ))
}

fn parse_value(input: Span) -> IResult<Span, ast::NodeedValue> {
    alt((
        map(quoted_string, |(s, _, r)| ast::NodeedValue {
            value: Value::QuotedString(s),
            range: r,
        }),
        map(boolean, |(b, r)| ast::NodeedValue {
            value: Value::Boolean(b),
            range: r,
        }),
        map(parse_tagged_block, |(tag_span, entries, br, r)| {
            ast::NodeedValue {
                value: Value::TaggedBlock(tag_span, entries, br),
                range: r,
            }
        }),
        parse_identifier_value,
        map(number, |(n, r)| ast::NodeedValue {
            value: Value::Number(n),
            range: r,
        }),
        map(parse_block, |(v, r)| ast::NodeedValue {
            value: Value::Block(v),
            range: r,
        }),
    ))
    .parse(input)
}

/// Advance a span by a raw BYTE count computed from its own fragment
/// (`len()`, `find()`, byte scans), keeping nom_locate's line/column
/// bookkeeping.
///
/// Do NOT do this with `nom::bytes::complete::take(n)`: nom 8 routes the
/// count through `Input::slice_index`, which counts `Input::Item`s — CHARS
/// for `&str`. A byte offset larger than the char count fails with
/// `ErrorKind::Eof` (one `ã` in a comment is enough), and a smaller one
/// overshoots into the following input. `Input::take_from` is a byte index
/// for `&str` — the same slice `&fragment[n..]` would give, but with the
/// LocatedSpan offset/line advanced correctly instead of reset.
pub(crate) fn advance_bytes(span: Span, byte_count: usize) -> Span {
    let len = span.fragment().len();
    debug_assert!(
        byte_count <= len,
        "advance_bytes past end: {byte_count} > {len}"
    );
    span.take_from(byte_count.min(len))
}

fn parse_block(input: Span) -> IResult<Span, (Vec<ast::Entry>, Range)> {
    let (input, start) = preceded(skip_ws_comments, recognize(char('{'))).parse(input)?;
    // Comma-separated lists: HOI4 allows commas between block entries (e.g.
    // `traits = { trait_cautious, inflexible_strategist }`). Treat each comma
    // as an optional separator before entries, like whitespace, so both
    // space-separated and comma-separated entry lists are accepted.
    let (input, entries) = many0(preceded(
        opt(tag(",")),
        preceded(skip_ws_comments, parse_entry),
    ))
    .parse(input)?;
    // Try explicit closing '}' first. If not found, check if remaining
    // content is only closing braces (safe implicit close) or new scopes
    // after the gap (structural break — propagate error for HOM001).
    match preceded(skip_ws_comments, recognize(char('}'))).parse(input) {
        Ok((remaining, end)) => {
            let range = Range {
                start_line: start.location_line() - 1,
                start_col: start.get_column() as u32 - 1,
                end_line: end.location_line() - 1,
                end_col: end.get_column() as u32,
            };
            Ok((remaining, (entries, range)))
        }
        Err(nom::Err::Error(_)) if only_closing_braces_until_eof(input) => {
            let remaining = advance_bytes(input, input.fragment().len());
            let range = Range {
                start_line: start.location_line() - 1,
                start_col: start.get_column() as u32 - 1,
                end_line: input.location_line() - 1,
                end_col: input.get_column() as u32,
            };
            Ok((remaining, (entries, range)))
        }
        Err(nom::Err::Error(_)) => Err(nom::Err::Error(nom::error::Error::new(
            input,
            nom::error::ErrorKind::Eof,
        ))),
        Err(e) => Err(e),
    }
}

/// After a missing `}`, check whether everything remaining is only `}` tokens
/// (plus whitespace and comments). If so, the engine can safely close at EOF.
/// If a non-`}` token appears, a new scope exists after the gap — unrecoverable.
fn only_closing_braces_until_eof(span: Span) -> bool {
    let bytes = span.fragment().as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        match bytes[i] {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            b'#' => {
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'}' => i += 1,
            _ => return false,
        }
    }
    true
}

fn skip_ws_comments(input: Span) -> IResult<Span, ()> {
    let (input, _) = multispace0(input)?;
    // Consume `;` statement terminators used by the GUI/GFX dialect (and any
    // stray terminators) — the Clausewitz parser treats `;` as whitespace.
    let (input, _) = take_while(|c: char| c == ';')(input)?;
    let (input, _) = multispace0(input)?;
    match comment(input) {
        Ok((remaining, _)) => skip_ws_comments(remaining),
        Err(_) => Ok((input, ())),
    }
}

fn parse_assignment(input: Span) -> IResult<Span, ast::Assignment> {
    // Keys are identifiers in practice; support quoted keys for robustness.
    let (input, (key_span, key_range)) =
        alt((ident, map(quoted_string, |(_, bs, r)| (bs, r)))).parse(input)?;
    let (input, (op, op_range)) = preceded(skip_ws_comments, operator).parse(input)?;
    let (input, val) = preceded(skip_ws_comments, parse_value).parse(input)?;
    // Recover from `key = v1 = v2` on the same line (no scope change) — a common
    // slip e.g. `custom_effect_tooltip = tooltip = SOME_LOC`. Not a hard error.
    let (input, val) = recover_chained_equals(input, val)?;

    Ok((
        input,
        ast::Assignment {
            key: key_span,
            key_range,
            operator: op,
            operator_range: op_range,
            value: val,
        },
    ))
}

/// Recover from an accidental double assignment on one line: `key = v1 = v2 [=..]`.
///
/// HOI4 has no `key = v1 = v2` construct without a scope change (`key = { ... }`),
/// so a scalar value immediately followed by another `=` is a user slip. We treat
/// the LAST value as the assignment's value and drop the stray middle, so the file
/// keeps parsing instead of hard-failing and cascading bogus errors (as seen in
/// `ZHI_decisions.txt`). Only a non-block value can be chained — a block consumed
/// its own `}` already, so a following `=` belongs to the next entry.
fn recover_chained_equals(input: Span, first: ast::NodeedValue) -> IResult<Span, ast::NodeedValue> {
    if matches!(
        first.value,
        ast::Value::Block(_) | ast::Value::TaggedBlock(..)
    ) {
        return Ok((input, first));
    }

    let mut cur = input;
    let mut val = first;
    loop {
        let ahead = peek(preceded(skip_ws_comments, char('='))).parse(cur);
        if ahead.is_err() {
            break;
        }
        let after_eq = match preceded(skip_ws_comments, char('=')).parse(cur) {
            Ok((rem, _)) => rem,
            Err(_) => break,
        };
        match preceded(skip_ws_comments, parse_value).parse(after_eq) {
            Ok((rem, nv)) => {
                val = nv;
                cur = rem;
            }
            Err(_) => break,
        }
    }
    Ok((cur, val))
}

/// Byte-scan for leading-dot numbers (`.5`) which the engine REJECTS
/// (empirically: `Malformed token: .5`). `.5` must be written `0.5`. The parser
/// keeps it as a String so the file parses; this supplies the specific HOM6004
/// ERROR pointing at the offending token. Skips strings/comments; never flags
/// `0.5` (digit before the dot) or dotted identifiers (`foo.bar`).
fn collect_leading_dot_number_ranges(input: &str) -> Vec<Range> {
    let b = input.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let loc = |pos: usize| -> (u32, u32) {
        let line = input[..pos].matches('\n').count() as u32;
        let col = (pos - input[..pos].rfind('\n').map_or(0, |p| p + 1)) as u32;
        (line, col)
    };

    let mut i = 0;
    while i < n {
        match b[i] {
            b'#' => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < n && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'.' => {
                // Token-start dot (previous char not part of an identifier) with
                // a digit right after = a leading-dot number.
                //
                // The previous CHARACTER must be checked, not the previous BYTE:
                // for a non-ASCII char the preceding byte is a UTF-8
                // continuation byte (0x80-0xBF), which is not ASCII, so a
                // byte-level `is_ascii() && is_identifier_char(...)` test
                // reported "no identifier before the dot" and flagged valid
                // identifiers. `is_identifier_char` deliberately admits
                // non-ASCII alphanumerics (vanilla 00_names.txt), so event IDs
                // like `crisé.12` or `событие.1` are legal and must not fire
                // HOM6004. Slicing at `i` is safe: `b[i]` is the ASCII '.'.
                let prev_ok = input[..i]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !is_identifier_char(c));
                let next_ok = i + 1 < n && b[i + 1].is_ascii_digit();
                if prev_ok && next_ok {
                    let mut j = i + 1;
                    while j < n && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    let (l0, c0) = loc(i);
                    let (l1, c1) = loc(j);
                    out.push(Range {
                        start_line: l0,
                        start_col: c0,
                        end_line: l1,
                        end_col: c1,
                    });
                    i = j;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn parse_entry(input: Span) -> IResult<Span, ast::Entry> {
    alt((
        map(comment, |(bs, r)| ast::Entry::Comment(bs, r)),
        map(parse_assignment, ast::Entry::Assignment),
        map(parse_value, ast::Entry::Value),
    ))
    .parse(input)
}

/// Byte-scan for accidental double assignments on one line: `key = value = value`.
///
/// Matches exactly what `recover_chained_equals` recovers (a scalar value
/// immediately followed by another standalone `=`), so we can surface a specific,
/// descriptive ERROR (HOM6003) instead of the generic "Parsing error" the engine
/// otherwise drowns the file in. Returns AST ranges (byte columns).
fn collect_double_assignment_ranges(input: &str) -> Vec<Range> {
    let b = input.as_bytes();
    let n = b.len();
    let mut out = Vec::new();

    // byte index just past whitespace/comments from `pos`
    fn skip_ws(b: &[u8], n: usize, mut i: usize) -> usize {
        loop {
            while i < n && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            if i < n && b[i] == b'#' {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            break;
        }
        i
    }
    let loc = |pos: usize| -> (u32, u32) {
        let line = input[..pos].matches('\n').count() as u32;
        let col = (pos - input[..pos].rfind('\n').map_or(0, |p| p + 1)) as u32;
        (line, col)
    };
    let is_assign_eq = |i: usize| -> bool {
        i < n
            && b[i] == b'='
            && (i == 0 || !matches!(b[i - 1], b'<' | b'>' | b'!' | b'='))
            && (i + 1 >= n || !matches!(b[i + 1], b'>' | b'<' | b'='))
    };

    let mut i = 0;
    while i < n {
        match b[i] {
            b'#' => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < n && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {
                if is_assign_eq(i) {
                    let vs = skip_ws(b, n, i + 1);
                    if vs < n && b[vs] != b'{' && b[vs] != b'}' && b[vs] != b'=' {
                        let ve = if b[vs] == b'"' {
                            let mut j = vs + 1;
                            while j < n && b[j] != b'"' {
                                if b[j] == b'\\' {
                                    j += 1;
                                }
                                j += 1;
                            }
                            (j + 1).min(n)
                        } else {
                            let mut j = vs;
                            while j < n
                                && !matches!(
                                    b[j],
                                    b' ' | b'\t'
                                        | b'\r'
                                        | b'\n'
                                        | b'='
                                        | b'{'
                                        | b'}'
                                        | b'#'
                                        | b';'
                                        | b','
                                )
                            {
                                j += 1;
                            }
                            j
                        };
                        let nxt = skip_ws(b, n, ve);
                        if nxt < n && is_assign_eq(nxt) {
                            let (l0, c0) = loc(i);
                            let (l1, c1) = loc(nxt);
                            out.push(Range {
                                start_line: l0,
                                start_col: c0,
                                end_line: l1,
                                end_col: c1 + 1,
                            });
                            i = nxt;
                            continue;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out
}

/// Scan forward from the given span to find a brace that resynchronizes block depth.
///
/// Skips comments (`#` to EOL) and quoted strings (`"..."` with escape handling)
/// to avoid false matches.
///
/// `start_depth` represents how many unmatched `{` we already owe:
/// - `0` for callers NOT inside a block (parse_script main loop)
/// - `-1` for callers that owe one `}` (parse_block — opening `{` already consumed)
///
/// When a `}` makes `depth < start_depth`, that's the resync point — the caller
/// should consume up to and including that byte and resume parsing.
///
/// Returns the number of bytes to advance for resync, or `None` if no resync
/// point is found before end of input.
///
/// Uses byte-level scanning which is safe for UTF-8 because we only match
/// single-byte ASCII characters (`#`, `"`, `{`, `}`, `\n`).
fn find_resync_point(span: Span, start_depth: i32) -> Option<usize> {
    let fragment = span.fragment();
    let bytes = fragment.as_bytes();
    let len = bytes.len();
    let mut depth = start_depth;
    let mut i = 0;

    while i < len {
        match bytes[i] {
            b'#' => {
                // Skip comment to end of line
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                // Consume the newline if present
                if i < len {
                    i += 1;
                }
            }
            b'"' => {
                // Skip quoted string content (handling escape sequences)
                i += 1; // skip opening quote
                while i < len {
                    if bytes[i] == b'\\' {
                        i += 2; // skip escaped character
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1; // skip closing quote
                        break;
                    }
                    i += 1;
                }
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
                if depth < start_depth {
                    return Some(i); // consume up to and including this '}'
                }
            }
            _ => {
                i += 1;
            }
        }
    }

    None // no resync point found
}

fn to_error_range(span: Span) -> Range {
    let start_line = span.location_line() - 1;
    let start_col = span.get_column() as u32 - 1;
    let fragment = span.fragment();

    let mut end_col = start_col;
    for (i, c) in fragment.chars().enumerate() {
        if c == '\n' || c == '\r' || i >= 20 {
            break;
        }
        end_col += 1;
    }

    if end_col == start_col {
        end_col += 1;
    }

    Range {
        start_line,
        start_col,
        end_line: start_line,
        end_col,
    }
}

/// Returns the net brace depth at EOF (>0 means unclosed blocks).
fn brace_balance(source: &str) -> i32 {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut depth = 0i32;
    let mut i = 0;
    while i < len {
        match bytes[i] {
            b'#' => {
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < len && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth
}

pub fn parse_script(input: &str) -> (ast::Script, Vec<(String, Range)>) {
    // Strip BOM if present — all ByteSpan offsets are relative to the cleaned text,
    // and Script.source will contain the cleaned text.
    let input_clean: Arc<str> = Arc::from(input.strip_prefix('\u{feff}').unwrap_or(input));
    let source_ref: &str = &input_clean;
    let mut span = Span::new(source_ref);
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    let mut stray_braces: Vec<Range> = Vec::new();

    // Brace-resync recovery is the ONLY use of find_resync_point, and it
    // scans the *entire remaining file* on every failed parse_entry. For a
    // brace-less file (e.g. ;-separated map data) every failure triggers a
    // full-remaining-file scan — O(n²) over ~264k lines of unitstacks.txt
    // (observed >200 s parse). If the whole file has no braces, resync can
    // never succeed, so skip the scan entirely: each error then costs only
    // the line-skip below (O(n) total).
    let has_any_brace = input_clean.bytes().any(|b| b == b'{' || b == b'}');

    loop {
        // Skip leading whitespace
        if let Ok((remainder, _)) = multispace0::<Span, nom::error::Error<Span>>(span) {
            span = remainder;
        }

        if span.fragment().is_empty() {
            break;
        }

        match parse_entry(span) {
            Ok((remainder, entry)) => {
                entries.push(entry);
                span = remainder;
            }
            Err(_) => {
                // Recovery: try bracket-matching depth resynchronization first.
                // This handles stray `}` at the wrong depth — Clausewitz silently
                // ignores these, so we recover WITHOUT emitting HOM001 when the
                // resync succeeds. Only emit an error when we can't recover.
                // Falls back to line-skip if no brace resync is found.
                // CRITICAL: use `take` to consume bytes through nom, preserving
                // LocatedSpan's offset tracking.  Span::new(subslice) would reset
                // location_offset() to 0, making future ByteSpan offsets relative
                // to the subslice instead of the original source — causing
                // &source[bad_start..] to land inside multi-byte characters.
                if has_any_brace {
                    if let Some(advance) = find_resync_point(span, 0) {
                        stray_braces.push(to_error_range(span));
                        span = advance_bytes(span, advance);
                        continue; // resync succeeded — silent recovery
                    }
                }

                let range = to_error_range(span);
                let mut snippet = span
                    .fragment()
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if snippet.len() > 30 {
                    snippet = snippet.chars().take(30).collect::<String>();
                    snippet.push_str("...");
                }
                if snippet.is_empty() {
                    snippet = span.fragment().chars().take(10).collect::<String>();
                }

                errors.push((format!("Parsing error near: '{}'", snippet), range));

                // Brace-resync failed — try line-skip as last resort
                if let Some(pos) = span.fragment().find('\n') {
                    span = advance_bytes(span, pos + 1);
                } else {
                    break;
                }
            }
        }
    }

    // Scan for § (section sign) in unquoted values — the engine silently
    // corrupts suffixed numbers to 0 or errors on infix positions.
    {
        let bytes = input_clean.as_bytes();
        let len = bytes.len();
        let mut i = 0;
        while i < len {
            match bytes[i] {
                b'#' => {
                    while i < len && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                b'"' => {
                    i += 1;
                    while i < len && bytes[i] != b'"' {
                        if bytes[i] == b'\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                0xc2 if i + 1 < len && bytes[i + 1] == 0xa7 => {
                    let line = input_clean[..i].matches('\n').count() as u32;
                    let col = i - input_clean[..i].rfind('\n').map_or(0, |p| p + 1);
                    errors.push((
                        format!(
                            "{}: Section sign `§` in unquoted value at L{}:{}. \
                             The engine either silently corrupts the value to 0 \
                             or errors out depending on position.",
                            SECTION_SIGN_IN_VALUE,
                            line + 1,
                            col + 1
                        ),
                        Range {
                            start_line: line,
                            start_col: col as u32,
                            end_line: line,
                            end_col: (col + 2) as u32,
                        },
                    ));
                    i += 2;
                }
                _ => {
                    i += 1;
                }
            }
        }
    }

    // Surface a SPECIFIC ERROR (HOM6003) for an accidental double assignment
    // (`key = value = value`) instead of letting it degrade into the generic
    // "Parsing error". The AST was already recovered (last value wins), so the
    // file keeps parsing — this just tells the modder it's a real engine error.
    for r in collect_double_assignment_ranges(&input_clean) {
        errors.push((
            format!(
                "{}: Accidental double assignment `key = value = value` on one line. \
                 HOI4 does not allow this (Clausewitz throws \"Unexpected token: =\"). \
                 Remove the extra `=`: use `key = value`, or a block `key = {{ ... }}`.",
                DOUBLE_ASSIGNMENT
            ),
            r,
        ));
    }

    // Leading-dot numbers (`.5`) — engine REJECTS them (`Malformed token: .5`);
    // keep the AST as String but surface a specific ERROR telling them to use `0.5`.
    for r in collect_leading_dot_number_ranges(&input_clean) {
        errors.push((
            format!(
                "{}: Malformed number starting with a dot. The engine rejects `.5` \
                 (\"Malformed token: .5\") — write it with a leading zero: `0.5`.",
                MALFORMED_LEADING_DOT_NUMBER
            ),
            r,
        ));
    }

    let closed_by_eof = brace_balance(&input_clean) > 0;

    // Emit HOM6001 INFO for each stray closing brace silently consumed
    for range in &stray_braces {
        errors.push((
            format!(
                "{}: Extra closing brace `}}` does not match any open block. \
                 The Clausewitz engine silently discards it, but consider removing it.",
                STRAY_BRACE
            ),
            range.clone(),
        ));
    }

    if closed_by_eof {
        let last_line = input_clean.lines().count().max(1) as u32;
        errors.push((
            format!(
                "{}: Block implicitly closed at end of file. The Clausewitz \
                 engine accepts this, but consider adding the closing }}.",
                IMPLICIT_EOF_CLOSE
            ),
            Range {
                start_line: last_line - 1,
                start_col: 0,
                end_line: last_line - 1,
                end_col: 1,
            },
        ));
    }

    (
        ast::Script {
            source: input_clean.clone(),
            entries,
            closed_by_eof,
        },
        errors,
    )
}

// ---------------------------------------------------------------------------
// SECTION - Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_basic() {
        let input = r#"
        # This is a test HOI4 script
        country_event = {
            id = test.1
            is_triggered_only = yes
            trigger = {
                tag = GER
                has_war = no
            }
        }
        "#;
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        assert_eq!(script.entries.len(), 2); // Comment and Assignment
    }

    #[test]
    fn test_parse_complex() {
        let input = r#"
        modifier = {
            political_power_factor = 0.15
            stability_factor > -0.1
            tag != "ENG"
            [?my_var] = 10
            array^0 = 1
        }
        "#;
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        assert_eq!(script.entries.len(), 1);
    }

    #[test]
    fn test_parse_quoted_escapes() {
        let input = r#"title = "Event \"The Great War\" Begins""#;
        let (_script, errors) = parse_script(input);
        assert!(errors.is_empty());
    }

    #[test]
    fn test_parse_dots_in_key() {
        let input = r#"title = daw.2.t"#;
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        assert_eq!(script.entries.len(), 1);
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            let val = ass.value.value.as_str(&script.source);
            assert_eq!(val, Some("daw.2.t"));
        } else {
            panic!("Value should be a string/identifier");
        }
    }

    #[test]
    fn test_parse_pipe_in_value() {
        let input = r#"custom_effect_tooltip = tech_effect|sp_naval_support_ships_pick_a"#;
        let (_script, errors) = parse_script(input);
        assert!(errors.is_empty());
    }

    #[test]
    fn test_byte_span_resolve() {
        let input = "key = hello_world";
        let (script, _errors) = parse_script(input);
        assert!(_errors.is_empty());
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert_eq!(ass.key_text(&script.source), "key");
            if let ast::Value::String(span) = &ass.value.value {
                assert_eq!(span.resolve(&script.source), "hello_world");
            } else {
                panic!("Expected Value::String");
            }
        }
    }

    #[test]
    fn test_quoted_string_value() {
        let input = r#"name = "hello world""#;
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            if let ast::Value::QuotedString(s) = &ass.value.value {
                assert_eq!(s, "hello world");
            } else {
                panic!("Expected Value::QuotedString");
            }
        }
    }

    #[test]
    fn test_byte_span_comment() {
        let input = "# comment text\nkey = val";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        if let ast::Entry::Comment(bs, _) = &script.entries[0] {
            assert_eq!(bs.resolve(&script.source), " comment text");
        }
    }

    #[test]
    fn test_number_vs_string() {
        let input = "num = 15.0\nstr = test_val";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        // First: number
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert!(matches!(ass.value.value, ast::Value::Number(_)));
        }
        // Second: string
        if let ast::Entry::Assignment(ass) = &script.entries[1] {
            assert!(matches!(ass.value.value, ast::Value::String(_)));
            assert_eq!(ass.value.value.as_str(&script.source), Some("test_val"));
        }
    }

    #[test]
    fn test_tagged_block_tag() {
        let input = "my_tag { inner = val }";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        if let ast::Entry::Value(nv) = &script.entries[0] {
            if let ast::Value::TaggedBlock(tag, _, _) = &nv.value {
                assert_eq!(tag.resolve(&script.source), "my_tag");
            } else {
                panic!("Expected TaggedBlock, got {:?}", nv.value);
            }
        } else {
            panic!("Expected Entry::Value with TaggedBlock");
        }
    }

    /// `yes`/`no` followed by more identifier chars must NOT parse as a boolean
    /// prefix (was splitting `no_focus` into `false` + a dangling `_focus`).
    #[test]
    fn test_boolean_prefix_does_not_split_identifier() {
        let (script, errors) = parse_script("a = no_focus\nb = yes_picture\n");
        assert!(errors.is_empty());
        let strings: Vec<&str> = script
            .entries
            .iter()
            .filter_map(|e| match e {
                ast::Entry::Assignment(a) => a.value.value.as_str(&script.source),
                _ => None,
            })
            .collect();
        // Both must be kept as whole String identifiers, not split.
        assert_eq!(strings, vec!["no_focus", "yes_picture"]);
    }

    /// A number followed by identifier chars is a String identifier, not a bare
    /// number + dangling suffix (e.g. `5_something`).
    #[test]
    fn test_number_prefix_does_not_split_identifier() {
        let (script, errors) = parse_script("a = 5_something\n");
        assert!(errors.is_empty());
        let vals: Vec<&str> = script
            .entries
            .iter()
            .filter_map(|e| match e {
                ast::Entry::Assignment(a) => a.value.value.as_str(&script.source),
                _ => None,
            })
            .collect();
        assert_eq!(vals, vec!["5_something"]);
    }

    /// Leading-dot numbers (`.5`) — the engine REJECTS them (empirically:
    /// `Malformed token: .5`), so `.5` stays a String and gets a SPECIFIC HOM6004
    /// error telling the modder to use `0.5`. Negative/decimal numbers stay Number.
    #[test]
    fn test_leading_dot_number_is_number() {
        let (script, errors) = parse_script("a = .5\nb = -0.5\nc = 0.5\nd = not_a_number\n");
        use ast::Value;
        let kinds: Vec<String> = script
            .entries
            .iter()
            .filter_map(|e| match e {
                ast::Entry::Assignment(a) => Some(match &a.value.value {
                    Value::Number(n) => format!("num:{n}"),
                    Value::String(_) => "str".to_string(),
                    _ => "other".to_string(),
                }),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds[0], "str",
            ".5 stays String (engine rejects leading-dot numbers)"
        );
        assert_eq!(kinds[1], "num:-0.5", "-0.5 must be Number");
        assert_eq!(kinds[2], "num:0.5", "0.5 must be Number");
        assert_eq!(kinds[3], "str", "non-numeric identifier stays String");

        // A specific HOM6004 ERROR is surfaced for the `.5`; no generic parse error.
        assert!(
            errors
                .iter()
                .any(|(m, _)| m.starts_with(MALFORMED_LEADING_DOT_NUMBER)),
            "expected HOM6004 for .5, got: {errors:?}"
        );
        assert!(
            errors
                .iter()
                .all(|(m, _)| m.starts_with(MALFORMED_LEADING_DOT_NUMBER)),
            "no generic parse errors expected, got: {errors:?}"
        );
    }

    /// REGRESSION (HOM6004 false positive): the "is there an identifier before
    /// the dot?" guard tested the previous BYTE. For a non-ASCII character the
    /// preceding byte is a UTF-8 continuation byte, which is not ASCII, so the
    /// guard concluded the dot started a token and flagged perfectly legal
    /// identifiers as malformed leading-dot numbers.
    ///
    /// `is_identifier_char` deliberately accepts non-ASCII alphanumerics (they
    /// appear in vanilla `00_names.txt`), so accented / Cyrillic event IDs are
    /// valid HOI4 and must not produce an ERROR. False positives are the one
    /// thing this validator must never do.
    #[test]
    fn test_leading_dot_no_false_positive_on_non_ascii_identifiers() {
        let valid = [
            "name = café.5",
            "id = событие.1",
            "country_event = { id = crisé.12 }",
            "a = foo.bar",
            "b = 0.5",
            "c = ワールド.7",
        ];
        for src in valid {
            let ranges = collect_leading_dot_number_ranges(src);
            assert!(
                ranges.is_empty(),
                "HOM6004 false positive on valid input {src:?}: {ranges:?}"
            );
        }

        // Counter-case: a non-ASCII SYMBOL (not alphanumeric) is not an
        // identifier char, so a dot after it really does start a token and
        // must still be flagged. This is the boundary the fix must respect —
        // "non-ASCII" alone is not the test, `is_identifier_char` is.
        assert_eq!(
            collect_leading_dot_number_ranges("x = 🎖.5").len(),
            1,
            "a dot after a non-identifier symbol is still a leading-dot number"
        );
    }

    /// The genuine `.5` cases must still be caught after the char-boundary fix,
    /// including when a multi-byte character sits earlier on the same line.
    #[test]
    fn test_leading_dot_still_detects_real_cases() {
        for src in [
            "a = .5",
            "a = { .5 }",
            "threshold = .25",
            // multi-byte earlier on the line must not mask a real one
            "desc = \"café\" value = .5",
            "х = .5",
        ] {
            assert_eq!(
                collect_leading_dot_number_ranges(src).len(),
                1,
                "expected exactly one HOM6004 for {src:?}"
            );
        }
        // Strings and comments are still skipped.
        for src in ["a = \".5\"", "# a = .5", "a = 1 # .5 in a comment"] {
            assert!(
                collect_leading_dot_number_ranges(src).is_empty(),
                "must not flag inside string/comment: {src:?}"
            );
        }
    }

    /// REGRESSION: a `key = v1 = v2` on a single line (no scope change, no braces)
    /// is a common modding slip (`custom_effect_tooltip = tooltip = SOME_LOC`). The
    /// parser must RECOVER instead of hard-failing the whole file: the assignment's
    /// value becomes the LAST token after the extra `=` (drop the stray middle).
    #[test]
    fn test_double_assignment_same_line_recovery_last_value_wins() {
        let (script, errors) = parse_script(
            "foo = bar = baz\none = two = three\ncustom_effect_tooltip = tooltip = ZHI_decrease_damage_by_10\n",
        );
        // No hard generic parse error — the AST recovers (file keeps parsing), but
        // the parser surfaces a SPECIFIC HOM6003 diagnostic per occurrence.
        assert!(!errors.is_empty());
        assert!(
            errors.iter().all(|(m, _)| m.starts_with(DOUBLE_ASSIGNMENT)),
            "expected only HOM6003 double-assignment errors, got: {errors:?}"
        );
        assert_eq!(errors.len(), 3, "one HOM6003 per double-assignment line");

        let keys: Vec<&str> = script
            .entries
            .iter()
            .filter_map(|e| match e {
                ast::Entry::Assignment(a) => Some(a.key_text(&script.source)),
                _ => None,
            })
            .collect();
        assert_eq!(keys, vec!["foo", "one", "custom_effect_tooltip"]);

        // Recovery semantics: last value wins (and the real-world slip resolves to
        // the intended loc key, not the stray `tooltip` middle).
        let vals: Vec<&str> = script
            .entries
            .iter()
            .filter_map(|e| match e {
                ast::Entry::Assignment(a) => a.value.value.as_str(&script.source),
                _ => None,
            })
            .collect();
        assert_eq!(vals, vec!["baz", "three", "ZHI_decrease_damage_by_10"]);
    }

    /// The recovery must NOT collapse distinct entries or a block value.
    #[test]
    fn test_double_assignment_recovery_does_not_affect_blocks() {
        // `key = value` and `key = { block }` are unchanged; chained `=` only
        // recovers when a scalar is wrongly followed by `=`.
        let (script, errors) =
            parse_script("plain = val\ntooltip = tt = to1\nblock = { inner = 1 }\n");
        // Exactly one double-assignment (tooltip), surfaced as HOM6003; the plain
        // assignment and the block produce no diagnostic.
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0].0.starts_with(DOUBLE_ASSIGNMENT),
            "expected HOM6003 for tooltip, got: {:?}",
            errors
        );
        let vals: Vec<&str> = script
            .entries
            .iter()
            .filter_map(|e| match e {
                ast::Entry::Assignment(a) => a.value.value.as_str(&script.source),
                _ => None,
            })
            .collect();
        // plain=val, tooltip=to1 (last wins). block's as_str is None.
        assert_eq!(vals, vec!["val", "to1"]);
        // The block entry is still a block.
        let block_present = script.entries.iter().any(|e| {
            matches!(e, ast::Entry::Assignment(a) if matches!(a.value.value, ast::Value::Block(_)))
        });
        assert!(block_present, "block value must be untouched");
    }

    #[test]
    fn test_entry_key_helper() {
        let input = "some_key = 42";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert_eq!(ass.key_text(&script.source), "some_key");
        } else {
            panic!("Expected Assignment entry");
        }
    }

    #[test]
    fn test_bom_stripping() {
        let input = "\u{feff}key = val";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert_eq!(ass.key_text(&script.source), "key");
        } else {
            panic!("Expected Assignment entry");
        }
        // Source should NOT contain BOM
        assert!(!script.source.contains('\u{feff}'));
    }

    #[test]
    fn test_multibyte_byte_span_offsets() {
        // Test with non-ASCII characters spanning multiple bytes
        // Using accented chars which ARE valid identifier chars (alphanumeric + special)
        let input = "äöü_ñ = value\nkey = café\n# naïve comment\ncafé = 42\nname = \"café ｡\"";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "Parse errors: {:?}", errors);

        // Entry 0: "äöü_ñ = value"
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            let key = ass.key_text(&script.source);
            assert_eq!(key, "äöü_ñ", "Got key: {:?}", key);
            let val = ass.value.value.as_str(&script.source);
            assert_eq!(val, Some("value"));
        } else {
            panic!("Entry 0 should be Assignment");
        }

        // Entry 1: "key = café" — café as identifier value
        if let ast::Entry::Assignment(ass) = &script.entries[1] {
            let key = ass.key_text(&script.source);
            assert_eq!(key, "key");
            let val = ass.value.value.as_str(&script.source);
            assert_eq!(val, Some("café"), "Value should be café, got {:?}", val);
        } else {
            panic!("Entry 1 should be Assignment");
        }

        // Entry 2: comment "# naïve comment"
        if let ast::Entry::Comment(bs, _) = &script.entries[2] {
            let comment = bs.resolve(&script.source);
            assert_eq!(
                comment, " naïve comment",
                "Comment text mismatch: {:?}",
                comment
            );
        } else {
            panic!("Entry 2 should be Comment");
        }

        // Entry 3: "café = 42"
        if let ast::Entry::Assignment(ass) = &script.entries[3] {
            let key = ass.key_text(&script.source);
            assert_eq!(key, "café");
        } else {
            panic!("Entry 3 should be Assignment");
        }

        // Entry 4: 'name = "café ｡"' — quoted string with special chars
        if let ast::Entry::Assignment(ass) = &script.entries[4] {
            let key = ass.key_text(&script.source);
            assert_eq!(key, "name");
            assert!(matches!(ass.value.value, ast::Value::QuotedString(_)));
        } else {
            panic!("Entry 4 should be Assignment");
        }
    }

    #[test]
    fn test_multibyte_bom_stripping() {
        // BOM + multi-byte characters: ensure offsets align after BOM stripping
        let input = "\u{feff}äöü_ñ = value\nkey = café";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "Parse errors: {:?}", errors);
        assert!(
            !script.source.contains('\u{feff}'),
            "BOM should be stripped from source"
        );

        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            let key = ass.key_text(&script.source);
            assert_eq!(key, "äöü_ñ", "First key after BOM, got {:?}", key);
        } else {
            panic!("Entry 0 should be Assignment");
        }
    }

    #[test]
    fn test_error_recovery_multibyte_offsets() {
        // Regression test: error recovery after `Span::new(subslice)` would reset
        // location_offset to 0, making subsequent ByteSpan offsets relative to the
        // subslice instead of the full source.  With multi-byte characters in the
        // file, this causes &source[bad_start..] to land inside a multi-byte char.
        //
        // The line "~~~~" causes a parse error (~ is not a valid identifier char),
        // triggering error recovery.  The following lines have multi-byte chars.
        let input = "äöü = first\n~~~~\ncafé = third\n# naïve note\nkey = last";
        let (script, errors) = parse_script(input);
        // We expect some errors from the bad line, but the rest should parse
        assert!(!errors.is_empty(), "Should have parse errors from bad line");

        // Entry 0: "äöü = first" — parsed BEFORE recovery, always correct
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert_eq!(ass.key_text(&script.source), "äöü");
            assert_eq!(ass.value.value.as_str(&script.source), Some("first"));
        } else {
            panic!("Entry 0 should be Assignment");
        }

        // After recovery, remaining entries should still resolve correctly.
        // Find "key = last"
        let last_entry = script.entries.iter().find(
            |e| matches!(e, ast::Entry::Assignment(ass) if ass.key_text(&script.source) == "key"),
        );
        assert!(last_entry.is_some(), "Should have found 'key = last'");
        if let Some(ast::Entry::Assignment(ass)) = last_entry {
            assert_eq!(ass.value.value.as_str(&script.source), Some("last"));
        }

        // Comment "# naïve note" should also resolve correctly
        let comment_entry = script.entries.iter().find(|e| {
            matches!(e, ast::Entry::Comment(bs, _) if bs.resolve(&script.source) == " naïve note")
        });
        assert!(comment_entry.is_some(), "Should have found comment");

        // Entry "café = third" should resolve correctly
        let cafe_entry = script.entries.iter().find(
            |e| matches!(e, ast::Entry::Assignment(ass) if ass.key_text(&script.source) == "café"),
        );
        assert!(cafe_entry.is_some(), "Should have found 'café = third'");
        if let Some(ast::Entry::Assignment(ass)) = cafe_entry {
            assert_eq!(ass.value.value.as_str(&script.source), Some("third"));
        }
    }

    #[test]
    fn test_find_resync_point_stray_close_brace() {
        // A solitary stray `}` at top level should be consumed as a resync point.
        let input = Span::new("}");
        assert_eq!(find_resync_point(input, 0), Some(1));
    }

    #[test]
    fn test_find_resync_point_no_resync() {
        // No `}` at all, no resync possible.
        let input = Span::new("garbage content without braces");
        assert_eq!(find_resync_point(input, 0), None);
    }

    #[test]
    fn test_find_resync_point_balanced_braces_skipped() {
        // Balanced `{ ... }` before a stray `}` — the balaced pair should be
        // tracked internally, and only the final stray `}` triggers resync.
        let input = Span::new("{ balanced }}");
        // bytes: { =1, space=1, balanced=8, space=1, }=1, }=1 → resync at byte 13
        assert_eq!(find_resync_point(input, 0), Some(13));
    }

    #[test]
    fn test_find_resync_point_nested_braces() {
        // Nested braces properly counted, only outermost stray `}` triggers resync.
        let input = Span::new("{ { { } } }}");
        // depths: {→1, {→2, {→3, }→2, }→1, }→0, }→-1 → resync at byte 12
        assert_eq!(find_resync_point(input, 0), Some(12));
    }

    #[test]
    fn test_find_resync_point_start_depth_neg_one() {
        // With start_depth=-1 (caller owes one `}`): first `}` making depth < -1
        // triggers resync.
        let input = Span::new("stuff { inner } stuff }");
        // start_depth=-1, {→0, }→-1 (keep going), }→-2 (< -1) → resync at byte 23
        assert_eq!(find_resync_point(input, -1), Some(23));
    }

    #[test]
    fn test_find_resync_point_skips_comments() {
        // Comments containing braces should not affect depth tracking.
        let input = Span::new("# this has a { and a } in it\n}");
        let result = find_resync_point(input, 0);
        assert!(result.is_some(), "Should find resync after comment");
        // Comment "# this has a { and a } in it\n}" = 30 bytes total, resync after '}'
        assert_eq!(
            result,
            Some(30),
            "Should consume comment + newline + stray brace"
        );
    }

    #[test]
    fn test_find_resync_point_skips_quoted_strings() {
        // Quoted strings containing braces should not affect depth tracking.
        let input = Span::new("\"quote with { braces }\" }");
        let result = find_resync_point(input, 0);
        assert!(result.is_some(), "Should find resync after quoted string");
        assert_eq!(result, Some(25));
    }

    #[test]
    fn test_find_resync_point_skips_quoted_with_escapes() {
        // Escaped quotes inside string should not break the string skip.
        let input = Span::new("\"escaped \\\" quote\" }");
        let result = find_resync_point(input, 0);
        assert!(result.is_some(), "Should find resync after escaped quote");
    }

    #[test]
    fn test_error_recovery_stray_close_brace() {
        // Stray `}` at top level after valid content — resync handles silently.
        let input = "key = value\n}";
        let (script, errors) = parse_script(input);
        assert_eq!(script.entries.len(), 1, "Should have one entry");
        assert_eq!(errors.len(), 1, "HOM6001 for stray brace");
        assert!(
            errors[0].0.contains("HOM6001"),
            "Should be HOM6001 not error"
        );
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert_eq!(ass.key_text(&script.source), "key");
        }
    }

    #[test]
    fn test_error_recovery_content_after_stray_brace() {
        // Stray `}` at top level, then valid content — resync handles silently.
        let input = "first = one\n}\nsecond = two";
        let (script, errors) = parse_script(input);
        assert_eq!(
            script.entries.len(),
            2,
            "Should have two entries, got {:?}",
            script
                .entries
                .iter()
                .map(|e| format!("{:?}", e))
                .collect::<Vec<_>>()
        );
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert_eq!(ass.key_text(&script.source), "first");
            assert_eq!(ass.value.value.as_str(&script.source), Some("one"));
        }
        if let ast::Entry::Assignment(ass) = &script.entries[1] {
            assert_eq!(ass.key_text(&script.source), "second");
            assert_eq!(ass.value.value.as_str(&script.source), Some("two"));
        }
        assert_eq!(errors.len(), 1, "HOM6001 for stray brace");
        assert!(errors[0].0.contains("HOM6001"));
    }
    #[test]
    fn test_error_recovery_balanced_braces_then_stray() {
        // Anonymous block { ... } followed by stray }, then valid content.
        // Use a quoted value to force assignment completion so `{ ... }` is
        // not consumed as part of a TaggedBlock.
        let input = "first = \"value\"\n{ inner = val }\n}\nsecond = two";
        let (script, errors) = parse_script(input);
        // first = "value" (assignment), { inner = val } (anonymous block),
        // stray } consumed silently, second = two (assignment)
        assert_eq!(
            script.entries.len(),
            3,
            "Should have three entries: assignment, block, assignment, got {:?}",
            script
                .entries
                .iter()
                .map(|e| format!("{:?}", e))
                .collect::<Vec<_>>()
        );
        assert_eq!(errors.len(), 1, "HOM6001 for stray brace");
        assert!(errors[0].0.contains("HOM6001"));
    }

    #[test]
    fn test_error_recovery_garbage_no_braces() {
        // Garbage without braces falls through to line-skip.
        let input = "first = one\n~~~~\nsecond = two";
        let (script, errors) = parse_script(input);
        assert_eq!(script.entries.len(), 2);
        assert!(!errors.is_empty(), "Should report parse error for garbage");
        let last = script
            .entries
            .iter()
            .find(|e| matches!(e, ast::Entry::Assignment(ass) if ass.key_text(&script.source) == "second"));
        assert!(last.is_some(), "Should have 'second' entry");
    }

    #[test]
    fn test_error_recovery_comment_with_braces() {
        // Braces inside comments should not confuse the depth tracking.
        let input = "key = val\n# stray } in comment\nsecond = two";
        let (script, errors) = parse_script(input);
        assert_eq!(
            script.entries.len(),
            3,
            "Should have 3 entries: assignment, comment, assignment"
        );
        assert!(
            errors.is_empty(),
            "Braces inside comments should not trigger parse errors"
        );
    }

    #[test]
    fn test_error_recovery_multiple_stray_braces() {
        // Multiple stray braces consumed one by one, then valid content.
        let input = "first = one\n}\n}\nsecond = two";
        let (script, errors) = parse_script(input);
        assert_eq!(
            script.entries.len(),
            2,
            "Should have two entries (stray braces consumed)"
        );
        assert_eq!(errors.len(), 2, "Two HOM6001 for two stray braces");
        assert!(errors[0].0.contains("HOM6001"));
        assert!(errors[1].0.contains("HOM6001"));
    }

    #[test]
    fn test_stray_brace_at_eof_vanilla_pattern() {
        // Empirically verified: Clausewitz silently ignores an extra `}`
        // at end of file (e.g. TSR_lingguang_incident_joint_branch.txt).
        // Properly closed block followed by a stray `}` at EOF.
        let input = "valid_block = {\n    inner = val\n}\n}\n";
        let (script, errors) = parse_script(input);
        assert_eq!(
            script.entries.len(),
            1,
            "Should have one entry (stray brace consumed)"
        );
        assert_eq!(errors.len(), 1, "HOM6001 for stray brace");
        assert!(errors[0].0.contains("HOM6001"));
        assert!(!script.closed_by_eof, "Block was properly closed");
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            assert_eq!(ass.key_text(&script.source), "valid_block");
        }
    }

    #[test]
    fn test_stray_brace_nested_then_eof() {
        // Properly nested blocks, then stray `}` at EOF.
        // Pattern: { ... } } with one extra `}`.
        let input = "outer = {\n    middle = {\n        inner = val\n    }\n}\n}\n";
        let (script, errors) = parse_script(input);
        assert_eq!(script.entries.len(), 1, "Should have one entry");
        assert_eq!(errors.len(), 1, "HOM6001 for stray brace");
        assert!(errors[0].0.contains("HOM6001"));
        assert!(!script.closed_by_eof);
    }

    #[test]
    fn test_error_recovery_line_skip_fallback() {
        // Non-brace garbage falls through to line-skip correctly.
        // Use non-boolean values to avoid boolean parsing.
        let input = "valid = yes\n~~~\nstill_valid = working";
        let (script, errors) = parse_script(input);
        assert_eq!(script.entries.len(), 2);
        assert!(!errors.is_empty(), "Should report parse error for garbage");
        if let ast::Entry::Assignment(ass) = &script.entries[1] {
            assert_eq!(ass.key_text(&script.source), "still_valid");
            assert_eq!(ass.value.value.as_str(&script.source), Some("working"));
        }
    }

    #[test]
    fn test_error_recovery_missing_block_close() {
        // A block with a missing closing brace at EOF — error reported,
        // no crash. Entries parsed inside the block are dropped rather
        // than corrupting the AST (parse_block never returned Ok).
        let input = "outer = {\n    inner = val\n    missing_brace = yes\n";
        let (script, errors) = parse_script(input);
        assert_eq!(errors.len(), 1, "HOM6000 for unclosed block at EOF");
        assert!(errors[0].0.contains("HOM6000"));
        assert!(script.closed_by_eof);
        assert_eq!(script.entries.len(), 1, "Block entries properly nested");
    }

    #[test]
    fn test_comma_separated_list() {
        // HOI4 allows commas as entry separators inside blocks, e.g.
        // `traits = { trait_cautious, inflexible_strategist }`.
        // The comma should be treated like whitespace — skipped before entries.
        let input = "traits = { trait_cautious, inflexible_strategist }";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "Comma-separated list: {:?}", errors);
        assert_eq!(script.entries.len(), 1, "Should have one assignment");
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            let key = ass.key_text(&script.source);
            assert_eq!(key, "traits");
            if let ast::Value::Block(entries) = &ass.value.value {
                assert_eq!(entries.len(), 2, "Block should have 2 entries");
                // First entry: "trait_cautious" as a value
                if let ast::Entry::Value(v) = &entries[0] {
                    assert_eq!(v.value.as_str(&script.source), Some("trait_cautious"));
                } else {
                    panic!("First entry should be a Value");
                }
                // Second entry: "inflexible_strategist" as a value
                if let ast::Entry::Value(v) = &entries[1] {
                    assert_eq!(
                        v.value.as_str(&script.source),
                        Some("inflexible_strategist")
                    );
                } else {
                    panic!("Second entry should be a Value");
                }
            } else {
                panic!("Value should be a Block");
            }
        } else {
            panic!("Should be an Assignment");
        }
    }

    #[test]
    fn test_comma_separated_list_in_assignment() {
        // Comma-separated list inside a larger assignment block
        let input = "character = {\n    traits = { cautious, aggressive }\n    skill = 3\n}";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "Comma list in block: {:?}", errors);
        assert_eq!(script.entries.len(), 1);
    }

    #[test]
    fn test_space_separated_list_still_works() {
        // Traditional space-separated lists should still work
        let input = "traits = { brave determined }";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "Space-separated list: {:?}", errors);
        assert_eq!(script.entries.len(), 1);
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            if let ast::Value::Block(entries) = &ass.value.value {
                assert_eq!(entries.len(), 2, "Block should have 2 entries");
            }
        }
    }

    #[test]
    fn test_comma_list_without_trailing_comma() {
        // Standard pattern: no trailing comma before closing brace
        let input = "targets = { a, b, c }";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "Multi-value comma list: {:?}", errors);
        assert_eq!(script.entries.len(), 1);
        if let ast::Entry::Assignment(ass) = &script.entries[0] {
            if let ast::Value::Block(entries) = &ass.value.value {
                assert_eq!(entries.len(), 3, "Block should have 3 entries");
            }
        }
    }

    // ── Implicit EOF bracket closure tests ────────────────────────────────
    // Parser matches engine: HOM6000 INFO for eof-close, HOM001 for breaks.

    #[test]
    fn test_implicit_close_single_block_at_eof() {
        let input = "test_block = {\n    key = value\n    inner = {\n        stuff = yes\n    }\n    # no trailing }\n";
        let (script, errors) = parse_script(input);
        assert_eq!(errors.len(), 1, "HOM6000 for EOF close");
        assert!(errors[0].0.contains("HOM6000"));
        assert!(script.closed_by_eof);
        assert_eq!(script.entries.len(), 1);
    }

    #[test]
    fn test_implicit_close_nested_blocks_at_eof() {
        let input = "outer = {\n    mid = {\n        inner = {\n            core = {\n                value = 42\n                # 4 levels unclosed at EOF\n";
        let (script, errors) = parse_script(input);
        assert_eq!(errors.len(), 1, "HOM6000 for nested EOF close");
        assert!(errors[0].0.contains("HOM6000"));
        assert!(script.closed_by_eof);
        assert_eq!(script.entries.len(), 1);
    }

    #[test]
    fn test_implicit_close_multi_block_last_unclosed() {
        let input =
            "first_block = {\n    a = 1\n}\n\nsecond_block = {\n    b = 2\n    # no trailing }\n";
        let (script, errors) = parse_script(input);
        assert_eq!(errors.len(), 1, "HOM6000 for multi-block EOF close");
        assert!(errors[0].0.contains("HOM6000"));
        assert!(script.closed_by_eof);
        assert_eq!(script.entries.len(), 2);
    }

    #[test]
    fn test_implicit_close_properly_closed_still_works() {
        let input = "good_block = {\n    x = 10\n    y = 20\n}\n";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty());
        assert!(!script.closed_by_eof);
        assert_eq!(script.entries.len(), 1);
    }

    #[test]
    fn test_implicit_close_decision_category_pattern() {
        let input = "debug_decisions = {\n    test_decision = {\n        priority = 999\n        allowed = {\n            tag = GER\n        }\n    }\n    # no trailing }\n";
        let (script, errors) = parse_script(input);
        assert_eq!(errors.len(), 1, "HOM6000 for decision EOF close");
        assert!(errors[0].0.contains("HOM6000"));
        assert!(script.closed_by_eof);
        assert_eq!(script.entries.len(), 1);
    }

    #[test]
    fn test_implicit_close_non_ascii_comment_at_eof() {
        // The implicit-close advance is a BYTE offset computed with `len()`,
        // while nom's `take(n)` counts chars for `&str`. A multi-byte
        // character anywhere in the trailing comments made the consumption
        // fail, so the block parse failed and cascaded into HOM001 on the
        // assignments above it.
        let input = "test_block = {\n    key = value\n    # divisão de montanha\n";
        let (script, errors) = parse_script(input);
        assert_eq!(errors.len(), 1, "only HOM6000 expected, got {errors:?}");
        assert!(errors[0].0.contains("HOM6000"));
        assert!(script.closed_by_eof);
        assert_eq!(script.entries.len(), 1);
    }

    #[test]
    fn test_implicit_close_structural_break_with_non_ascii_comment_still_errors() {
        // Transparency control: a real structural break after the gap must
        // still be reported, multi-byte comment or not.
        let input = "test_block = {\n    key = value\n    # divisão\n    )\n";
        let (_script, errors) = parse_script(input);
        assert!(
            errors
                .iter()
                .any(|(msg, _)| msg.starts_with("Parsing error")),
            "structural break must still report a parse error, got {errors:?}"
        );
    }

    #[test]
    fn test_stray_brace_recovery_non_ascii_in_skipped_region() {
        // Brace-resync advances past `= "Legião ããã" }` by a byte offset that
        // is larger than the skipped region's char count. The stray `}` must
        // be consumed exactly once and parsing must resume at `next = 1`.
        let input = "= \"Legião ããã\" }\nnext = 1\n";
        let (script, errors) = parse_script(input);
        assert!(
            !errors
                .iter()
                .any(|(msg, _)| msg.starts_with("Parsing error")),
            "stray-brace resync must stay silent, got {errors:?}"
        );
        assert!(errors.iter().any(|(msg, _)| msg.contains("HOM6001")));
        assert!(
            script.entries.iter().any(|e| matches!(
                e,
                ast::Entry::Assignment(a) if a.key_text(&script.source) == "next"
            )),
            "entry after the stray brace must survive, got {errors:?}"
        );
    }

    #[test]
    fn test_line_skip_recovery_non_ascii_bad_line_keeps_next_entry() {
        // No braces in the file, so the resync pass is skipped and the bad
        // line is dropped by the line-skip fallback, whose offset is a byte
        // index as well. `next = 1` must survive intact.
        let input = "= \"Legião ããã\"\nnext = 1\n";
        let (script, errors) = parse_script(input);
        assert_eq!(
            errors.len(),
            1,
            "one parse error for the bad line: {errors:?}"
        );
        assert!(errors[0].0.starts_with("Parsing error"));
        assert!(
            script.entries.iter().any(|e| matches!(
                e,
                ast::Entry::Assignment(a) if a.key_text(&script.source) == "next"
            )),
            "entry after the bad line must survive, got {errors:?}"
        );
    }

    #[test]
    fn test_struct_break_no_false_positive_inline_blocks() {
        // Inline blocks: `limit = { NOT = { ... } }` — two `{`s on one line
        // at the same indent. Must NOT trigger a structural break false positive.
        let input = "block = {\n    IF = {\n        limit = { NOT = { has_rule = test } }\n        has_government = FROM\n    }\n}";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "No false HOM001 for inline blocks");
        assert!(!script.closed_by_eof);
    }

    #[test]
    fn test_struct_break_multiple_inline_blocks() {
        // Deeper nesting with multiple inline blocks on same line
        let input = "block = {\n    IF = {\n        limit = { NOT = { OR = { a = b c = d } } }\n        x = y\n    }\n}";
        let (script, errors) = parse_script(input);
        assert!(
            errors.is_empty(),
            "No false HOM001 for nested inline blocks"
        );
        assert!(!script.closed_by_eof);
    }

    #[test]
    fn test_struct_break_real_file_pattern() {
        // Pattern matching the joining_rules.txt file that triggered the false positive
        let input = "rule = {\n    trigger = {\n        has_government = A\n        IF = {\n            limit = { NOT = { has_rule = can_join } }\n            has_government = FROM\n        }\n    }\n}";
        let (script, errors) = parse_script(input);
        assert!(errors.is_empty(), "No false HOM001 for real file pattern");
        assert!(!script.closed_by_eof);
    }
}

// ---------------------------------------------------------------------------
// !SECTION
// ---------------------------------------------------------------------------

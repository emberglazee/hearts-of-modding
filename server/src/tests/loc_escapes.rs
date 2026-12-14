#[cfg(test)]
mod tests {
    use crate::parser::loc_parser;

    fn value_of(content: &str, key: &str) -> Option<String> {
        let (map, _, _) = loc_parser::parse_loc_file(content, "test.yml");
        map.values()
            .find(|e| &*e.key == key)
            .map(|e| e.value.clone())
    }

    /// `\\"` is a literal backslash followed by the closing quote. The parser
    /// used to treat it as an escaped quote and swallowed the newline and the
    /// next entry's key into this value.
    #[test]
    fn literal_backslash_before_terminator_does_not_swallow_the_next_entry() {
        let content = r#"l_english:
 a:0 "ends with \\"
 b:0 "plain text"
"#;
        assert_eq!(value_of(content, "a").as_deref(), Some(r"ends with \\"));
        assert_eq!(value_of(content, "b").as_deref(), Some("plain text"));
    }

    /// An odd run before the quote is an escaped quote: the string continues.
    /// The stored value keeps the escape verbatim (rendering unescapes it).
    #[test]
    fn escaped_quote_still_continues_the_value() {
        let content = r#"l_english:
 a:0 "before \" after"
"#;
        assert_eq!(
            value_of(content, "a").as_deref(),
            Some(r#"before \" after"#)
        );
    }

    /// The quote validator uses the same parity rule, so a quote after `\\`
    /// counts as a terminator and the trailing quote is reported as internal.
    #[test]
    fn unescaped_quote_after_literal_backslash_is_reported() {
        let content = r#"l_english:
 a:0 "foo\\" bar"
"#;
        let diags = loc_parser::validate_unescaped_quotes_in_file(content);
        assert!(
            diags
                .iter()
                .any(|d| d.code.as_deref() == Some("unescaped_quote")),
            "expected unescaped_quote, got {diags:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::parser::loc_parser;

    /// The header fast-forward consumes each skipped line by a byte offset
    /// (`line_end + 1`), which used to be fed to nom's char-counted `take`:
    /// a leading comment line with non-ASCII text made the advance overshoot
    /// past the `l_english:` header, so the file parsed to an empty map.
    #[test]
    fn header_after_non_ascii_comment_line_is_found() {
        let content = "# комментарий на кириллице\nl_english:\n key:0 \"value\"\n";
        let (map, diagnostics, language) =
            loc_parser::parse_loc_file(content, "test_l_english.yml");
        assert!(
            language.is_some(),
            "header must be found, got diagnostics: {diagnostics:?}"
        );
        assert!(
            map.values().any(|e| &*e.key == "key"),
            "entry after the header must be parsed, got diagnostics: {diagnostics:?}"
        );
    }
}

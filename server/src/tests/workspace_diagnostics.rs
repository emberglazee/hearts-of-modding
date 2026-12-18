#[cfg(test)]
mod tests {
    use crate::backend::cleared_problem_uris;
    use std::collections::HashSet;

    fn set(uris: &[&str]) -> HashSet<String> {
        uris.iter().map(|u| u.to_string()).collect()
    }

    #[test]
    fn test_fixed_file_is_cleared() {
        // Flagged by the last scan, clean now (e.g. fixed via git checkout).
        let previous = set(&["file:///a.txt", "file:///b.txt"]);
        let current = set(&["file:///b.txt"]);
        let cleared = cleared_problem_uris(&previous, &current);
        assert_eq!(cleared, vec!["file:///a.txt".to_string()]);
    }

    #[test]
    fn test_still_broken_file_is_untouched() {
        let previous = set(&["file:///a.txt", "file:///b.txt"]);
        let current = set(&["file:///a.txt", "file:///b.txt"]);
        assert!(cleared_problem_uris(&previous, &current).is_empty());
    }

    #[test]
    fn test_deleted_file_is_cleared() {
        // Vanished from the scan entirely (deleted/unreadable) — must still
        // get `[]`, otherwise its Problems entries stick forever.
        let previous = set(&["file:///gone.txt", "file:///b.txt"]);
        let current = set(&["file:///b.txt"]);
        let cleared = cleared_problem_uris(&previous, &current);
        assert_eq!(cleared, vec!["file:///gone.txt".to_string()]);
    }

    #[test]
    fn test_new_problem_is_not_cleared() {
        // Only in the current set — needs its diagnostics published, never `[]`.
        let previous = set(&["file:///b.txt"]);
        let current = set(&["file:///b.txt", "file:///new.txt"]);
        assert!(cleared_problem_uris(&previous, &current).is_empty());
    }

    #[test]
    fn test_orphaned_detection() {
        // The ghost contract: a URI that nothing can ever publish for again
        // (deleted file, closed untitled buffer) must read as orphaned so the
        // close/delete handlers release its Problems-panel entry. URIs with a
        // live backing (file on disk) or an unknown scheme (remote FS, where a
        // local existence check means nothing) must NOT.
        use std::str::FromStr;
        use tower_lsp_server::ls_types::Uri;

        let gone: Uri = "file:///nonexistent/hom_orphan_probe_9f3a.txt"
            .parse()
            .unwrap();
        assert!(
            crate::lsp::diagnostics_service::DiagnosticsService::orphaned(&gone),
            "deleted file must read orphaned"
        );

        let untitled: Uri = "untitled:Untitled-1".parse().unwrap();
        assert!(
            crate::lsp::diagnostics_service::DiagnosticsService::orphaned(&untitled),
            "untitled must read orphaned"
        );

        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let existing = Uri::from_file_path(&manifest).unwrap();
        assert!(
            !crate::lsp::diagnostics_service::DiagnosticsService::orphaned(&existing),
            "file that exists on disk must keep its entries"
        );

        let remote = Uri::from_str("https://example.com/x.txt").unwrap();
        assert!(
            !crate::lsp::diagnostics_service::DiagnosticsService::orphaned(&remote),
            "unknown schemes must be left alone, not guessed at"
        );
    }
}

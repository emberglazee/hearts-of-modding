use std::path::{Path, PathBuf};

/// Known files that are never valid HOI4 script (internal Paradox data).
/// These files are skipped by both the scanners and the document validator.
const KNOWN_IGNORED_FILES: &[&str] = &[
    "buildings_nudger_markers.txt",
    "unit_nudger_markers.txt",
    "console_history.txt",
    "fake.txt",
    "fake2.txt",
    "fakegfx.txt",
    "fakegfx2.txt",
    "licenses.txt",
];

pub(crate) fn relative_path_label(path: &Path, roots: &[PathBuf]) -> String {
    for root in roots.iter().rev() {
        if let Ok(rel) = path.strip_prefix(root) {
            return rel.to_string_lossy().replace('\\', "/");
        }
    }
    // Scanner paths usually share the canonical roots, but a symlinked
    // workspace can spell the same file differently; try once canonicalized
    // before giving up on the path and falling back to the file name.
    if let Ok(canonical) = path.canonicalize() {
        for root in roots.iter().rev() {
            if let Ok(rel) = canonical.strip_prefix(root) {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Check whether a file path matches known-ignored patterns that should never
/// be parsed as HOI4 script.
///
/// Two categories:
/// 1. Filename-based: specific files known to be internal Paradox data
///    (e.g. `buildings_nudger_markers.txt`, `console_history.txt`).
/// 2. Directory-based: entire subtrees that are never valid script
///    (e.g. `gfx/fonts/` — font credits with `.txt` extension, not script).
///
/// The `gfx/fonts/` check uses a path-segment-aware comparison rather than a
/// simple substring to avoid false matches on paths like `my_gfx/fonts_stuff`.
pub fn is_known_ignored_file(path: &Path) -> bool {
    let path_str = path.to_string_lossy();
    let path_lower = path_str.to_ascii_lowercase();

    // 1. Filename-based check
    if let Some(filename) = path.file_name().and_then(|n| n.to_str()) {
        if KNOWN_IGNORED_FILES.contains(&filename) {
            return true;
        }
    }

    // 2. Directory-based check: gfx/fonts/ subtrees — only .txt files there
    //    are font credits, not HOI4 script. .dds and .fnt files are binary
    //    and already harmless, but scope the exclusion precisely.
    //    Check with both forward and backslash normalisation.
    let is_txt = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    if is_txt {
        let normalized = path_lower.replace('\\', "/");
        if normalized.contains("/gfx/fonts/") || normalized.ends_with("/gfx/fonts") {
            return true;
        }
    }

    false
}

/// Identity of a directory, used to stop a recursive walk from following the
/// same directory twice through a symlink cycle.
///
/// Unix uses `(device, inode)`: a symlink cycle necessarily revisits a
/// directory, so the second visit is detectable no matter how the path was
/// spelled. (Real example: a Wine bottle's `dosdevices/z:` points at `/`, and
/// `/sys` is full of symlink cycles such as
/// `module/uvc/holders/uvcvideo/drivers/usb:uvcvideo/module/...`, so the path
/// grows without bound and never reaches a directory that hasn't been seen.)
/// Other platforms fall back to the canonicalized path — same guarantee, more
/// syscalls.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum DirIdentity {
    #[cfg(unix)]
    Inode(u64, u64),
    #[cfg(not(unix))]
    RealPath(std::path::PathBuf),
}

fn dir_identity(path: &Path) -> Option<DirIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path)
            .ok()
            .map(|meta| DirIdentity::Inode(meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        std::fs::canonicalize(path).ok().map(DirIdentity::RealPath)
    }
}

/// Cycle guard for directory walks. `visit` returns `false` for a directory
/// that was already walked, which is what terminates a walk that would
/// otherwise follow a symlink cycle forever.
///
/// Symlinked directories that do *not* cycle are still traversed — mods rely on
/// that (e.g. a `map` directory linked at the game install).
#[derive(Default)]
pub(crate) struct WalkedDirs {
    seen: std::collections::HashSet<DirIdentity>,
}

impl WalkedDirs {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record `path`. Returns `false` when this directory was already walked.
    pub(crate) fn visit(&mut self, path: &Path) -> bool {
        match dir_identity(path) {
            Some(identity) => self.seen.insert(identity),
            // No identity (unreadable, or deleted mid-walk): let the caller
            // continue — the `read_dir` that follows fails harmlessly.
            None => true,
        }
    }
}

/// Recursively walk a directory, collecting files whose extension matches
/// one of `extensions` and for which `ignore_filter` returns `false`.
/// If `skip_git` is `true`, `.git` directories are not descended into.
pub fn collect_files<F>(
    root: &Path,
    extensions: &[&str],
    ignore_filter: F,
    skip_git: bool,
) -> Vec<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    let mut matching_files = Vec::new();
    let mut dirs_to_check = vec![root.to_path_buf()];
    let mut walked = WalkedDirs::new();

    while let Some(current_dir) = dirs_to_check.pop() {
        if ignore_filter(&current_dir) || !walked.visit(&current_dir) {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(&current_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if !skip_git || path.file_name().is_none_or(|n| n != ".git") {
                        dirs_to_check.push(path);
                    }
                } else if let Some(ext) = path.extension() {
                    if extensions.contains(&ext.to_string_lossy().as_ref()) {
                        if !ignore_filter(&path) {
                            matching_files.push(path);
                        }
                    }
                }
            }
        }
    }

    matching_files
}

/// Recursively walk a directory, calling `processor` for each file whose extension
/// matches one in `extensions` and for which `ignore_filter` returns `false`.
/// Directories for which `ignore_filter` returns `true` are also skipped entirely.
/// This is the consolidated traversal helper that scanners should use instead of
/// duplicating the `fs::read_dir` + stack pattern.
pub fn walk_and_parse_files<F, P>(
    dir_path: &Path,
    extensions: &[&str],
    ignore_filter: &F,
    mut processor: P,
) where
    F: Fn(&Path) -> bool,
    P: FnMut(&Path, String),
{
    if !dir_path.exists() || ignore_filter(dir_path) {
        return;
    }

    let mut dirs_to_check = vec![dir_path.to_path_buf()];
    let mut walked = WalkedDirs::new();
    while let Some(current_dir) = dirs_to_check.pop() {
        if !walked.visit(&current_dir) {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(&current_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if !ignore_filter(&path) {
                        dirs_to_check.push(path);
                    }
                } else if let Some(ext) = path.extension() {
                    if extensions.contains(&ext.to_string_lossy().as_ref()) {
                        if ignore_filter(&path) {
                            continue;
                        }
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            processor(&path, content);
                        }
                    }
                }
            }
        }
    }
}

/// Parse a pre-determined list of winning files (from FileOverlay) without
/// walking a directory. Each file is read and passed to the processor only
/// if it passes the ignore filter.
///
/// This is the file-level-overlay counterpart to `walk_and_parse_files` —
/// instead of discovering files by walking a directory, the caller provides
/// the exact list of files to process (the ones that "won" the overlay).
pub fn parse_winning_files<F, P>(files: &[PathBuf], ignore_filter: &F, mut processor: P)
where
    F: Fn(&Path) -> bool,
    P: FnMut(&Path, String),
{
    for path in files {
        if ignore_filter(path) {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(path) {
            processor(path, content);
        }
    }
}

/// Escape only the regex metacharacters that commonly appear literally in filenames:
/// `(`, `)`, `[`, `]`, `{`, `}`. Unlike `regex::escape()`, this leaves `.*+?^$|\\`
/// untouched so existing regex patterns like `./directory/*` or `.*\.txt$` keep working.
pub fn escape_filename_chars(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '(' | ')' | '[' | ']' | '{' | '}' => {
                result.push('\\');
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result
}

/// Check whether a path matches any of the provided ignore regex patterns,
/// or is a known-ignored file (internal Paradox data, gfx/fonts credits, etc.).
pub fn is_path_ignored(path: &Path, ignored: &[regex::Regex]) -> bool {
    if is_known_ignored_file(path) {
        return true;
    }
    let path_str = path.to_string_lossy();
    ignored.iter().any(|re| re.is_match(&path_str))
}

/// Fuzzy match for symbol search.
/// Returns true if `query` is empty, is a substring of `target`,
/// or all characters in `query` appear in order in `target` (case-insensitive).
pub fn fuzzy_match(query_lowercase: &str, target: &str) -> bool {
    if query_lowercase.is_empty() {
        return true;
    }

    // 1. Case-insensitive substring check without allocating target_lower
    if target.len() >= query_lowercase.len() {
        let found = target
            .as_bytes()
            .windows(query_lowercase.len())
            .any(|window| window.eq_ignore_ascii_case(query_lowercase.as_bytes()));
        if found {
            return true;
        }
    }

    // 2. Case-insensitive char-by-char subsequence check without allocating
    let mut query_chars = query_lowercase.chars();
    let mut current_query_char = query_chars.next();

    for target_char in target.chars() {
        if let Some(qc) = current_query_char {
            if target_char.to_ascii_lowercase() == qc {
                current_query_char = query_chars.next();
            }
        } else {
            return true;
        }
    }

    current_query_char.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hom_fs_util_{}_{}_{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A symlink cycle must terminate the walk. Real case: the server was
    /// spawned with `$HOME` as its CWD, `collect_files(".")` therefore walked
    /// the home directory, a Wine bottle's `dosdevices/z: -> /` symlink was
    /// followed, and `/sys`'s own symlink cycles grew the path forever.
    #[cfg(unix)]
    #[test]
    fn collect_files_terminates_on_symlink_cycle() {
        use std::os::unix::fs::symlink;

        let root = temp_dir("cycle");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("real.txt"), "").unwrap();
        // sub/loop -> sub: a directory that contains itself
        symlink(&sub, sub.join("loop")).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let walk_root = root.clone();
        std::thread::spawn(move || {
            let files = collect_files(&walk_root, &["txt"], |_| false, false);
            let _ = tx.send(files.len());
        });
        let count = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("collect_files did not terminate on a symlink cycle");
        assert_eq!(count, 1, "the file in the cycling tree is collected once");

        std::fs::remove_dir_all(&root).ok();
    }

    /// Cycle protection must not turn into "never follow symlinks": mods link
    /// directories (e.g. `map` at the game install) and those must be walked.
    #[cfg(unix)]
    #[test]
    fn collect_files_still_follows_a_symlinked_directory() {
        use std::os::unix::fs::symlink;

        let root = temp_dir("link");
        let outside = temp_dir("outside");
        std::fs::write(outside.join("shared.txt"), "").unwrap();
        symlink(&outside, root.join("linked")).unwrap();

        let files = collect_files(&root, &["txt"], |_| false, false);
        assert_eq!(
            files.len(),
            1,
            "a symlinked directory is still traversed: {files:?}"
        );

        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&outside).ok();
    }

    #[test]
    fn test_fuzzy_match() {
        assert!(fuzzy_match("", "anything"));
        assert!(fuzzy_match("test", "test"));
        assert!(fuzzy_match("test", "my_test_event"));
        assert!(fuzzy_match("mte", "my_test_event"));
        assert!(!fuzzy_match("xyz", "my_test_event"));
    }

    #[test]
    fn test_fuzzy_match_case_insensitive() {
        assert!(fuzzy_match("test", "TEST"));
        assert!(fuzzy_match("test", "MyTestEvent"));
    }

    #[test]
    fn test_is_path_ignored_with_parentheses() {
        // Patterns come from config, pre-processed via escape_filename_chars()
        // e.g., user writes "event (copy)" → compiled as "event \(copy\)"
        let escaped_pattern = regex::Regex::new(r"event \(copy\)").unwrap();
        let escaped_patterns = vec![escaped_pattern];

        // Path with literal parentheses should be ignored
        let path_with_parens = std::path::Path::new("/mod/events/event (copy).txt");
        assert!(
            is_path_ignored(path_with_parens, &escaped_patterns),
            "escaped pattern should match path with literal parentheses"
        );

        // Path without parentheses should NOT be matched
        let path_without_parens = std::path::Path::new("/mod/events/event copy.txt");
        assert!(
            !is_path_ignored(path_without_parens, &escaped_patterns),
            "escaped pattern should NOT match path without parentheses"
        );

        // Verify old behavior (unescaped) would FAIL with parens
        let unescaped_pattern = regex::Regex::new(r"event (copy)").unwrap();
        let unescaped_patterns = vec![unescaped_pattern];
        assert!(
            !is_path_ignored(path_with_parens, &unescaped_patterns),
            "unescaped regex treats ( ) as group metacharacters, missing literal parens"
        );
        // But unescaped matches path without parens
        assert!(
            is_path_ignored(path_without_parens, &unescaped_patterns),
            "unescaped regex matches path without literal parens"
        );
    }

    #[test]
    fn test_escape_filename_chars() {
        // Parens/brackets/braces get escaped
        assert_eq!(escape_filename_chars("event (copy)"), r"event \(copy\)");
        assert_eq!(escape_filename_chars("[debug] v2"), r"\[debug\] v2");
        assert_eq!(escape_filename_chars("{test}"), r"\{test\}");

        // Common regex patterns are LEFT UNTOUCHED
        assert_eq!(escape_filename_chars("./directory/*"), "./directory/*");
        assert_eq!(escape_filename_chars(r".*\.txt$"), r".*\.txt$");
        assert_eq!(escape_filename_chars("^events/test_.*"), "^events/test_.*");
        assert_eq!(escape_filename_chars("debug_v\\d+"), "debug_v\\d+");

        // Empty string stays empty
        assert_eq!(escape_filename_chars(""), "");

        // No special chars stays unchanged
        assert_eq!(escape_filename_chars("simple_path"), "simple_path");
    }

    #[test]
    fn test_relative_path_label_prefers_highest_priority_root() {
        let roots = vec![PathBuf::from("/game"), PathBuf::from("/ws")];
        // Last root = highest priority (workspace shadows game).
        assert_eq!(
            relative_path_label(Path::new("/ws/interface/HoM_goals.gfx"), &roots),
            "interface/HoM_goals.gfx"
        );
        assert_eq!(
            relative_path_label(Path::new("/game/common/x.txt"), &roots),
            "common/x.txt"
        );
        assert_eq!(
            relative_path_label(Path::new("/elsewhere/foo.txt"), &roots),
            "foo.txt"
        );
    }

    #[test]
    fn test_is_path_ignored_with_globs_unchanged() {
        // Verify patterns like "./directory/*" still work as regex
        let pattern = regex::Regex::new(r"./directory/*").unwrap();
        let patterns = vec![pattern];
        // This matches the literal path portion (the * matches zero or more /)
        assert!(is_path_ignored(
            std::path::Path::new("./directory/"),
            &patterns
        ));
    }
}

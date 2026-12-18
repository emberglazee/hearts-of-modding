use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;
use rustc_hash::FxHashMap;

use dashmap::{DashMap, DashSet};
use tokio_util::sync::CancellationToken;
use tower_lsp_server::Client;
use tower_lsp_server::ls_types::*;

use crate::config::Config;
use crate::data::entity_lookup;
use crate::data::interner::InternedStr;
use crate::data::scanner_data::ScannerData;
use crate::lsp::semantic_tokens;
use crate::parser::ast;
use crate::parser::loc_parser;
use crate::parser::parser;
use crate::rules;
use crate::rules::{ValidationContext, ValidationRule};
use crate::scope::scope;
use crate::utf16_len;
use crate::utils::lsp_convert::{RangeMapper, ast_related_info_to_lsp, ast_tag_to_lsp};
use crate::validation::advanced_validation;
use crate::{DEFINITIONS, EFFECTS, MODIFIERS, SCOPES, TRIGGERS};

// ── Processing tracking ───────────────────────────────────────────
/// RAII guard that increments `pending_tasks` on creation and
/// decrements on drop.  Safe to hold across `.await` points because
/// `&AtomicU64` is `Send + Sync`.
pub(crate) struct ProcessingGuard<'a> {
    pending: &'a AtomicU64,
}

impl Drop for ProcessingGuard<'_> {
    fn drop(&mut self) {
        self.pending.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) async fn run_in_compute_pool<T, F>(
    pool: &rayon::ThreadPool,
    work: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    pool.spawn(move || {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).map_err(|panic| {
                if let Some(message) = panic.downcast_ref::<&str>() {
                    (*message).to_string()
                } else if let Some(message) = panic.downcast_ref::<String>() {
                    message.clone()
                } else {
                    "unknown panic".to_string()
                }
            });
        let _ = tx.send(result);
    });

    rx.await
        .map_err(|_| "compute-pool task was cancelled".to_string())?
}

/// URIs whose workspace problems are gone: previously flagged but absent from
/// the current problem set — fixed on disk, or no longer scanned at all
/// (deleted/unreadable). Pure fn so the direction of the diff is unit-testable
/// (swapping the operands would clear still-broken files and keep fixed ones).
pub(crate) fn cleared_problem_uris(
    previous: &HashSet<String>,
    current: &HashSet<String>,
) -> Vec<String> {
    previous.difference(current).cloned().collect()
}

/// HOM6006 diagnostic when `rel_path` — a workspace-root-relative,
/// '/'-separated path — lies inside a checksummed directory and its FILE NAME
/// contains non-ASCII characters.
///
/// Scope follows the game's shipped `checksum_manifest.txt`: `common/` with
/// `.txt`/`.lua`, `events/` and `history/` with `.txt`, `map/` with
/// `.txt`/`.map`/`.bmp`/`.csv` (sub-directories included, extensions compared
/// case-insensitively). The checksum hashes file names, and Windows and Linux
/// encode non-ASCII names differently, so the same mod yields different
/// checksums per OS and cross-platform multiplayer refuses to start —
/// verified empirically (issue #154: renaming files alone changed the
/// checksum array).
///
/// Only the file NAME is checked, never parent directories: the filename
/// bytes are what the probe showed feeding the checksum, and flagging
/// directories would guess beyond the evidence.
pub(crate) fn non_ascii_checksum_filename_diagnostic(rel_path: &str) -> Option<Diagnostic> {
    let rel = rel_path.replace('\\', "/");
    let (dir, _) = rel.split_once('/')?;
    let file_name = rel.rsplit('/').next().unwrap_or(&rel);
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    let ext_is = |allowed: &[&str]| allowed.iter().any(|a| ext == *a);
    let in_scope = if dir.eq_ignore_ascii_case("common") {
        ext_is(&["txt", "lua"])
    } else if dir.eq_ignore_ascii_case("events") || dir.eq_ignore_ascii_case("history") {
        ext_is(&["txt"])
    } else if dir.eq_ignore_ascii_case("map") {
        ext_is(&["txt", "map", "bmp", "csv"])
    } else {
        false
    };

    if !in_scope || file_name.is_ascii() {
        return None;
    }

    Some(Diagnostic {
        range: tower_lsp_server::ls_types::Range {
            start: tower_lsp_server::ls_types::Position {
                line: 0,
                character: 0,
            },
            end: tower_lsp_server::ls_types::Position {
                line: 0,
                character: 1,
            },
        },
        severity: Some(DiagnosticSeverity::WARNING),
        message: "This file's name contains non-ASCII characters, which breaks multiplayer \
                  between operating systems. The game's checksum hashes file names, and \
                  Windows and Linux encode non-ASCII names differently \u{2014} players on the \
                  other system compute a different checksum and cannot join the same \
                  session. Rename the file using ASCII characters only (in-game names \
                  come from localisation)."
            .to_string(),
        code: Some(NumberOrString::String(
            crate::validation::advanced_validation::NON_ASCII_CHECKSUM_FILENAME.to_string(),
        )),
        source: Some("Hearts of Modding".to_string()),
        ..Default::default()
    })
}

/// Workspace-root-relative form of `path_str` when it sits inside `root_str` —
/// both compared in forward-slash form (see `normalize_path_str`). `None`
/// when the path is outside the root, or IS the root itself (not a file).
pub(crate) fn relative_to_root(path_str: &str, root_str: &str) -> Option<String> {
    let path = crate::scanner::incremental_scanner::normalize_path_str(path_str);
    let root = crate::scanner::incremental_scanner::normalize_path_str(root_str);
    let boundary = format!("{}/", root.trim_end_matches('/'));
    path.strip_prefix(&boundary).map(str::to_string)
}

pub(crate) struct Backend {
    pub(crate) client: Client,
    pub(crate) documents: Arc<DashMap<String, String>>,
    pub(crate) document_asts: Arc<DashMap<String, (Arc<ast::Script>, Vec<(String, ast::Range)>)>>,
    /// Cached `.yml` loc parse results, mirroring `document_asts` — hover and
    /// validation share ONE parse instead of re-parsing the whole loc file per
    /// request. Populated in did_open/did_change/did_save; evicted in
    /// did_close. Only OPEN documents are cached (unopened workspace-scan
    /// files parse fresh — no did_close ever evicts them, so caching them
    /// would leak RAM).
    pub(crate) document_locs: Arc<DashMap<String, Arc<crate::parser::loc_parser::LocParseOutcome>>>,
    pub(crate) document_cancellation_tokens: DashMap<String, CancellationToken>,
    pub(crate) scanner_data: Arc<ScannerData>,
    pub(crate) config: Arc<Config>,
    pub(crate) system_info: Mutex<Option<sysinfo::System>>,
    pub(crate) workspace_roots: ArcSwap<Vec<std::path::PathBuf>>,
    /// Workspace folders the client reported in `initialize` (`workspaceFolders`,
    /// falling back to the deprecated `rootUri`), as absolute paths.
    ///
    /// This is the folder the user actually opened, and everything that needs
    /// "the workspace root" must read it from here. The server is spawned with
    /// the *extension host's* CWD (typically `$HOME`), so the relative path `.`
    /// that used to stand in for the workspace root resolved to the home
    /// directory: the initial overlay walk descended into `$HOME`, followed a
    /// Wine bottle's `dosdevices/z: -> /` symlink and looped through its sysfs
    /// cycles forever — inside the `initialized` notification, so the server
    /// answered nothing afterwards (no semantic tokens, no hover, no
    /// diagnostics; the log stops right after "server initialized!").
    pub(crate) client_workspace_roots: ArcSwap<Vec<std::path::PathBuf>>,
    /// Bounded thread pool for CPU-bound work (workspace scan + single-file
    /// validation). Using Rayon's default global pool (all logical cores)
    /// pegs every CPU during large-file validation and starves VS Code's
    /// extension host, causing UI stuttering. This pool caps parallelism to
    /// leave headroom.
    pub(crate) compute_pool: rayon::ThreadPool,
    /// Monotonic counter of in-flight handler operations.
    /// Client polls via `hoi4/getMemoryUsage` to decide whether the status
    /// bar icon should show a throbber (busy) or pulse (idle).
    pub(crate) pending_tasks: AtomicU64,
    /// Base static token keywords — computed once from TRIGGERS, EFFECTS, MODIFIERS,
    /// DEFINITIONS, SCOPES, and the hardcoded keyword list. Never changes at runtime.
    /// The FULL keyword set (base + dynamic ideology-derived keywords) is stored in
    /// [`token_keywords`] (ArcSwap), rebuilt after each scan in
    /// [`update_entity_token_context`].
    pub(crate) base_token_keywords: Arc<HashSet<String>>,
    /// Full keyword set for semantic tokens — base keywords merged with dynamic
    /// ideology-derived keywords (`<ideology>_drift`, `<ideology>_acceptance`, etc.).
    /// Stored in ArcSwap so semantic token rebuilds are cheap (Arc::clone) without
    /// rebuilding the entire set on every keystroke. Refreshed after each scan.
    pub(crate) token_keywords: ArcSwap<HashSet<String>>,
    /// Entity names from scanner data — changes when the workspace is rescanned.
    /// Stored in ArcSwap so semantic tokens rebuilds are cheap (Arc::clone + HashMap::clone
    /// of the inner value) without iterating all scanner DashMaps on every keystroke.
    pub(crate) entity_token_context: ArcSwap<HashMap<String, entity_lookup::EntityKind>>,
    /// Prebuilt completion catalogue for scanner-derived entities (scripted
    /// triggers, ideologies, traits, sprites, characters, music/sounds, etc.).
    /// [`update_entity_token_context`] only marks it dirty — rebuilding it is
    /// deferred to the next completion request via
    /// [`ensure_completion_entity_cache`], so an edit burst pays for the entity
    /// map the semantic tokens need and not for a catalogue nobody asked for.
    pub(crate) completion_entity_cache: ArcSwap<Vec<tower_lsp_server::ls_types::CompletionItem>>,
    /// Set when scanner-derived data changes and the completion catalogue above
    /// must be rebuilt before its next use.
    pub(crate) completion_cache_dirty: AtomicBool,
    /// URIs with outstanding non-empty diagnostics published by the last
    /// workspace scan. The next scan publishes `[]` for members that come back
    /// clean — or vanish from the scan entirely (deleted/unreadable) — so
    /// errors fixed outside the editor (git checkout, find-and-replace,
    /// dependency fixes) actually clear for unopened files. Drained the same
    /// way when the workspace scan is toggled off.
    pub(crate) workspace_problem_uris: DashSet<String>,
}

impl Backend {
    /// Build the server state.
    ///
    /// Shared by the stdio server and the `analyze` CLI, so both run the same
    /// scanners over the same structures: a CLI result that disagrees with the
    /// editor is a bug in one of them, not a difference in setup.
    pub(crate) fn new(client: Client) -> Self {
        let base_keywords = Arc::new(build_static_semantic_keywords());
        // Bound the scan pool to 2/3 of logical cores (min 4). Rayon's
        // default = all logical cores, which pegs the CPU during large-file
        // validation and starves VS Code's extension host, causing UI
        // stuttering. Leaving headroom keeps the editor responsive.
        let num_threads = std::thread::available_parallelism()
            .map(|n| (n.get() * 2 / 3).max(4))
            .unwrap_or(8);
        let compute_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(num_threads)
            .thread_name(|i| format!("hom-scan-{i}"))
            .build()
            .expect("rayon scan pool");
        Backend {
            client,
            documents: Arc::new(DashMap::new()),
            document_asts: Arc::new(DashMap::new()),
            document_cancellation_tokens: DashMap::new(),
            document_locs: Arc::new(DashMap::new()),
            scanner_data: Arc::new(ScannerData::new()),
            config: Arc::new(Config::new()),
            // `System::new()` became fallible in sysinfo 0.40. A failure here
            // only costs the `hoi4/getMemoryUsage` status-bar readout (the
            // client hides the item on an empty response), so it must not take
            // the server down.
            system_info: Mutex::new(sysinfo::System::new().ok()),
            workspace_roots: ArcSwap::from_pointee(Vec::new()),
            client_workspace_roots: ArcSwap::from_pointee(Vec::new()),
            compute_pool,
            pending_tasks: AtomicU64::new(0),
            base_token_keywords: base_keywords.clone(),
            token_keywords: ArcSwap::from_pointee((*base_keywords).clone()),
            entity_token_context: ArcSwap::from_pointee(HashMap::new()),
            completion_entity_cache: ArcSwap::from_pointee(Vec::new()),
            completion_cache_dirty: AtomicBool::new(true),
            workspace_problem_uris: DashSet::new(),
        }
    }
}

/// Cheap-clone handle for CPU-bound validation work.
///
/// Clones of this struct can be sent to thread pools (`spawn_blocking`, Rayon)
/// without borrowing `&Backend`. This mirrors rust-analyzer's
/// `Analysis = Arc<Database>` pattern: the main thread owns `Backend`,
/// and CPU-bound tasks clone a `ValidationCtx`.
///
/// All fields use interior mutability (DashMap / ArcSwap / Atomic), so
/// validation tasks only need `&ValidationCtx` — no `&mut` required.
pub(crate) struct ValidationCtx {
    pub(crate) scanner_data: Arc<ScannerData>,
    pub(crate) documents: Arc<DashMap<String, String>>,
    pub(crate) document_asts: Arc<DashMap<String, (Arc<ast::Script>, Vec<(String, ast::Range)>)>>,
    pub(crate) document_locs: Arc<DashMap<String, Arc<crate::parser::loc_parser::LocParseOutcome>>>,
    pub(crate) config: Arc<Config>,
    pub(crate) workspace_roots: ArcSwap<Vec<std::path::PathBuf>>,
}

impl Backend {
    /// Send a log message to the client, filtered by the current log level.
    /// Messages below the configured level are silently dropped.
    pub(crate) async fn log_msg(&self, level: crate::log_level::LogLevel, msg: impl Into<String>) {
        if level > self.config.log_level() {
            return;
        }
        self.client
            .log_message(
                tower_lsp_server::ls_types::MessageType::INFO,
                format!("[{}] {}", level.prefix(), msg.into()),
            )
            .await;
    }

    /// Resolve the `map/default.map` config for the workspace root that
    /// contains `uri`. Multi-root-safe: the longest matching root wins (most
    /// specific), falling back to the first root, then to the legacy server
    /// CWD (`.`) for documents outside every root (e.g. opened from elsewhere).
    pub(crate) fn map_config_for_uri(&self, uri: &str) -> crate::utils::map_config::MapConfig {
        let roots = self.workspace_roots.load();
        match crate::utils::map_config::matching_root(&roots, uri) {
            Some(root) => crate::utils::map_config::get_map_config(root),
            None => match roots.first() {
                Some(root) => crate::utils::map_config::get_map_config(root),
                None => crate::utils::map_config::get_map_config(std::path::Path::new(".")),
            },
        }
    }

    /// Non-script, line-oriented data files (csv + the map-adjacent text
    /// files the engine parses line-by-line).
    ///
    /// These must NOT be run through the HOI4 script parser. Doing so for a
    /// big file (e.g. a 10 MB `map/unitstacks.txt`) is catastrophic: every
    /// `;`-terminated line is data, the script parser fails each one, and
    /// every failure scans the remaining file for brace-resync — O(n²) over
    /// ~264k lines (observed >200 s parse). The engine reads these files as
    /// plain data; validation happens in dedicated line-based validators
    /// (`validate_unitstacks_content` et al.) or not at all (plain `.csv`).
    ///
    /// The list lives in `scanner::incremental_scanner::is_line_data_path` so
    /// the LSP entry points here and the incremental updater cannot drift. It
    /// returns `true` for `*.csv` and the `map/*.txt` tables; the
    /// map-config-named `adjacencies` file is checked here as well, because it
    /// is line-data even when its name is not `*.csv`.
    ///
    /// `map/adjacency_rules.txt` is NOT line-data, despite an earlier claim in
    /// this comment: it is script (`adjacency_rule = { ... }` — 76 braces and
    /// zero semicolons in vanilla), and the full scan parses it with
    /// `parse_script`. Listing it here is what kept it out of the incremental
    /// path.
    pub(crate) fn is_line_data_uri(
        &self,
        uri: &str,
        map_config: &crate::utils::map_config::MapConfig,
    ) -> bool {
        let norm = uri.replace('\\', "/");
        (!map_config.adjacencies.is_empty() && norm.ends_with(&map_config.adjacencies))
            || crate::scanner::incremental_scanner::is_line_data_path(uri, &map_config.definitions)
    }

    /// Build the §-symbol → hex-colour map from scanned `interface/*.gfx`
    /// color codes. Shared by the `hoi4/getColorCodes` command and the
    /// `hoi4/colorCodes` push notification sent after the initial scan.
    pub(crate) fn color_codes_map(&self) -> std::collections::HashMap<String, String> {
        self.scanner_data
            .color_codes
            .iter()
            .map(|entry| {
                let cc = entry.value().resolve();
                let hex = format!("#{:02X}{:02X}{:02X}", cc.rgb.0, cc.rgb.1, cc.rgb.2);
                (cc.symbol.clone(), hex)
            })
            .collect()
    }

    /// `file://` URL for a path (canonicalized when possible), Windows
    /// separators normalized. Callers that build a markdown link around their
    /// own display label (character portrait entries) use this directly.
    pub(crate) fn file_url(path: &str) -> String {
        let abs_path = std::path::Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| std::path::PathBuf::from(path));
        format!("file://{}", abs_path.to_string_lossy().replace("\\", "/"))
    }

    /// Clickable location reference for hover tooltips: workspace-relative
    /// `path:line` label (1-based line when known) linking to the file. Uses
    /// the same label format as the DocumentLink tooltips so every "where is
    /// this defined" readout looks the same.
    pub(crate) fn location_link(&self, path: &str, line_1based: Option<u32>) -> String {
        let roots = self.workspace_roots.load();
        let label = crate::utils::fs_util::relative_path_label(std::path::Path::new(path), &roots);
        let display = match line_1based {
            Some(line) => format!("{label}:{line}"),
            None => label,
        };
        format!("[{display}]({})", Self::file_url(path))
    }

    pub(crate) fn make_file_link(&self, path: &str) -> String {
        self.location_link(path, None)
    }

    /// Parse and cache the AST for a URI. Returns (Arc<Script>, parse_errors).
    pub(crate) fn cache_ast(
        &self,
        uri: &str,
        content: &str,
    ) -> (Arc<ast::Script>, Vec<(String, ast::Range)>) {
        let (script, errors) = parser::parse_script(content);
        let script = Arc::new(script);
        self.document_asts
            .insert(uri.to_string(), (script.clone(), errors.clone()));
        (script, errors)
    }

    /// Get cached AST for a URI, or parse+cache from document text if missing.
    pub(crate) fn ensure_ast_cached(
        &self,
        uri: &str,
    ) -> Option<(Arc<ast::Script>, Vec<(String, ast::Range)>)> {
        if let Some(cached) = self.document_asts.get(uri) {
            return Some((cached.0.clone(), cached.1.clone()));
        }
        self.documents
            .get(uri)
            .map(|content| self.cache_ast(uri, &content))
    }

    /// Cache a freshly-parsed loc outcome under `uri` (did_open/did_change/
    /// did_save call this after parsing on a blocking thread).
    pub(crate) fn cache_loc_parse(
        &self,
        uri: &str,
        outcome: crate::parser::loc_parser::LocParseOutcome,
    ) {
        self.document_locs
            .insert(uri.to_string(), std::sync::Arc::new(outcome));
    }

    /// Get the cached loc parse for `uri`, or parse fresh. Mirrors
    /// `ensure_ast_cached`'s contract: only OPEN documents are cached —
    /// unopened workspace-scan files parse fresh without caching, since no
    /// `did_close` ever evicts them.
    pub(crate) fn ensure_loc_cached(
        &self,
        uri: &str,
        content: &str,
        path: &str,
    ) -> std::sync::Arc<crate::parser::loc_parser::LocParseOutcome> {
        if let Some(cached) = self.document_locs.get(uri) {
            return cached.clone();
        }
        if !self.documents.contains_key(uri) {
            return std::sync::Arc::new(crate::parser::loc_parser::parse_loc_file(content, path));
        }
        let outcome = std::sync::Arc::new(crate::parser::loc_parser::parse_loc_file(content, path));
        self.document_locs.insert(uri.to_string(), outcome.clone());
        outcome
    }

    /// Get an AST that is guaranteed to match the current document content.
    ///
    /// If the cached AST is stale (document was edited after the last parse),
    /// re-parses immediately on a blocking thread and updates the cache.
    /// This prevents semantic token highlighting from lagging behind the editor
    /// during the `did_change` debounce window (where `self.documents` has been
    /// updated but `self.document_asts` hasn't been re-parsed yet).
    pub(crate) async fn get_or_parse_ast(
        &self,
        uri: &str,
    ) -> Option<(Arc<ast::Script>, Vec<(String, ast::Range)>)> {
        // Fast path: check if cached AST is fresh by comparing source text
        // with current document content (BOM-stripped, since the parser strips it).
        if let Some(cached) = self.document_asts.get(uri) {
            let is_fresh = self.documents.get(uri).is_some_and(|content| {
                let content_clean = content.strip_prefix('\u{feff}').unwrap_or(&content);
                &*cached.0.source == content_clean
            });
            if is_fresh {
                return Some((cached.0.clone(), cached.1.clone()));
            }
        }

        // Stale or no cache — re-parse from current document content.
        let content = self.documents.get(uri)?.clone();
        let (script, errors) = tokio::task::spawn_blocking(move || parser::parse_script(&content))
            .await
            .ok()?;
        let script = Arc::new(script);
        let result = (script.clone(), errors.clone());
        self.document_asts.insert(uri.to_string(), (script, errors));
        Some(result)
    }

    // ── Processing tracking ───────────────────────────────────────────
    // RAII guard: marks the server as busy (pending_tasks > 0) for the
    // lifetime of the guard. Used by every LSP handler so the status bar
    // can pulse ↔ throb based on whether work is in-flight.

    pub(crate) fn processing_guard(&self) -> ProcessingGuard<'_> {
        self.pending_tasks.fetch_add(1, Ordering::Relaxed);
        ProcessingGuard {
            pending: &self.pending_tasks,
        }
    }

    pub(crate) async fn find_references_in_root(
        &self,
        root: &std::path::Path,
        identifier: &str,
        locations: &mut Vec<Location>,
    ) {
        let extensions = ["txt", "yml", "gfx", "gui", "asset"];
        let filter = self.get_sync_filter();
        let files = crate::utils::fs_util::collect_files(root, &extensions, filter, false);

        for path in &files {
            if let Ok(content) = std::fs::read_to_string(path) {
                if content.contains(identifier) {
                    for (line_idx, line) in content.lines().enumerate() {
                        let mut start_search = 0;
                        while let Some(pos) = line[start_search..].find(identifier) {
                            let actual_pos = start_search + pos;

                            let before = if actual_pos > 0 {
                                line.chars().nth(actual_pos - 1)
                            } else {
                                None
                            };
                            let after = line.chars().nth(actual_pos + identifier.len());

                            let is_word_start =
                                before.is_none_or(|c| !parser::is_identifier_char(c));
                            let is_word_end = after.is_none_or(|c| !parser::is_identifier_char(c));

                            if is_word_start && is_word_end {
                                locations.push(Location {
                                    uri: Uri::from_file_path(
                                        path.canonicalize().unwrap_or_else(|_| path.clone()),
                                    )
                                    .unwrap(),
                                    range: Range {
                                        start: Position {
                                            line: line_idx as u32,
                                            character: actual_pos as u32,
                                        },
                                        end: Position {
                                            line: line_idx as u32,
                                            character: (actual_pos + identifier.len()) as u32,
                                        },
                                    },
                                });
                            }
                            start_search = actual_pos + identifier.len();
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn get_sync_filter(
        &self,
    ) -> impl Fn(&std::path::Path) -> bool + Send + Sync + 'static {
        let ignored = self.config.ignored_files_regex();
        move |path| crate::utils::fs_util::is_path_ignored(path, &ignored)
    }

    pub(crate) async fn validate_workspace(&self, root: &std::path::Path) {
        self.client
            .log_message(
                MessageType::INFO,
                format!("Starting workspace diagnostic scan in: {:?}", root),
            )
            .await;

        let root = root.to_path_buf();
        let filter = self.get_sync_filter();
        let files = match tokio::task::spawn_blocking(move || {
            crate::utils::fs_util::collect_files(&root, &["txt", "yml", "csv"], filter, true)
        })
        .await
        {
            Ok(files) => files,
            Err(error) => {
                self.client
                    .log_message(
                        MessageType::ERROR,
                        format!("Workspace scan failed while collecting files: {error}"),
                    )
                    .await;
                return;
            }
        };
        let total = files.len();

        self.client
            .log_message(
                MessageType::INFO,
                format!("Workspace scan collecting {} files...", total),
            )
            .await;

        if total == 0 {
            self.client
                .log_message(
                    MessageType::INFO,
                    "Workspace scan complete. No files found.".to_string(),
                )
                .await;
            return;
        }

        let scan_start = std::time::Instant::now();

        // ── Phase 1: Parallel file I/O ──────────────────────────────────
        // Read ALL files concurrently on the blocking thread pool.
        // spawn_blocking per file lets tokio's 512-thread pool parallelize
        // the blocking read_to_string + canonicalize calls.
        let mut io_set: tokio::task::JoinSet<Option<(String, Uri)>> = tokio::task::JoinSet::new();
        for path in &files {
            let path = path.clone();
            io_set.spawn_blocking(move || {
                let content = std::fs::read_to_string(&path).ok()?;
                let abs_path = path.canonicalize().ok()?;
                Uri::from_file_path(&abs_path).map(|uri| (content, uri))
            });
        }

        let mut read_results: Vec<(String, Uri)> = Vec::with_capacity(total);
        while let Some(result) = io_set.join_next().await {
            if let Ok(Some(pair)) = result {
                read_results.push(pair);
            }
        }

        let io_elapsed = scan_start.elapsed();
        let validated = read_results.len();
        self.log_msg(
            crate::log_level::LogLevel::Debug,
            format!(
                "Workspace scan: read {} / {} files in {:.1?}",
                validated, total, io_elapsed,
            ),
        )
        .await;

        if read_results.is_empty() {
            self.client
                .log_message(
                    MessageType::INFO,
                    "Workspace scan complete. No readable files.".to_string(),
                )
                .await;
            return;
        }

        // ── Phase 2: Parallel validation on Rayon ──────────────────────
        // validate_content is fully synchronous CPU work (parse + semantic
        // rules). join_all previously interleaved futures that never yield,
        // so tokio ran them sequentially on one worker thread. Rayon's
        // work-stealing pool gives true parallelism across cores.
        // Record per-file wall time so we can log the slowest files (huge-file
        // hot spots) after the parallel section — can't .await inside the
        // Rayon closure, and a shared Vec would race. Each closure returns its
        // timing; we split diagnostics from timings after collect().
        use rayon::prelude::*;
        let results: Vec<(
            Uri,
            Vec<Diagnostic>,
            Option<(String, usize, std::time::Duration)>,
        )> = {
            let ctx = ValidationCtx::from_backend(self);
            match run_in_compute_pool(&self.compute_pool, move || {
                read_results
                    .into_par_iter()
                    .map(|(content, uri)| {
                        let t0 = std::time::Instant::now();
                        let diags = ctx.validate_content(&uri, &content, false);
                        let elapsed = t0.elapsed();
                        let timing = if elapsed > std::time::Duration::from_millis(50) {
                            Some((
                                uri.as_str()
                                    .split('/')
                                    .next_back()
                                    .unwrap_or("?")
                                    .to_string(),
                                content.lines().count(),
                                elapsed,
                            ))
                        } else {
                            None
                        };
                        (uri, diags, timing)
                    })
                    .collect()
            })
            .await
            {
                Ok(results) => results,
                Err(error) => {
                    self.client
                        .log_message(
                            MessageType::ERROR,
                            format!("Workspace scan failed during validation: {error}"),
                        )
                        .await;
                    return;
                }
            }
        };

        // Split diagnostics from timings. Log slow files (sorted slowest-first)
        // so huge-file hot spots surface in the output channel.
        let mut file_timings: Vec<(String, usize, std::time::Duration)> =
            results.iter().filter_map(|(_, _, t)| t.clone()).collect();
        file_timings.sort_by_key(|(_, _, d)| std::cmp::Reverse(*d));
        for (name, lines, elapsed) in file_timings.iter().take(10) {
            self.log_msg(
                crate::log_level::LogLevel::Debug,
                format!(
                    "[perf] slow file: {} ({} lines) in {:.1?}",
                    name, lines, elapsed,
                ),
            )
            .await;
        }

        let mut pending: Vec<(Uri, Vec<Diagnostic>)> = Vec::with_capacity(validated);
        let mut current_problems: HashSet<String> = HashSet::new();
        for (uri, diags, _) in results {
            if diags.is_empty() {
                continue;
            }
            current_problems.insert(uri.as_str().to_string());
            pending.push((uri, diags));
        }
        let validate_elapsed = scan_start.elapsed();

        // ── Phase 2.5: Clear diagnostics fixed since the last scan ───
        // LSP only clears a file's Problems entries when it receives an empty
        // array. Files filtered out of `pending` would keep stale errors
        // forever (fixed via git checkout, find-and-replace, or deleted), so
        // publish `[]` for every previously-flagged URI that came back clean
        // — or vanished from the scan entirely.
        let previous: HashSet<String> = self
            .workspace_problem_uris
            .iter()
            .map(|entry| entry.clone())
            .collect();
        for uri_str in cleared_problem_uris(&previous, &current_problems) {
            self.workspace_problem_uris.remove(&uri_str);
            self.publish_workspace_clear(&uri_str).await;
        }

        // ── Phase 3: Deferred diagnostics with pacing ─────────────────
        // Publish all diagnostics AFTER validation completes, avoiding
        // buffer-1 channel backpressure from per-file publish_diagnostics.
        // Pacing with small sleeps prevents VS Code's receive buffer from
        // filling up when there are thousands of files to publish.
        for (i, (uri, diags)) in pending.iter().enumerate() {
            // This scan validated files as they are on disk. An open document's
            // Problems belong to `validate_document`, which validates the live
            // buffer; publishing the disk view here replaces an unsaved fix with
            // its old error (or hides an unsaved mistake) until the next
            // keystroke. `publish_workspace_clear` skips open documents for the
            // same reason, so a scan must not write them either.
            if self.documents.contains_key(uri.as_str()) {
                continue;
            }
            self.client
                .publish_diagnostics(uri.clone(), diags.clone(), None)
                .await;
            self.workspace_problem_uris.insert(uri.as_str().to_string());
            // Throttle: every 100 files, yield so VS Code can drain its
            // socket buffer and the transport doesn't block on write().
            if i > 0 && i % 100 == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        let publish_elapsed = scan_start.elapsed() - validate_elapsed;

        let total_elapsed = scan_start.elapsed();
        self.client
            .log_message(
                MessageType::INFO,
                format!(
                    "Workspace scan complete. Scanned {} files with {} diagnostics in {:.1?} \
                     (read {:.1?}, validate {:.1?}, publish {:.1?}).",
                    validated,
                    pending.iter().map(|(_, d)| d.len()).sum::<usize>(),
                    total_elapsed,
                    io_elapsed,
                    validate_elapsed - io_elapsed,
                    publish_elapsed,
                ),
            )
            .await;
    }

    /// Publish an empty diagnostic array for a workspace-scan URI, releasing
    /// it from [`Backend::workspace_problem_uris`]' ownership. Open documents
    /// are skipped: their visible diagnostics were last written by
    /// `validate_document` from the live buffer, and a disk-based pass must
    /// not wipe dirty-buffer state (the next keystroke revalidates anyway).
    async fn publish_workspace_clear(&self, uri_str: &str) {
        if self.documents.contains_key(uri_str) {
            return;
        }
        if let Ok(uri) = uri_str.parse::<Uri>() {
            self.client.publish_diagnostics(uri, Vec::new(), None).await;
        }
    }

    /// True when nothing can ever publish diagnostics for `uri` again: the
    /// `file:` path behind it no longer exists, or the buffer is `untitled:`
    /// and closed for good. VS Code keeps the LAST `publishDiagnostics`
    /// payload for a closed file in the Problems panel until something
    /// publishes again (push mode — the client's close-time cleanup only
    /// covers pull mode), so a URI with no publisher left keeps a ghost entry
    /// until the extension host restarts.
    ///
    /// Deliberately conservative about other schemes: a `file:` existence
    /// check means nothing for remote filesystems, so their last publish is
    /// kept rather than guessed at. `to_file_path()` does not validate the
    /// scheme (ls-types documents the caller must), hence the explicit gate.
    pub(crate) fn diagnostics_orphaned(uri: &Uri) -> bool {
        let scheme = uri.scheme();
        if scheme.as_str().eq_ignore_ascii_case("untitled") {
            true
        } else if scheme.as_str().eq_ignore_ascii_case("file") {
            !uri.to_file_path().is_some_and(|path| path.exists())
        } else {
            false
        }
    }

    /// Publish `[]` for `uri` and drop it from
    /// [`Backend::workspace_problem_uris`], releasing the Problems-panel
    /// entry. Callers decide WHEN it is safe (close of an orphaned URI,
    /// deletion of a closed URI); this only does the release.
    pub(crate) async fn clear_uri_diagnostics(&self, uri: &Uri) {
        self.client
            .publish_diagnostics(uri.clone(), Vec::new(), None)
            .await;
        self.workspace_problem_uris.remove(uri.as_str());
    }

    /// Publish `[]` for every URI with outstanding workspace-scan problems and
    /// drain the set. Called when the workspace scan is toggled off, so the
    /// Problems panel doesn't keep stale entries no re-scan will ever clear.
    /// Open documents are skipped — the config-change re-validation right
    /// after repopulates their real diagnostics.
    pub(crate) async fn clear_workspace_problem_diagnostics(&self) {
        let uris: Vec<String> = self
            .workspace_problem_uris
            .iter()
            .map(|entry| entry.clone())
            .collect();
        self.workspace_problem_uris.clear();
        for uri_str in uris {
            self.publish_workspace_clear(&uri_str).await;
        }
    }

    pub(crate) async fn collect_workspace_files(&self, roots: &[std::path::PathBuf]) {
        let mut all_files = HashSet::new();
        let extensions = ["txt", "yml"];

        for root in roots {
            let files = crate::utils::fs_util::collect_files(
                root,
                &extensions,
                self.get_sync_filter(),
                true,
            );
            for path in &files {
                if let Ok(abs_path) = path.canonicalize() {
                    all_files.insert(abs_path.to_string_lossy().to_string());
                }
            }
        }

        self.scanner_data.workspace_files.clear();
        for f in all_files {
            self.scanner_data.workspace_files.insert(f.into());
        }
    }

    /// Validate a batch of CLOSED files from their on-disk contents and publish
    /// the results — the incremental half of the workspace scan. A branch
    /// checkout creates or rewrites files while no tab points at them, and
    /// `validate_document` serves open documents only, so without this a new
    /// file's problems stay invisible until the user opens it, and an external
    /// fix leaves the old Problems-panel entry stale until the next full scan.
    ///
    /// Mirrors `validate_workspace`: one Rayon pass on the compute pool (never
    /// the event loop), then a paced publish phase that skips any URI that was
    /// OPENED while the batch was computing (its buffer is the truth) and keeps
    /// the `workspace_problem_uris` bookkeeping in sync so the next full scan
    /// still owns the eventual clear.
    pub(crate) async fn validate_and_publish_closed(&self, batch: Vec<(Uri, String)>) {
        if batch.is_empty() {
            return;
        }
        use rayon::prelude::*;
        let ctx = ValidationCtx::from_backend(self);
        let results: Vec<(Uri, Vec<Diagnostic>)> =
            match run_in_compute_pool(&self.compute_pool, move || {
                batch
                    .into_par_iter()
                    .map(|(uri, content)| {
                        let diags = ctx.validate_content(&uri, &content, false);
                        (uri, diags)
                    })
                    .collect()
            })
            .await
            {
                Ok(results) => results,
                Err(error) => {
                    self.client
                        .log_message(
                            MessageType::ERROR,
                            format!("Watcher re-validation failed: {error}"),
                        )
                        .await;
                    return;
                }
            };

        for (i, (uri, diagnostics)) in results.into_iter().enumerate() {
            if self.documents.contains_key(uri.as_str()) {
                continue;
            }
            let empty = diagnostics.is_empty();
            self.client
                .publish_diagnostics(uri.clone(), diagnostics, None)
                .await;
            if empty {
                self.workspace_problem_uris.remove(uri.as_str());
            } else {
                self.workspace_problem_uris.insert(uri.as_str().to_string());
            }
            // Same throttle as the scan: let VS Code drain its socket.
            if i > 0 && i % 100 == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
    }

    pub(crate) async fn validate_document(&self, uri: Uri) {
        let content = match self.documents.get(uri.as_str()) {
            Some(c) => c.clone(),
            _ => {
                return;
            }
        };

        // CPU-bound validation runs on the bounded compute pool, not the
        // tokio event loop: a 10 MB large-file validate takes seconds, and
        // blocking the loop here would hang every LSP message (hover,
        // completion, did_change for other files). Clone the validation
        // context (cheap Arc clones) so the closure is `'static`.
        let ctx = ValidationCtx::from_backend(self);
        let uri_for_validation = uri.clone();
        let content_for_validation = content.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.compute_pool.spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ctx.validate_content(&uri_for_validation, &content_for_validation, false)
            }));
            let diagnostics = match res {
                Ok(d) => d,
                Err(panic) => {
                    let msg = if let Some(s) = panic.downcast_ref::<&str>() {
                        (*s).to_string()
                    } else if let Some(s) = panic.downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "unknown panic".to_string()
                    };
                    eprintln!(
                        "[hoi4] validate_content PANICKED for {:?}: {}",
                        uri_for_validation, msg
                    );
                    Vec::new()
                }
            };
            let _ = tx.send(diagnostics);
        });
        let start = std::time::Instant::now();
        // Timeout as defense-in-depth: a stuck validation must never pin the
        // did_open/did_change handler forever. 120s is far beyond any real
        // validation (worst known: ~5s for a 10 MB file).
        let diagnostics = match tokio::time::timeout(std::time::Duration::from_secs(120), rx).await
        {
            Ok(Ok(d)) => d,
            Ok(Err(_)) | Err(_) => {
                eprintln!(
                    "[hoi4] validate_document: oneshot for {} lost or timed out",
                    uri.as_str()
                );
                Vec::new()
            }
        };
        let elapsed = start.elapsed();

        // Log slow validations (>500ms) at DEBUG level so users can
        // diagnose which files are slow without cluttering default INFO.
        if elapsed > std::time::Duration::from_millis(500) {
            let path = uri
                .to_file_path()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let diag_types: std::collections::HashSet<&str> = diagnostics
                .iter()
                .filter_map(|d| {
                    d.code
                        .as_ref()
                        .and_then(|c| match c {
                            tower_lsp_server::ls_types::NumberOrString::String(s) => {
                                Some(s.as_str())
                            }
                            _ => None,
                        })
                        .or_else(|| {
                            if d.message.contains("styling")
                                || d.message.contains("trailing")
                                || d.message.contains("indent")
                                || d.message.contains("brace")
                            {
                                Some("styling")
                            } else {
                                None
                            }
                        })
                })
                .collect();
            self.log_msg(
                crate::log_level::LogLevel::Debug,
                format!(
                    "Validated {} in {:.1?} — {} diags ({:?})",
                    path,
                    elapsed,
                    diagnostics.len(),
                    diag_types,
                ),
            )
            .await;
        }

        self.client
            .publish_diagnostics(uri, diagnostics, None)
            .await;
    }

    /// Compatibility wrapper — delegates to the combined `check_styling_ast`.
    ///
    /// Kept for tests in `tests/formatting.rs` that call this function directly.
    /// The combined walk emits both assignment and brace spacing diagnostics,
    /// matching the superset of what the old standalone function produced.
    #[allow(dead_code)]
    pub(crate) fn check_assignment_spacing(
        entries: &[ast::Entry],
        content: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let lines: Vec<&str> = content.lines().collect();
        let mapper = RangeMapper::new(content);
        Self::check_styling_ast(
            entries,
            &lines,
            &mapper,
            diagnostics,
            &mut HashMap::new(),
            0,
        );
    }

    /// Compute expected indentation depth for each line in the AST.
    ///
    /// Used by the "Fix all indentation" code action in `validation/formatting.rs`.
    /// Standalone function (not combined with other styling checks) because it's
    /// triggered only on explicit user action, not on every keystroke.
    pub(crate) fn compute_expected_indentations(
        entries: &[ast::Entry],
        depth: usize,
        expected: &mut HashMap<u32, usize>,
    ) {
        for entry in entries {
            let start_line = match entry {
                ast::Entry::Assignment(ass) => ass.key_range.start_line,
                ast::Entry::Value(val) => val.range.start_line,
                ast::Entry::Comment(_, r) => r.start_line,
            };

            expected.entry(start_line).or_insert(depth);

            match entry {
                ast::Entry::Assignment(ass) => match &ass.value.value {
                    ast::Value::Block(inner) => {
                        Self::compute_expected_indentations(inner, depth + 1, expected);
                        let end_line = ass.value.range.end_line;
                        if end_line != start_line {
                            expected.entry(end_line).or_insert(depth);
                        }
                    }
                    ast::Value::TaggedBlock(_, inner, _) => {
                        Self::compute_expected_indentations(inner, depth + 1, expected);
                        let end_line = ass.value.range.end_line;
                        if end_line != start_line {
                            expected.entry(end_line).or_insert(depth);
                        }
                    }
                    _ => {}
                },
                ast::Entry::Value(val) => match &val.value {
                    ast::Value::Block(inner) => {
                        Self::compute_expected_indentations(inner, depth + 1, expected);
                        let end_line = val.range.end_line;
                        if end_line != start_line {
                            expected.entry(end_line).or_insert(depth);
                        }
                    }
                    ast::Value::TaggedBlock(_, inner, _) => {
                        Self::compute_expected_indentations(inner, depth + 1, expected);
                        let end_line = val.range.end_line;
                        if end_line != start_line {
                            expected.entry(end_line).or_insert(depth);
                        }
                    }
                    _ => {}
                },
                ast::Entry::Comment(_, _) => {}
            }
        }
    }

    /// Combined AST walk for styling checks (per-keystroke path).
    ///
    /// Performs a single recursive traversal of the AST to:
    /// 1. Compute expected indentation depths
    /// 2. Check single-line brace spacing
    /// 3. Check assignment operator spacing
    ///
    /// Uses a pre-cached lines slice for O(1) line lookups instead of
    /// `content.lines().nth()` O(n) scans.
    fn check_styling_ast(
        entries: &[ast::Entry],
        lines: &[&str],
        mapper: &RangeMapper,
        diagnostics: &mut Vec<Diagnostic>,
        expected_indents: &mut HashMap<u32, usize>,
        depth: usize,
    ) {
        for entry in entries {
            let start_line = match entry {
                ast::Entry::Assignment(ass) => ass.key_range.start_line,
                ast::Entry::Value(val) => val.range.start_line,
                ast::Entry::Comment(_, r) => r.start_line,
            };
            expected_indents.entry(start_line).or_insert(depth);

            match entry {
                ast::Entry::Assignment(ass) => {
                    // ── Assignment spacing check ──
                    let mut needs_fix = false;
                    if ass.key_range.end_line == ass.operator_range.start_line
                        && ass.key_range.end_line == ass.value.range.start_line
                    {
                        if ass.operator_range.start_col > ass.key_range.end_col
                            && ass.value.range.start_col > ass.operator_range.end_col
                        {
                            let space_before = ass.operator_range.start_col - ass.key_range.end_col;
                            let space_after =
                                ass.value.range.start_col - ass.operator_range.end_col;
                            if space_before != 1 || space_after != 1 {
                                needs_fix = true;
                            }
                        } else {
                            needs_fix = true;
                        }
                    }

                    if needs_fix {
                        let line_idx = ass.key_range.end_line as usize;
                        if let Some(line) = lines.get(line_idx) {
                            let start = ass.key_range.end_col as usize;
                            let end = ass.value.range.start_col as usize;
                            if start <= end && end <= line.len() {
                                // Build an AST range and convert via mapper to get UTF-16 columns
                                let op_range = ast::Range {
                                    start_line: ass.key_range.end_line,
                                    start_col: ass.key_range.end_col,
                                    end_line: ass.value.range.start_line,
                                    end_col: ass.value.range.start_col,
                                };
                                diagnostics.push(Diagnostic {
                                    range: mapper.range(&op_range),
                                    severity: Some(DiagnosticSeverity::INFORMATION),
                                    code: Some(NumberOrString::String(
                                        "styling_assignment_space".to_string(),
                                    )),
                                    message: "Assignment operator should be surrounded by exactly one space on each side (e.g., 'key = value')."
                                        .to_string(),
                                    source: Some("Hearts of Modding".to_string()),
                                    ..Default::default()
                                });
                            }
                        }
                    }

                    // ── Single-line brace spacing check ──
                    Self::check_brace_spacing_for_range_slice(
                        &ass.value.range,
                        &ass.value.value,
                        lines,
                        mapper,
                        diagnostics,
                    );

                    // ── Recurse into child blocks ──
                    match &ass.value.value {
                        ast::Value::Block(inner) => {
                            Self::check_styling_ast(
                                inner,
                                lines,
                                mapper,
                                diagnostics,
                                expected_indents,
                                depth + 1,
                            );
                            let end_line = ass.value.range.end_line;
                            if end_line != start_line {
                                expected_indents.entry(end_line).or_insert(depth);
                            }
                        }
                        ast::Value::TaggedBlock(_, inner, _) => {
                            Self::check_styling_ast(
                                inner,
                                lines,
                                mapper,
                                diagnostics,
                                expected_indents,
                                depth + 1,
                            );
                            let end_line = ass.value.range.end_line;
                            if end_line != start_line {
                                expected_indents.entry(end_line).or_insert(depth);
                            }
                        }
                        _ => {}
                    }
                }
                ast::Entry::Value(val) => {
                    // ── Single-line brace spacing check ──
                    Self::check_brace_spacing_for_range_slice(
                        &val.range,
                        &val.value,
                        lines,
                        mapper,
                        diagnostics,
                    );

                    // ── Recurse into child blocks ──
                    match &val.value {
                        ast::Value::Block(inner) => {
                            Self::check_styling_ast(
                                inner,
                                lines,
                                mapper,
                                diagnostics,
                                expected_indents,
                                depth + 1,
                            );
                            let end_line = val.range.end_line;
                            if end_line != start_line {
                                expected_indents.entry(end_line).or_insert(depth);
                            }
                        }
                        ast::Value::TaggedBlock(_, inner, _) => {
                            Self::check_styling_ast(
                                inner,
                                lines,
                                mapper,
                                diagnostics,
                                expected_indents,
                                depth + 1,
                            );
                            let end_line = val.range.end_line;
                            if end_line != start_line {
                                expected_indents.entry(end_line).or_insert(depth);
                            }
                        }
                        _ => {}
                    }
                }
                ast::Entry::Comment(_, _) => {}
            }
        }
    }

    /// Check single-line brace spacing, using a pre-cached lines slice.
    ///
    /// Accepts `&[&str]` instead of `&str` to avoid O(n) `content.lines().nth()` calls.
    /// Logic is identical to the old `check_brace_spacing_for_range` which accepted
    /// `content: &str` and scanned from the start on every call.
    fn check_brace_spacing_for_range_slice(
        range: &ast::Range,
        value: &ast::Value,
        lines: &[&str],
        mapper: &RangeMapper,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        match value {
            ast::Value::Block(_) | ast::Value::TaggedBlock(_, _, _)
                if range.start_line == range.end_line =>
            {
                let line_idx = range.start_line as usize;
                if let Some(line) = lines.get(line_idx) {
                    let start = range.start_col as usize;
                    let end = range.end_col as usize;
                    if start < end && end <= line.len() {
                        let full_str = &line[start..end];
                        if let Some(brace_start_rel) = full_str.find('{') {
                            let mut needs_fix = false;
                            let mut message = "Single-line block should have exactly one space padding inside curly braces.";

                            // 1. Check space BEFORE { if it's a TaggedBlock
                            if let ast::Value::TaggedBlock(tag, _, _) = value {
                                if &full_str[tag.len()..brace_start_rel] != " " {
                                    needs_fix = true;
                                    message = "Single-line block should have exactly one space around curly braces.";
                                }
                            }

                            // 2. Check padding INSIDE
                            let block_str = &full_str[brace_start_rel..];
                            if block_str.len() >= 2 {
                                let inner = &block_str[1..block_str.len() - 1];
                                if inner.trim().is_empty() {
                                    if block_str != "{}" {
                                        needs_fix = true;
                                        message = "Empty single-line block should be '{}' without spaces.";
                                    }
                                } else {
                                    if !block_str.starts_with("{ ")
                                        || !block_str.ends_with(" }")
                                        || block_str.starts_with("{  ")
                                        || block_str.ends_with("  }")
                                    {
                                        needs_fix = true;
                                    }
                                }
                            }

                            if needs_fix {
                                diagnostics.push(Diagnostic {
                                    range: mapper.range(range),
                                    severity: Some(DiagnosticSeverity::INFORMATION),
                                    code: Some(NumberOrString::String(
                                        "styling_brace_space".to_string(),
                                    )),
                                    message: message.to_string(),
                                    source: Some("Hearts of Modding".to_string()),
                                    ..Default::default()
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Build the keyword + entity context used for semantic token resolution.
    ///
    /// Uses pre-computed static keywords (computed once at startup) merged with
    /// the current scanner entity map (updated on rescans via
    /// [`update_entity_token_context()`]).
    ///
    /// This used to rebuild the entire keyword set from scratch on every semantic
    /// token request, iterating all DashMaps — now it's just two cheap clones.
    pub(crate) fn build_semantic_token_context(&self) -> semantic_tokens::SemanticTokenContext {
        // token_keywords is ArcSwap<HashSet> — load_full() gives Arc<HashSet>.
        // entity_token_context is ArcSwap<HashMap> — load_full() gives Arc<HashMap>.
        // Both are cheap Arc clones, no deep copies of the underlying collections
        // on every keystroke.
        //
        // Equipment unit types are the exception: they are values of `type =`,
        // not definitions, so they never enter the entity map. A few dozen
        // strings rebuilt per request keeps them correct after incremental
        // edits without adding another refresh hook.
        let mut equipment_groups: HashSet<String> = HashSet::new();
        for entry in self.scanner_data.equipments.iter() {
            if let Some(ty) = entry.value().resolve().group_type.as_ref() {
                equipment_groups.insert(ty.clone());
            }
        }
        semantic_tokens::SemanticTokenContext::new(
            self.token_keywords.load_full(),
            self.entity_token_context.load_full(),
        )
        .with_equipment_groups(Arc::new(equipment_groups))
    }

    /// Refresh the scanner-derived caches used by semantic tokens.
    ///
    /// Call this after EVERY mutation of scanner data: the initial scan
    /// ([`crate::lsp::handler::Backend::initialized`]), watched-file rescans
    /// ([`crate::lsp::handler::Backend::did_change_watched_files`]), and the
    /// incremental updates in `did_change` / `did_save`. Without the incremental
    /// call sites, an entity defined or renamed in an unsaved buffer is missing
    /// from the token context until some later scan — the new name renders
    /// uncoloured, and undo restores the colour only because the stale map still
    /// holds the old name.
    ///
    /// The completion catalogue is only invalidated here (rebuilt lazily on its
    /// next request by [`ensure_completion_entity_cache`]); it is not needed for
    /// tokens and rebuilding it measured twice the cost of everything else.
    pub(crate) fn update_entity_token_context(&self) {
        let lookup = entity_lookup::EntityLookup::new(&self.scanner_data);
        let mut names = lookup.entity_names();
        // Built-in dynamic variables/arrays — data-driven from
        // `dynamic_variables_documentation.md` → `dynamic_variables` in
        // `hoi4_data.json`. Scanned `variables`/`arrays` only cover
        // mod-defined names; without this `array = faction_members` and
        // `var = stability` would stay String-coloured. User-defined names
        // win (or_insert) so a mod can shadow a builtin if it really wants.
        for (k, v) in crate::data::hoi4_data::get_dynamic_variables() {
            let kind = if v.is_array {
                entity_lookup::EntityKind::Array
            } else {
                entity_lookup::EntityKind::Variable
            };
            names.entry(k.clone()).or_insert(kind);
            // Also the lowercase key is already `k`; the docs parser
            // lowercases names, but HOI4 lookups are case-insensitive via
            // `lookup_dynamic_variable` — the semantic pass is case-sensitive
            // (`ctx.entity_names.get(s)` does an exact HashMap lookup), so we
            // keep the stored case as-is and the builtin names are lowercase
            // in docs. Most mods use lowercase anyway; a case-mismatch would
            // just stay String which is an acceptable false-negative.
        }
        self.entity_token_context.store(Arc::new(names));
        self.completion_cache_dirty.store(true, Ordering::Release);

        // Rebuild the full keyword set: base static keywords + dynamic
        // ideology-derived keywords (`<ideology>_drift`, `<ideology>_acceptance`,
        // etc.). These are modifier names that the engine generates per ideology
        // definition — they highlight as Keyword (like other modifiers) but
        // can't be in the static set because ideology names aren't known until
        // the workspace is scanned.
        let mut keywords = (*self.base_token_keywords).clone();
        for ik in build_dynamic_ideology_keywords(&self.scanner_data) {
            keywords.insert(ik);
        }
        // Same pattern for per-building construction/repair modifiers
        // (`production_speed_<building>_factor` etc.) — building names come
        // from the scan, so mod-added buildings highlight with no data change.
        for bk in build_dynamic_building_keywords(&self.scanner_data) {
            keywords.insert(bk);
        }
        self.token_keywords.store(Arc::new(keywords));
    }

    /// Completion catalogue for scanner-derived entities, rebuilt on first use
    /// after [`update_entity_token_context`] invalidated it.
    ///
    /// A racing pair of completion requests may both see the dirty flag; the
    /// loser returns the previous catalogue for one request, which is fine for a
    /// suggestion list. The next request after the rebuild gets the fresh one.
    pub(crate) fn ensure_completion_entity_cache(
        &self,
    ) -> Arc<Vec<tower_lsp_server::ls_types::CompletionItem>> {
        if self.completion_cache_dirty.swap(false, Ordering::AcqRel) {
            let cache = Arc::new(self.build_completion_entity_cache());
            self.completion_entity_cache.store(cache.clone());
            cache
        } else {
            self.completion_entity_cache.load_full()
        }
    }

    /// Rebuild the scanner-derived portion of the completion catalogue.
    /// Called whenever the entity token context is refreshed (after full scans
    /// and rescans). Static triggers/effects are not included here (the completion
    /// handler precomputes those per scope); this covers the ~20 entity DashMaps.
    fn build_completion_entity_cache(&self) -> Vec<tower_lsp_server::ls_types::CompletionItem> {
        use tower_lsp_server::ls_types::{CompletionItem, CompletionItemKind, Documentation};
        let mut items: Vec<CompletionItem> = Vec::new();
        let sd = &self.scanner_data;

        for entry in sd.scripted_triggers.iter() {
            let t = entry.value();
            items.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::EVENT),
                detail: Some("Scripted Trigger".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", t.path))),
                ..Default::default()
            });
        }
        for entry in sd.scripted_effects.iter() {
            let e = entry.value();
            items.push(CompletionItem {
                label: e.name.clone(),
                kind: Some(CompletionItemKind::EVENT),
                detail: Some("Scripted Effect".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", e.path))),
                ..Default::default()
            });
        }
        for entry in sd.ideologies.iter() {
            let i = entry.value();
            items.push(CompletionItem {
                label: i.name.clone(),
                kind: Some(CompletionItemKind::ENUM),
                detail: Some("Ideology".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", i.path))),
                ..Default::default()
            });
        }
        for entry in sd.sub_ideologies.iter() {
            let (parent, _, _) = entry.value().resolve();
            items.push(CompletionItem {
                label: entry.key().to_string(),
                kind: Some(CompletionItemKind::ENUM_MEMBER),
                detail: Some(format!("Sub-Ideology (Parent: {})", parent)),
                ..Default::default()
            });
        }
        for entry in sd.traits.iter() {
            let t = entry.value();
            items.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::INTERFACE),
                detail: Some(t.trait_type.clone()),
                documentation: Some(Documentation::String(format!("Defined in: {}", t.path))),
                ..Default::default()
            });
        }
        for entry in sd.sprites.iter() {
            let s = entry.value();
            items.push(CompletionItem {
                label: s.name.clone(),
                kind: Some(CompletionItemKind::FILE),
                detail: Some("Sprite/GFX".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", s.path))),
                ..Default::default()
            });
        }
        for entry in sd.ideas.iter() {
            let i = entry.value();
            items.push(CompletionItem {
                label: i.name.clone(),
                kind: Some(CompletionItemKind::CONSTANT),
                detail: Some(format!("Idea ({})", i.category)),
                documentation: Some(Documentation::String(format!("Defined in: {}", i.category))),
                ..Default::default()
            });
        }
        for entry in sd.abilities.iter() {
            let a = entry.value();
            items.push(CompletionItem {
                label: a.key.clone(),
                kind: Some(CompletionItemKind::FUNCTION),
                detail: Some("Leader Ability".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.achievements.iter() {
            let a = entry.value();
            items.push(CompletionItem {
                label: a.name.clone(),
                kind: Some(CompletionItemKind::EVENT),
                detail: Some("Achievement".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", a.path))),
                ..Default::default()
            });
        }
        for entry in sd.portraits.iter() {
            let p = entry.value();
            items.push(CompletionItem {
                label: p.name.clone(),
                kind: Some(CompletionItemKind::ENUM),
                detail: Some("Portrait Definition".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", p.path))),
                ..Default::default()
            });
        }
        for entry in sd.characters.iter() {
            let c = entry.value();
            items.push(CompletionItem {
                label: c.id.clone(),
                kind: Some(CompletionItemKind::STRUCT),
                detail: Some("Character".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", c.path))),
                ..Default::default()
            });
        }
        for entry in sd.ai_strategy_plans.iter() {
            let p = entry.value();
            items.push(CompletionItem {
                label: p.name.clone(),
                kind: Some(CompletionItemKind::FOLDER),
                detail: Some("AI Strategy Plan".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", p.path))),
                ..Default::default()
            });
        }
        for entry in sd.variables.iter() {
            items.push(CompletionItem {
                label: entry.key().to_string(),
                kind: Some(CompletionItemKind::VARIABLE),
                detail: Some("Variable".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.event_targets.iter() {
            items.push(CompletionItem {
                label: entry.key().to_string(),
                kind: Some(CompletionItemKind::STRUCT),
                detail: Some("Event Target".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.music_assets.iter() {
            let a = entry.value();
            items.push(CompletionItem {
                label: a.name.clone(),
                kind: Some(CompletionItemKind::FILE),
                detail: Some("Music Asset".to_string()),
                documentation: Some(Documentation::String(format!("File: {}", a.file))),
                ..Default::default()
            });
        }
        for entry in sd.music_stations.iter() {
            items.push(CompletionItem {
                label: entry.value().name.clone(),
                kind: Some(CompletionItemKind::FOLDER),
                detail: Some("Music Station".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.songs.iter() {
            items.push(CompletionItem {
                label: entry.value().name.clone(),
                kind: Some(CompletionItemKind::FILE),
                detail: Some("Song".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.sounds.iter() {
            let s = entry.value();
            items.push(CompletionItem {
                label: s.name.clone(),
                kind: Some(CompletionItemKind::FILE),
                detail: Some("Sound".to_string()),
                documentation: Some(Documentation::String(format!("File: {}", s.file))),
                ..Default::default()
            });
        }
        for entry in sd.sound_effects.iter() {
            items.push(CompletionItem {
                label: entry.value().name.clone(),
                kind: Some(CompletionItemKind::EVENT),
                detail: Some("Sound Effect".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.falloffs.iter() {
            items.push(CompletionItem {
                label: entry.value().name.clone(),
                kind: Some(CompletionItemKind::UNIT),
                detail: Some("Sound Falloff".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.sound_categories.iter() {
            items.push(CompletionItem {
                label: entry.value().name.clone(),
                kind: Some(CompletionItemKind::FOLDER),
                detail: Some("Sound Category".to_string()),
                ..Default::default()
            });
        }
        for entry in sd.technologies.iter() {
            let t = entry.value();
            items.push(CompletionItem {
                label: t.name.clone(),
                kind: Some(CompletionItemKind::METHOD),
                detail: Some("Technology".to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", t.path))),
                ..Default::default()
            });
        }
        for entry in sd.technology_tags.iter() {
            let tag = entry.value();
            let (kind, detail) = match tag.tag_kind {
                crate::scanner::technology_tags_scanner::TechnologyTagKind::Category => {
                    (CompletionItemKind::ENUM, "Technology Category")
                }
                crate::scanner::technology_tags_scanner::TechnologyTagKind::Folder => {
                    (CompletionItemKind::FOLDER, "Technology Folder")
                }
            };
            items.push(CompletionItem {
                label: tag.name.clone(),
                kind: Some(kind),
                detail: Some(detail.to_string()),
                documentation: Some(Documentation::String(format!("Defined in: {}", tag.path))),
                ..Default::default()
            });
        }
        // Unit types (common/units/*.txt)
        for entry in sd.unit_types.iter() {
            let u = entry.value();
            items.push(CompletionItem {
                label: u.name.clone(),
                kind: Some(CompletionItemKind::CLASS),
                detail: Some(format!(
                    "Unit Type ({})",
                    u.group.as_deref().unwrap_or("unknown")
                )),
                documentation: Some(Documentation::String(format!("Defined in: {}", u.path))),
                ..Default::default()
            });
        }
        items
    }
}

/// Modifier suffixes that the engine combines with ideology names to produce
/// dynamic modifier keys. Verified against vanilla game files:
/// `common/ideas/*.txt` uses `<ideology>_drift` inside idea trait modifiers,
/// `common/ideas/*.txt` uses `<ideology>_acceptance`, `<ideology>_popularity`,
/// `<ideology>_influence`, and `<ideology>_support`.
///
/// Examples from vanilla:
///   `communism_drift = 0.1`     — daily ideology drift
///   `democratic_acceptance`     — acceptance of democratic ideology
///   `neutrality_popularity`     — popularity of neutrality
///   `fascism_influence`         — influence of fascism
///   `communism_support`         — support for communism
///
/// Mods can define custom ideologies (e.g. `anarchist`, `monarchism`,
/// `absolutist`), so these modifier names must be generated dynamically from
/// the ideology scanner data rather than hardcoded.
pub(crate) const IDEOLOGY_MODIFIER_SUFFIXES: &[&str] =
    &["drift", "acceptance", "popularity", "influence", "support"];

/// Generate dynamic keyword tokens from scanned ideology names.
///
/// For each ideology found in `scanner_data.ideologies`, produces
/// `<ideology>_<suffix>` keys for every suffix in [`IDEOLOGY_MODIFIER_SUFFIXES`].
/// These are modifier names the HOI4 engine recognizes per-ideology — they
/// highlight as `Keyword` (like other modifiers) in semantic tokens.
///
/// Called from [`Backend::update_entity_token_context`] after each scan.
pub(crate) fn build_dynamic_ideology_keywords(scanner_data: &ScannerData) -> Vec<String> {
    let mut keywords = Vec::new();
    for entry in scanner_data.ideologies.iter() {
        let ideology_name = &entry.value().name;
        for suffix in IDEOLOGY_MODIFIER_SUFFIXES {
            keywords.push(format!("{}_{}", ideology_name, suffix));
        }
    }
    keywords
}

/// Per-building construction/repair modifier families.
///
/// The engine builds these modifier names from each defined building type
/// (`common/buildings/*.txt`): `production_speed_bunker_factor`,
/// `repair_speed_dockyard_factor`, `state_production_speed_air_base_factor`,
/// etc. (wiki `list-of-modifiers.md` documents them as
/// `production_speed_<building_type>_factor`-style families). Mods can define
/// custom buildings, so — like the per-ideology keywords above — these must
/// be generated dynamically from the building scanner data rather than
/// hardcoded. They highlight as `Keyword` (like other modifiers).
///
/// All four prefixes are generated for every scanned building. The wiki lists
/// `rail_way`/`supply_node` under production only, but the engine pattern is
/// per-building-type and highlighting is not a validity claim — validation
/// intentionally has no unknown-modifier diagnostic.
pub(crate) const BUILDING_MODIFIER_PREFIXES: &[&str] = &[
    "production_speed_",
    "repair_speed_",
    "state_production_speed_",
    "state_repair_speed_",
];

/// Generate dynamic keyword tokens from scanned building names.
///
/// For each building found in `scanner_data.buildings`, produces
/// `<prefix><building>_factor` keys for every prefix in
/// [`BUILDING_MODIFIER_PREFIXES`].
///
/// Called from [`Backend::update_entity_token_context`] after each scan.
pub(crate) fn build_dynamic_building_keywords(scanner_data: &ScannerData) -> Vec<String> {
    let mut keywords = Vec::new();
    for entry in scanner_data.buildings.iter() {
        let building_name = &entry.value().resolve().name;
        for prefix in BUILDING_MODIFIER_PREFIXES {
            keywords.push(format!("{prefix}{building_name}_factor"));
        }
    }
    keywords
}

/// Pre-compute the static keyword set used for semantic token resolution.
///
/// This includes: all built-in triggers, effects, modifiers, scopes,
/// and the extensive hardcoded keyword list for character definitions,
/// abilities, focuses, events, OOB, terrain, ideologies, etc.
///
/// This function is called exactly once at startup (see `main.rs`). The
/// result is stored in `Backend::token_keywords` as `ArcSwap<HashSet>`
/// so each semantic token rebuild is just a cheap `Arc::clone`.
pub(crate) fn build_static_semantic_keywords() -> HashSet<String> {
    let mut keywords = HashSet::new();

    for k in TRIGGERS.keys() {
        keywords.insert(k.to_string());
    }
    for k in EFFECTS.keys() {
        keywords.insert(k.to_string());
    }
    for k in MODIFIERS.keys() {
        keywords.insert(k.to_string());
    }
    // Definition-block names (focus, technology_folders, ...) highlight as
    // keywords too — highlighting is not an invocability claim, so the
    // trigger/effect/modifier vs definition split does not apply here. This
    // keeps highlighting identical for entries that moved out of EFFECTS.
    for k in DEFINITIONS.keys() {
        keywords.insert(k.to_string());
    }
    for k in SCOPES.iter() {
        keywords.insert(k.to_string());
        keywords.insert(k.to_ascii_lowercase());
    }

    // Everything below is vocabulary the data tables above do NOT already
    // seed. A name that lives in TRIGGERS / EFFECTS / MODIFIERS / DEFINITIONS /
    // SCOPES / keyword_block_types is inserted by the loops above and must not
    // be repeated as a literal here: a duplicate cannot add information, and it
    // rots silently when the data entry changes.

    // Add hardcoded achievement keywords
    keywords.insert("unique_id".to_string());
    keywords.insert("possible".to_string());
    keywords.insert("happened".to_string());
    keywords.insert("ribbon".to_string());
    keywords.insert("frames".to_string());
    keywords.insert("colors".to_string());
    keywords.insert("custom_achievement".to_string());
    keywords.insert("custom_ribbon".to_string());
    keywords.insert("key".to_string());

    // Character keywords
    keywords.insert("characters".to_string());
    keywords.insert("advisor".to_string());
    keywords.insert("scientist".to_string());
    keywords.insert("portraits".to_string());
    keywords.insert("traits".to_string());
    keywords.insert("gender".to_string());
    keywords.insert("instance".to_string());
    keywords.insert("idea_token".to_string());
    keywords.insert("legacy_id".to_string());
    keywords.insert("expire".to_string());
    keywords.insert("ideology".to_string());
    // Unit leader skill properties
    keywords.insert("attack_skill".to_string());
    keywords.insert("defense_skill".to_string());
    keywords.insert("planning_skill".to_string());
    keywords.insert("logistics_skill".to_string());
    keywords.insert("maneuvering_skill".to_string());
    keywords.insert("coordination_skill".to_string());
    // Scientist specialization block
    keywords.insert("skills".to_string());
    // Advisor-only property
    keywords.insert("can_be_fired".to_string());

    // Custom advancement field keywords
    keywords.insert("achievement".to_string());

    // Ability keywords
    keywords.insert("ability".to_string());
    keywords.insert("name".to_string());
    keywords.insert("type".to_string());
    keywords.insert("cost".to_string());
    keywords.insert("duration".to_string());
    keywords.insert("cooldown".to_string());
    keywords.insert("icon".to_string());
    keywords.insert("cancelable".to_string());
    keywords.insert("one_time_effect".to_string());
    keywords.insert("unit_modifiers".to_string());
    keywords.insert("ai_will_do".to_string());
    keywords.insert("add_ability".to_string());
    keywords.insert("remove_ability".to_string());

    // AI strategy plan keywords
    keywords.insert("enable".to_string());
    keywords.insert("abort".to_string());
    keywords.insert("ai_national_focuses".to_string());
    keywords.insert("focus_factors".to_string());
    keywords.insert("research".to_string());
    keywords.insert("weight".to_string());
    keywords.insert("planned_production".to_string());
    keywords.insert("technologies".to_string());

    // AI area keywords
    keywords.insert("continents".to_string());
    keywords.insert("strategic_regions".to_string());

    // Music keywords
    keywords.insert("music".to_string());
    keywords.insert("music_station".to_string());
    keywords.insert("song".to_string());
    keywords.insert("base".to_string());
    keywords.insert("factor".to_string());
    keywords.insert("add".to_string());
    keywords.insert("modifier".to_string());
    keywords.insert("volume".to_string());
    keywords.insert("file".to_string());

    // Alert container keyword (common/alerts.txt)
    keywords.insert("alerts".to_string());

    // Structural block keywords (scope filter and conditional blocks)
    keywords.insert("else".to_string());
    keywords.insert("else_if".to_string());

    // Ideology definition keywords
    keywords.insert("types".to_string());
    keywords.insert("dynamic_faction_names".to_string());
    keywords.insert("rules".to_string());
    keywords.insert("can_host_government_in_exile".to_string());
    keywords.insert("war_impact_on_world_tension".to_string());
    keywords.insert("faction_impact_on_world_tension".to_string());
    keywords.insert("can_be_boosted".to_string());
    keywords.insert("can_collaborate".to_string());
    keywords.insert("modifiers".to_string());
    keywords.insert("faction_modifiers".to_string());
    keywords.insert("hidden_modifier".to_string());
    keywords.insert("ai_democratic".to_string());
    keywords.insert("ai_communist".to_string());
    keywords.insert("ai_fascist".to_string());
    keywords.insert("ai_neutral".to_string());
    keywords.insert("ai_ideology_wanted_units_factor".to_string());
    keywords.insert("ai_give_core_state_control_threshold".to_string());
    // Rule names and sub-ideology keys come from the schema module so
    // validation, completion and highlighting share one list.
    for (k, _) in crate::data::ideology_schema::IDEOLOGY_RULES {
        keywords.insert((*k).to_string());
    }
    for (k, _) in crate::data::ideology_schema::SUB_IDEOLOGY_KEYS {
        keywords.insert((*k).to_string());
    }

    // Intelligence operation definition keywords — shared with the validator's
    // schema table so highlighting cannot drift from the allow-list.
    for (k, _, _) in crate::data::operation_schema::OPERATION_KEYS {
        keywords.insert((*k).to_string());
    }
    for (k, _, _) in crate::data::operation_schema::PHASE_ENTRY_KEYS {
        keywords.insert((*k).to_string());
    }

    // Known idea category names (game-defined, not user types)
    keywords.insert("country".to_string());
    keywords.insert("slot_ledgers".to_string());
    keywords.insert("slot".to_string());
    keywords.insert("character_slot".to_string());
    keywords.insert("designer".to_string());
    keywords.insert("use_list_view".to_string());
    keywords.insert("law".to_string());
    keywords.insert("picture".to_string());
    keywords.insert("targeted_modifier".to_string());
    keywords.insert("research_bonus".to_string());
    keywords.insert("equipment_bonus".to_string());
    keywords.insert("rule".to_string());
    keywords.insert("on_add".to_string());
    keywords.insert("on_remove".to_string());
    keywords.insert("cancel".to_string());
    keywords.insert("allowed_civil_war".to_string());
    keywords.insert("do_effect".to_string());
    keywords.insert("allowed_to_remove".to_string());
    keywords.insert("removal_cost".to_string());
    keywords.insert("level".to_string());
    keywords.insert("ledger".to_string());
    keywords.insert("hidden".to_string());
    keywords.insert("politics_tab".to_string());

    // National focus tree structure keywords (focus/shared_focus/joint_focus
    // come from the `definitions` table via the seeding loop above, not here).
    keywords.insert("focus_tree".to_string());
    keywords.insert("continuous_focus_palette".to_string());
    keywords.insert("continuous_focus_position".to_string());
    keywords.insert("initial_show_position".to_string());
    keywords.insert("shortcut".to_string());
    keywords.insert("inlay_window".to_string());
    keywords.insert("style".to_string());
    keywords.insert("search_filter_prios".to_string());

    // National focus property keywords
    keywords.insert("prerequisite".to_string());
    keywords.insert("mutually_exclusive".to_string());
    keywords.insert("bypass".to_string());
    keywords.insert("bypass_if_unavailable".to_string());
    keywords.insert("enable_automatic_bypass".to_string());
    keywords.insert("available_if_capitulated".to_string());
    keywords.insert("cancel_if_invalid".to_string());
    keywords.insert("continue_if_invalid".to_string());
    keywords.insert("historical_ai".to_string());
    keywords.insert("completion_reward".to_string());
    keywords.insert("complete_tooltip".to_string());
    keywords.insert("select_effect".to_string());
    keywords.insert("bypass_effect".to_string());
    keywords.insert("search_filters".to_string());
    keywords.insert("text_icon".to_string());
    keywords.insert("will_lead_to_war_with".to_string());
    keywords.insert("dynamic".to_string());
    keywords.insert("offset".to_string());
    keywords.insert("relative_position_id".to_string());
    keywords.insert("id".to_string());
    keywords.insert("default".to_string());
    keywords.insert("reset_on_civilwar".to_string());
    keywords.insert("target".to_string());
    keywords.insert("scroll_wheel_factor".to_string());

    // Continuous focus keywords
    keywords.insert("daily_cost".to_string());
    keywords.insert("supports_ai_strategy".to_string());
    keywords.insert("cancel_effect".to_string());

    // Joint focus keywords
    keywords.insert("joint_trigger".to_string());
    keywords.insert("completion_reward_joint_originator".to_string());
    keywords.insert("completion_reward_joint_member".to_string());

    // Focus inlay window keywords
    keywords.insert("window_name".to_string());
    keywords.insert("internal".to_string());
    keywords.insert("scripted_buttons".to_string());
    keywords.insert("scripted_images".to_string());
    keywords.insert("click_effect".to_string());

    // Style definition keywords
    keywords.insert("unavailable".to_string());
    keywords.insert("current".to_string());

    // AI strategy plan keywords
    keywords.insert("ai_strategy".to_string());

    // State definition keywords (history/states/*.txt)
    keywords.insert("manpower".to_string());
    keywords.insert("state_category".to_string());
    keywords.insert("resources".to_string());
    keywords.insert("history".to_string());
    keywords.insert("provinces".to_string());

    // State history sub-keywords
    keywords.insert("owner".to_string());
    keywords.insert("victory_points".to_string());
    keywords.insert("buildings".to_string());

    // Strategic region definition keywords (map/strategicregions/*.txt)
    keywords.insert("strategic_region".to_string());
    keywords.insert("weather".to_string());
    keywords.insert("period".to_string());
    keywords.insert("between".to_string());
    keywords.insert("no_phenomenon".to_string());
    keywords.insert("rain_light".to_string());
    keywords.insert("rain_heavy".to_string());
    keywords.insert("snow".to_string());
    keywords.insert("blizzard".to_string());
    keywords.insert("mud".to_string());
    keywords.insert("sandstorm".to_string());
    keywords.insert("arctic_water".to_string());
    keywords.insert("min_snow_level".to_string());
    keywords.insert("naval_terrain".to_string());

    // Terrain definition keywords (common/terrain/*.txt)
    keywords.insert("color".to_string());
    keywords.insert("color_ui".to_string());
    keywords.insert("terrain".to_string());
    keywords.insert("movement_cost".to_string());
    keywords.insert("is_water".to_string());
    keywords.insert("sound_type".to_string());
    keywords.insert("minimum_seazone_dominance".to_string());
    keywords.insert("combat_width".to_string());
    keywords.insert("combat_support_width".to_string());
    keywords.insert("ai_terrain_importance_factor".to_string());
    keywords.insert("match_value".to_string());
    keywords.insert("buildings_max_level".to_string());
    keywords.insert("supply_flow_penalty_factor".to_string());
    keywords.insert("units".to_string());
    keywords.insert("battle_cruiser".to_string());
    keywords.insert("battleship".to_string());
    keywords.insert("heavy_cruiser".to_string());
    keywords.insert("carrier".to_string());
    keywords.insert("destroyer".to_string());
    keywords.insert("light_cruiser".to_string());
    keywords.insert("submarine".to_string());
    keywords.insert("texture".to_string());
    keywords.insert("spawn_city".to_string());
    keywords.insert("perm_snow".to_string());

    // Balance of power definition keywords (common/bop/*.txt)
    keywords.insert("initial_value".to_string());
    keywords.insert("left_side".to_string());
    keywords.insert("right_side".to_string());
    keywords.insert("decision_category".to_string());
    keywords.insert("side".to_string());
    keywords.insert("range".to_string());
    keywords.insert("min".to_string());
    keywords.insert("max".to_string());
    keywords.insert("on_activate".to_string());
    keywords.insert("on_deactivate".to_string());

    // Event definition keywords (events/*.txt) structural — not in triggers/effects data
    keywords.insert("add_namespace".to_string());
    keywords.insert("mean_time_to_happen".to_string());
    keywords.insert("fire_only_once".to_string());
    keywords.insert("is_triggered_only".to_string());
    keywords.insert("major".to_string());
    keywords.insert("show_major".to_string());
    keywords.insert("fire_for_sender".to_string());
    keywords.insert("minor_flavor".to_string());
    keywords.insert("timeout_days".to_string());
    keywords.insert("immediate".to_string());
    keywords.insert("after".to_string());
    keywords.insert("original_recipient_only".to_string());
    keywords.insert("ai_chance".to_string());
    keywords.insert("title".to_string());
    keywords.insert("text".to_string());
    keywords.insert("tooltip".to_string());

    // Event time / delay keywords (MTTH + event firing effect)
    keywords.insert("days".to_string());
    keywords.insert("months".to_string());
    keywords.insert("years".to_string());
    keywords.insert("hours".to_string());
    keywords.insert("random_hours".to_string());
    keywords.insert("random_days".to_string());

    // Event-type-specific effect sub-keys
    keywords.insert("trigger_for".to_string());
    keywords.insert("occupied".to_string());
    keywords.insert("originator".to_string());
    keywords.insert("recipient".to_string());
    keywords.insert("set_root".to_string());
    keywords.insert("set_from".to_string());
    keywords.insert("set_from_from".to_string());

    // Bookmark definition keywords (common/bookmarks/*.txt)
    keywords.insert("bookmarks".to_string());
    keywords.insert("bookmark".to_string());
    keywords.insert("default_country".to_string());
    keywords.insert("effect".to_string());
    keywords.insert("minor".to_string());
    keywords.insert("ideas".to_string());
    keywords.insert("focuses".to_string());

    // Game rule keywords (common/game_rules/*.txt)
    keywords.insert("group".to_string());
    keywords.insert("required_dlc".to_string());
    keywords.insert("exclude_dlc".to_string());
    keywords.insert("allow_achievements".to_string());

    // Difficulty setting keywords (common/difficulty_settings/*.txt)
    keywords.insert("difficulty_settings".to_string());
    keywords.insert("difficulty_setting".to_string());
    keywords.insert("countries".to_string());
    keywords.insert("multiplier".to_string());

    // OOB (Order of Battle) keywords (history/units/*.txt)
    keywords.insert("air_wings".to_string());
    keywords.insert("amount".to_string());
    keywords.insert("instant_effect".to_string());
    keywords.insert("regiments".to_string());
    keywords.insert("support".to_string());
    keywords.insert("division_names_group".to_string());
    keywords.insert("is_locked".to_string());
    keywords.insert("force_allow_recruiting".to_string());
    keywords.insert("division_cap".to_string());
    keywords.insert("start_experience_factor".to_string());
    keywords.insert("start_equipment_factor".to_string());
    keywords.insert("force_equipment_variants".to_string());
    keywords.insert("officer".to_string());
    keywords.insert("division".to_string());
    keywords.insert("fleet".to_string());
    // `naval_base` is deliberately NOT inserted here: the same name is a
    // province building scanned as `EntityKind::Building`, so a global
    // keyword would shadow the building everywhere it appears (state
    // `buildings` blocks, `buildings_max_level`, building definitions).
    // The OOB fleet sense is keyed on the `fleet` parent in
    // `lsp/semantic_tokens.rs` instead.
    keywords.insert("task_force".to_string());
    keywords.insert("ship".to_string());
    keywords.insert("requested_factories".to_string());
    keywords.insert("efficiency".to_string());
    keywords.insert("version_name".to_string());
    keywords.insert("creator".to_string());

    // Decisions-adjacent keywords
    keywords.insert("complete_effect".to_string());
    keywords.insert("remove_effect".to_string());
    keywords.insert("timeout_effect".to_string());
    keywords.insert("days_remove".to_string());
    keywords.insert("days_re_enable".to_string());
    keywords.insert("on_map_mode".to_string());
    keywords.insert("targets".to_string());
    keywords.insert("target_trigger".to_string());
    keywords.insert("state_target".to_string());
    keywords.insert("cancel_trigger".to_string());
    keywords.insert("days_mission_timeout".to_string());
    keywords.insert("custom_cost_trigger".to_string());
    keywords.insert("custom_cost_text".to_string());
    keywords.insert("is_good".to_string());

    // Decision-category-only keys (valid on a category block, shown/hidden logic)
    keywords.insert("visible_when_empty".to_string());
    keywords.insert("scripted_gui".to_string());
    keywords.insert("on_map_area".to_string());
    keywords.insert("day_of_week".to_string());

    // lowk lazy to categorize
    keywords.insert("popularity".to_string());
    keywords.insert("ruling_party".to_string());
    keywords.insert("elections_allowed".to_string());
    keywords.insert("size".to_string());
    keywords.insert("transfer_troops".to_string());
    keywords.insert("autonomy_state".to_string());
    keywords.insert("scope".to_string());
    keywords.insert("producer".to_string());
    keywords.insert("var".to_string());
    keywords.insert("value".to_string());
    keywords.insert("fixed_random_seed".to_string());
    keywords.insert("instant_build".to_string());
    keywords.insert("add_idea".to_string());
    keywords.insert("remove_idea".to_string());
    keywords.insert("province".to_string());
    keywords.insert("build_only_on_allied".to_string());
    keywords.insert("controller_priority".to_string());
    keywords.insert("fallback".to_string());
    keywords.insert("start_province".to_string());
    keywords.insert("target_province".to_string());

    // Structural block names that carry no trigger/effect entry: a dynamic
    // modifier's `remove_trigger`, and the tooltip override every modifier
    // container accepts. Both are block keys, so they read as keywords.
    keywords.insert("remove_trigger".to_string());
    keywords.insert("custom_modifier_tooltip".to_string());

    // Structural flow control keywords (transparent blocks)
    keywords.insert("and".to_string());
    keywords.insert("or".to_string());
    keywords.insert("not".to_string());

    // Add structural block keywords from V2 data. The keyword list is a
    // superset of the scope-transparent list: `allowed` is a keyword but
    // pushes Country, so it must not be filtered through the transparency set.
    for block in crate::data::hoi4_data::get_keyword_block_types() {
        keywords.insert(block.clone());
    }

    // Additional container/structural keys used by scanner-less or
    // under-covered file families (MIO, equipment groups, scripted diplomacy,
    // modifier definitions, alerts instances, etc.). Generic assignment-key
    // fallback in semantic_tokens provides baseline highlighting; these ensure
    // top-level containers remain Keyword-typed where expected.
    for k in [
        "military_industrial_organization",
        "scripted_diplomatic_actions",
        "equipment_groups",
        "equipment_type",
        "archetype",
        "modifier_definitions",
        "color_type",
        "value_type",
        "precision",
        "postfix",
        "category",
        "on_sent_effect",
        "reject_effect",
        "send_scripted_gui",
        "show_acceptance_on_action_button",
        "requires_acceptance",
        "cost_string",
        "selectable",
        "scripted_gui",
        "mio_cat_eq_all_light_tank",
    ] {
        keywords.insert(k.to_string());
    }

    keywords
}

/// Check for duplicate modifier keys within a block of entries.
/// This was previously a method on `Backend`, now a free function called
/// by the centralized AST walker for every block entry.
pub(crate) fn check_duplicate_keys<'a>(
    entries: &[ast::Entry],
    diagnostics: &mut Vec<Diagnostic>,
    mod_maps: &DashMap<InternedStr, String>,
    source: &'a str,
    mapper: &RangeMapper,
    in_air_wings: bool,
    parent_key: Option<&'a str>,
) {
    // Currently only checks keys that are in `mod_maps` (modifier names) plus a small
    // hardcoded set of common structural keys (`name`, `id`, `icon`). All other keys
    // (e.g. arbitrary custom keys from mods) are silently allowed. To extend coverage,
    // add more entries to `COMMON_KEYS` or replace the hardcoded list with a configurable
    // set of key patterns.
    const COMMON_KEYS: [&str; 3] = ["name", "id", "icon"];

    let mut seen_keys: FxHashMap<&'a str, ast::Range> = FxHashMap::default();

    for entry in entries {
        if let ast::Entry::Assignment(ass) = entry {
            // We only care about duplicates if they are modifiers.
            // Some Paradox keys (like 'modifier = { ... }' or 'option = { ... }') are intended to be duplicates.
            // But specific engine modifiers (like 'stability_factor') should NEVER be duplicated.

            let key: &'a str = ass.key_text(source);
            let is_modifier = mod_maps.contains_key(key) || COMMON_KEYS.contains(&key);

            // Exceptions: Some effects/triggers are specifically designed to be used multiple times
            // In air_wings province blocks, 'name' keys are used to label each preceding
            // equipment type block, so duplicates are valid.
            // 'icon' is used structurally in army_icons.txt (and similar files) where
            // each `icon = { ... }` block is a separate entry keyed by list position.
            // Inside `province` blocks, `id` values are list items (provinces to apply
            // a modifier to), not genuine duplicates.
            let is_exception = key == "modifier"
                || key == "option"
                || key == "limit"
                || key == "if"
                || key == "else"
                || key == "else_if"
                || key == "variable_name"
                || key == "icon"
                || (in_air_wings && key == "name")
                || (parent_key == Some("province") && key == "id")
                || (parent_key == Some("instance") && key == "name");

            if is_modifier && !is_exception {
                if let Some(prev_range) = seen_keys.get(key) {
                    diagnostics.push(Diagnostic {
                            range: mapper.range(prev_range),
                            severity: Some(DiagnosticSeverity::WARNING),
                            code: Some(NumberOrString::String("duplicate_key".to_string())),
                            message: format!("Duplicate modifier/key '{}' detected in the same scope. The game will ignore this value and use the last one.", key),
                            source: Some("Hearts of Modding".to_string()),
                            ..Default::default()
                        });
                }

                let full_range = ast::Range {
                    start_line: ass.key_range.start_line,
                    start_col: ass.key_range.start_col,
                    end_line: ass.value.range.end_line,
                    end_col: ass.value.range.end_col,
                };
                seen_keys.insert(key, full_range);
            }
        }
    }
}

/// Check a single terrain value from definition.csv against known terrain
/// categories. Returns `Some(Diagnostic)` if the terrain is unknown.
pub(crate) fn check_province_terrain_csv(
    terrain_value: &str,
    terrain_names: &HashSet<String>,
    line: u32,
    col_start: u32,
    col_len: u32,
) -> Option<Diagnostic> {
    let lower = terrain_value.trim().to_lowercase();
    if !lower.is_empty() && !terrain_names.contains(&lower) {
        Some(Diagnostic {
            range: Range {
                start: Position {
                    line,
                    character: col_start,
                },
                end: Position {
                    line,
                    character: col_start + col_len,
                },
            },
            severity: Some(DiagnosticSeverity::WARNING),
            message: format!(
                "Unknown terrain '{}'. Terrains are defined in common/terrain/*.txt",
                lower,
            ),
            code: Some(NumberOrString::String(
                crate::validation::advanced_validation::UNKNOWN_PROVINCE_TERRAIN.to_string(),
            )),
            source: Some("Hearts of Modding".to_string()),
            ..Default::default()
        })
    } else {
        None
    }
}

/// Collect all unit type casing mismatches in the AST for bulk-fix code actions.
///
/// Walks the AST looking for `regiments = { ... }` and `support = { ... }` blocks,
/// then checks each child entry's key against the known `unit_types` DashMap.
/// When a key exists case-insensitively but with different casing, the fix
/// (key range + canonical text) is collected.
///
/// When `specific_type` is `Some(key)`, only fixes for that specific canonical
/// unit type are collected (for per-unit-type bulk fixes). When `None`, all
/// mismatches are collected.
impl Backend {
    pub(crate) fn collect_unit_type_casing_fixes(
        &self,
        entries: &[ast::Entry],
        fixes: &mut Vec<(ast::Range, String)>,
        source: &str,
        specific_type: Option<&str>,
    ) {
        for entry in entries {
            match entry {
                ast::Entry::Assignment(ass) => {
                    let key_lower = ass.key_text(source).to_ascii_lowercase();

                    // Track when we're inside regiments/support blocks
                    let in_slot = matches!(key_lower.as_str(), "regiments" | "support")
                        && matches!(
                            &ass.value.value,
                            ast::Value::Block(_) | ast::Value::TaggedBlock(..)
                        );

                    // When inside a slot block, check each child with a Block
                    // value as a unit type reference
                    if in_slot {
                        if let ast::Value::Block(inner) = &ass.value.value {
                            for child in inner {
                                if let ast::Entry::Assignment(child_ass) = child {
                                    if matches!(
                                        &child_ass.value.value,
                                        ast::Value::Block(_) | ast::Value::TaggedBlock(..)
                                    ) {
                                        let child_key = child_ass.key_text(source);

                                        // Tier 1: exact match → skip
                                        if self.scanner_data.unit_types.contains_key(child_key) {
                                            continue;
                                        }

                                        // Tier 2: case-insensitive match → fix
                                        if let Some(canonical) =
                                            crate::scanner::unit_scanner::find_canonical_unit_type(
                                                &self.scanner_data.unit_types,
                                                child_key,
                                            )
                                        {
                                            let matches_specific = specific_type
                                                .map(|s| s == canonical.as_str())
                                                .unwrap_or(true);
                                            if matches_specific {
                                                fixes
                                                    .push((child_ass.key_range.clone(), canonical));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Recurse into child blocks
                    match &ass.value.value {
                        ast::Value::Block(inner) => {
                            self.collect_unit_type_casing_fixes(
                                inner,
                                fixes,
                                source,
                                specific_type,
                            );
                        }
                        ast::Value::TaggedBlock(_, inner, _) => {
                            self.collect_unit_type_casing_fixes(
                                inner,
                                fixes,
                                source,
                                specific_type,
                            );
                        }
                        _ => {}
                    }
                }
                ast::Entry::Value(val) => match &val.value {
                    ast::Value::Block(inner) => {
                        self.collect_unit_type_casing_fixes(inner, fixes, source, specific_type);
                    }
                    ast::Value::TaggedBlock(_, inner, _) => {
                        self.collect_unit_type_casing_fixes(inner, fixes, source, specific_type);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
}

impl ValidationCtx {
    /// Create a cheap-clone handle from `&Backend`.
    pub(crate) fn from_backend(backend: &Backend) -> Self {
        Self {
            scanner_data: Arc::clone(&backend.scanner_data),
            documents: Arc::clone(&backend.documents),
            document_asts: Arc::clone(&backend.document_asts),
            document_locs: Arc::clone(&backend.document_locs),
            config: Arc::clone(&backend.config),
            workspace_roots: ArcSwap::new(backend.workspace_roots.load_full()),
        }
    }

    /// Resolve the `map/default.map` config for the workspace root that
    /// contains `uri`. Multi-root-safe: the longest matching root wins (most
    /// specific), falling back to the first root, then to the legacy server
    /// CWD (`.`) for documents outside every root (e.g. opened from elsewhere).
    pub(crate) fn map_config_for_uri(&self, uri: &str) -> crate::utils::map_config::MapConfig {
        let roots = self.workspace_roots.load();
        match crate::utils::map_config::matching_root(&roots, uri) {
            Some(root) => crate::utils::map_config::get_map_config(root),
            None => match roots.first() {
                Some(root) => crate::utils::map_config::get_map_config(root),
                None => crate::utils::map_config::get_map_config(std::path::Path::new(".")),
            },
        }
    }

    /// Parse and cache the AST for a URI. Returns (Arc<Script>, parse_errors).
    pub(crate) fn cache_ast(
        &self,
        uri: &str,
        content: &str,
    ) -> (Arc<ast::Script>, Vec<(String, ast::Range)>) {
        let (script, errors) = parser::parse_script(content);
        let script = Arc::new(script);
        self.document_asts
            .insert(uri.to_string(), (script.clone(), errors.clone()));
        (script, errors)
    }

    /// Get cached AST for a URI, or parse+cache from document text if missing.
    pub(crate) fn ensure_ast_cached(
        &self,
        uri: &str,
    ) -> Option<(Arc<ast::Script>, Vec<(String, ast::Range)>)> {
        if let Some(cached) = self.document_asts.get(uri) {
            return Some((cached.0.clone(), cached.1.clone()));
        }
        self.documents
            .get(uri)
            .map(|content| self.cache_ast(uri, &content))
    }

    /// Get the cached loc parse for `uri`, or parse fresh. Mirrors
    /// `ensure_ast_cached`'s contract: only OPEN documents are cached —
    /// unopened workspace-scan files parse fresh without caching, since no
    /// `did_close` ever evicts them.
    pub(crate) fn ensure_loc_cached(
        &self,
        uri: &str,
        content: &str,
        path: &str,
    ) -> std::sync::Arc<crate::parser::loc_parser::LocParseOutcome> {
        if let Some(cached) = self.document_locs.get(uri) {
            return cached.clone();
        }
        if !self.documents.contains_key(uri) {
            return std::sync::Arc::new(crate::parser::loc_parser::parse_loc_file(content, path));
        }
        let outcome = std::sync::Arc::new(crate::parser::loc_parser::parse_loc_file(content, path));
        self.document_locs.insert(uri.to_string(), outcome.clone());
        outcome
    }

    /// Workspace-root-relative path for `uri` in forward-slash form (URI
    /// percent-encoding resolved via `to_file_path`), or `None` when the
    /// document is outside every workspace root. Root resolution matches
    /// `map_config_for_uri` (longest containing root wins).
    pub(crate) fn workspace_relative_path(&self, uri: &Uri) -> Option<String> {
        let roots = self.workspace_roots.load();
        let root = crate::utils::map_config::matching_root(&roots, uri.as_str())?;
        let path = uri.to_file_path()?;
        relative_to_root(&path.to_string_lossy(), &root.to_string_lossy())
    }

    pub(crate) fn validate_content(
        &self,
        uri: &Uri,
        content: &str,
        skip_styling: bool,
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        let mapper = RangeMapper::new(content);

        // Skip known-ignored files: internal Paradox data, gfx/fonts credits, etc.
        if let Some(path) = uri.to_file_path() {
            if crate::utils::fs_util::is_known_ignored_file(&path) {
                return diagnostics;
            }
        }

        // Non-ASCII file name in a checksummed directory (HOM6006): the game's
        // MP checksum hashes the file list of common/, events/, history/ and
        // map/ (checksum_manifest.txt); non-ASCII names encode differently per
        // OS, so Linux and Windows players compute different checksums and MP
        // refuses. Pure URI logic — no disk access — and it covers both open
        // documents and every workspace-scanned file.
        if let Some(rel) = self.workspace_relative_path(uri) {
            if let Some(diagnostic) = non_ascii_checksum_filename_diagnostic(&rel) {
                diagnostics.push(diagnostic);
            }
        }

        // Check for .txt files in events/ subdirectories — the game does not load them
        if uri.as_str().ends_with(".txt") {
            let uri_str = uri.as_str();
            if let Some(events_pos) = uri_str.find("/events/") {
                let after_events = &uri_str[events_pos + 8..]; // skip past "/events/"
                if after_events.contains('/') {
                    diagnostics.push(tower_lsp_server::ls_types::Diagnostic {
                        range: tower_lsp_server::ls_types::Range {
                            start: tower_lsp_server::ls_types::Position {
                                line: 0,
                                character: 0,
                            },
                            end: tower_lsp_server::ls_types::Position {
                                line: 0,
                                character: 0,
                            },
                        },
                        severity: Some(tower_lsp_server::ls_types::DiagnosticSeverity::ERROR),
                        message: "Files in events/ subdirectories are not loaded by the game. \
                                  Move this file directly into events/ for it to be recognised."
                            .to_string(),
                        code: Some(tower_lsp_server::ls_types::NumberOrString::String(
                            crate::validation::advanced_validation::EVENTS_SUBDIRECTORY_FILE
                                .to_string(),
                        )),
                        source: Some("Hearts of Modding".to_string()),
                        ..Default::default()
                    });
                    return diagnostics;
                }
            }
        }

        let styling_enabled = self.config.styling_enabled();
        let mut script_opt: Option<Arc<ast::Script>> = None;
        // Map config resolved against the workspace root containing this
        // document (multi-root safe), not the server CWD.
        let map_config = self.map_config_for_uri(uri.as_str());

        if uri.as_str().ends_with(".yml") {
            self.validate_localization_content(uri, content, &mut diagnostics);
        } else if uri.as_str().ends_with("/map/supply_nodes.txt")
            || uri.as_str().ends_with("\\map\\supply_nodes.txt")
        {
            self.validate_supply_nodes_content(content, &mut diagnostics);
        } else if uri.as_str().ends_with("/map/railways.txt")
            || uri.as_str().ends_with("\\map\\railways.txt")
        {
            self.validate_railways_content(content, &mut diagnostics);
        } else if uri.as_str().ends_with("/map/buildings.txt")
            || uri.as_str().ends_with("\\map\\buildings.txt")
        {
            self.validate_map_buildings_content(content, &mut diagnostics);
        } else if uri.as_str().ends_with("/map/unitstacks.txt")
            || uri.as_str().ends_with("\\map\\unitstacks.txt")
        {
            self.validate_unitstacks_content(content, &mut diagnostics);
        } else if uri.as_str().ends_with("/map/weatherpositions.txt")
            || uri.as_str().ends_with("\\map\\weatherpositions.txt")
        {
            self.validate_weather_positions_content(content, &mut diagnostics);
        } else if uri.as_str().ends_with("adjacency_rules.txt") {
            self.validate_adjacency_rules_content(content, &mut diagnostics);
        } else if uri.as_str().ends_with(&map_config.adjacencies) {
            self.validate_adjacencies_content(content, &mut diagnostics);
        } else if uri.as_str().ends_with(&map_config.definitions) {
            self.validate_definition_content(content, &mut diagnostics);
        } else if uri.as_str().contains("/common/strategic_regions/")
            && uri.as_str().ends_with(".txt")
        {
            // Only cache the AST if the document is actively open in the editor.
            // Workspace-scanned files are parsed but NOT cached — they'd leak RAM
            // since VS Code never sends did_close for them.
            let (script, parse_errors) = if self.documents.contains_key(uri.as_str()) {
                self.ensure_ast_cached(uri.as_str())
                    .unwrap_or_else(|| self.cache_ast(uri.as_str(), content))
            } else {
                let (s, e) = parser::parse_script(content);
                (Arc::new(s), e)
            };
            for (msg, range) in &parse_errors {
                let (severity, code) = if msg.starts_with(advanced_validation::IMPLICIT_EOF_CLOSE) {
                    (
                        Some(DiagnosticSeverity::INFORMATION),
                        Some(NumberOrString::String(
                            advanced_validation::IMPLICIT_EOF_CLOSE.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::STRAY_BRACE) {
                    (
                        Some(DiagnosticSeverity::INFORMATION),
                        Some(NumberOrString::String(
                            advanced_validation::STRAY_BRACE.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::SECTION_SIGN_IN_VALUE) {
                    (
                        Some(DiagnosticSeverity::WARNING),
                        Some(NumberOrString::String(
                            advanced_validation::SECTION_SIGN_IN_VALUE.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::DOUBLE_ASSIGNMENT) {
                    (
                        Some(DiagnosticSeverity::ERROR),
                        Some(NumberOrString::String(
                            advanced_validation::DOUBLE_ASSIGNMENT.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::MALFORMED_LEADING_DOT_NUMBER) {
                    (
                        Some(DiagnosticSeverity::ERROR),
                        Some(NumberOrString::String(
                            advanced_validation::MALFORMED_LEADING_DOT_NUMBER.to_string(),
                        )),
                    )
                } else {
                    (
                        Some(DiagnosticSeverity::ERROR),
                        Some(NumberOrString::String(
                            advanced_validation::PARSE_ERROR.to_string(),
                        )),
                    )
                };
                diagnostics.push(Diagnostic {
                    range: mapper.range(range),
                    severity,
                    message: msg.clone(),
                    code,
                    source: Some("Hearts of Modding".to_string()),
                    ..Default::default()
                });
            }
            self.validate_strategic_region_content(&script, &mut diagnostics);
            self.check_semantic(&script, &mut diagnostics, styling_enabled, uri.as_str());
            script_opt = Some(script);
        } else if uri.as_str().ends_with(".csv") {
            // Do not parse other CSV files as clausewitz scripts
        } else {
            // Only cache the AST if the document is actively open in the editor.
            // Workspace-scanned files are parsed but NOT cached — they'd leak RAM
            // since VS Code never sends did_close for them.
            let (script, parse_errors) = if self.documents.contains_key(uri.as_str()) {
                self.ensure_ast_cached(uri.as_str())
                    .unwrap_or_else(|| self.cache_ast(uri.as_str(), content))
            } else {
                let (s, e) = parser::parse_script(content);
                (Arc::new(s), e)
            };
            for (msg, range) in &parse_errors {
                let (severity, code) = if msg.starts_with(advanced_validation::IMPLICIT_EOF_CLOSE) {
                    (
                        Some(DiagnosticSeverity::INFORMATION),
                        Some(NumberOrString::String(
                            advanced_validation::IMPLICIT_EOF_CLOSE.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::STRAY_BRACE) {
                    (
                        Some(DiagnosticSeverity::INFORMATION),
                        Some(NumberOrString::String(
                            advanced_validation::STRAY_BRACE.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::SECTION_SIGN_IN_VALUE) {
                    (
                        Some(DiagnosticSeverity::WARNING),
                        Some(NumberOrString::String(
                            advanced_validation::SECTION_SIGN_IN_VALUE.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::DOUBLE_ASSIGNMENT) {
                    (
                        Some(DiagnosticSeverity::ERROR),
                        Some(NumberOrString::String(
                            advanced_validation::DOUBLE_ASSIGNMENT.to_string(),
                        )),
                    )
                } else if msg.starts_with(advanced_validation::MALFORMED_LEADING_DOT_NUMBER) {
                    (
                        Some(DiagnosticSeverity::ERROR),
                        Some(NumberOrString::String(
                            advanced_validation::MALFORMED_LEADING_DOT_NUMBER.to_string(),
                        )),
                    )
                } else {
                    (
                        Some(DiagnosticSeverity::ERROR),
                        Some(NumberOrString::String(
                            advanced_validation::PARSE_ERROR.to_string(),
                        )),
                    )
                };
                diagnostics.push(Diagnostic {
                    range: mapper.range(range),
                    severity,
                    message: msg.clone(),
                    code,
                    source: Some("Hearts of Modding".to_string()),
                    ..Default::default()
                });
            }
            // Semantic validation
            self.check_semantic(&script, &mut diagnostics, styling_enabled, uri.as_str());
            script_opt = Some(script);
        }

        if styling_enabled && !skip_styling {
            let is_yaml = uri.as_str().ends_with(".yml");
            self.check_styling(
                content,
                script_opt.as_deref(),
                &mut diagnostics,
                is_yaml,
                uri.as_str(),
            );
        }

        diagnostics
    }

    fn validate_supply_nodes_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if let Ok(id) = parts[1].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: 100,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown province ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_railways_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if let Ok(num_provs) = parts[1].parse::<usize>() {
                    for j in 0..num_provs {
                        if parts.len() > 2 + j {
                            if let Ok(id) = parts[2 + j].parse::<u32>() {
                                if !provs.is_empty() && !provs.contains_key(&id) {
                                    diagnostics.push(Diagnostic {
                                        range: Range {
                                            start: Position {
                                                line: i as u32,
                                                character: 0,
                                            },
                                            end: Position {
                                                line: i as u32,
                                                character: 100,
                                            },
                                        },
                                        severity: Some(DiagnosticSeverity::WARNING),
                                        message: format!("Unknown province ID: {}", id),
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn validate_map_buildings_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let states = &self.scanner_data.states;
        for (i, line) in content.lines().enumerate() {
            if line.trim().is_empty() {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::WARNING),
                    message:
                        "Empty line in buildings.txt is counted as an error in HOI4 error logs."
                            .to_string(),
                    ..Default::default()
                });
                continue;
            }
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() >= 7 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !states.is_empty() && !states.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: parts[0].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown state ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_weather_positions_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let regions = &self.scanner_data.strategic_regions;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() >= 5 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !regions.is_empty() && !regions.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: parts[0].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown strategic region ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_unitstacks_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        for (i, line) in content.lines().enumerate() {
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() >= 7 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: 100,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown province ID: {}", id),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn validate_definition_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        // Build known terrain category names from scanned data, falling back to
        // vanilla HOI4 defaults if no mod/game terrain files were scanned.
        // This ensures province terrain validation works even without a game path.
        let terrain_names: HashSet<String> = {
            let mut names: HashSet<String> = self
                .scanner_data
                .terrain_categories
                .iter()
                .map(|entry| entry.key().to_string())
                .collect();
            if names.is_empty() {
                // Fallback: vanilla HOI4 terrain categories (stable across versions)
                names.insert("unknown".to_string());
                names.insert("ocean".to_string());
                names.insert("forest".to_string());
                names.insert("hills".to_string());
                names.insert("mountain".to_string());
                names.insert("plains".to_string());
                names.insert("urban".to_string());
                names.insert("jungle".to_string());
                names.insert("marsh".to_string());
                names.insert("desert".to_string());
                names.insert("lakes".to_string());
                names.insert("water_fjords".to_string());
                names.insert("water_shallow_sea".to_string());
                names.insert("water_deep_ocean".to_string());
            }
            names
        };

        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() < 8 {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: format!("Expected at least 8 columns, found {}", parts.len()),
                    ..Default::default()
                });
                continue;
            }

            if parts[0].parse::<u32>().is_err() {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: parts[0].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Province ID must be an integer".to_string(),
                    ..Default::default()
                });
            }

            for j in 1..=3 {
                if parts[j].parse::<u8>().is_err() {
                    let mut start_col = 0;
                    for part in parts.iter().take(j) {
                        start_col += part.len() as u32 + 1;
                    }
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: start_col,
                            },
                            end: Position {
                                line: i as u32,
                                character: start_col + parts[j].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "Color component must be an integer between 0 and 255".to_string(),
                        ..Default::default()
                    });
                }
            }

            let p_type = parts[4].trim();
            if p_type != "land" && p_type != "sea" && p_type != "lake" {
                let mut start_col = 0;
                for part in parts.iter().take(4) {
                    start_col += part.len() as u32 + 1;
                }
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: i as u32,
                            character: start_col + parts[4].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Province type must be 'land', 'sea', or 'lake'".to_string(),
                    ..Default::default()
                });
            }

            let coastal = parts[5].trim();
            if coastal != "true" && coastal != "false" {
                let mut start_col = 0;
                for part in parts.iter().take(5) {
                    start_col += part.len() as u32 + 1;
                }
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: i as u32,
                            character: start_col + parts[5].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Coastal status must be 'true' or 'false'".to_string(),
                    ..Default::default()
                });
            }

            if parts[7].parse::<u32>().is_err() {
                let mut start_col = 0;
                for part in parts.iter().take(7) {
                    start_col += part.len() as u32 + 1;
                }
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: i as u32,
                            character: start_col + parts[7].len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: "Continent must be an integer".to_string(),
                    ..Default::default()
                });
            }

            // Validate terrain column (parts[6]) against known terrain categories
            if let Some(diag) = check_province_terrain_csv(
                parts[6],
                &terrain_names,
                i as u32,
                {
                    let mut col = 0;
                    for part in parts.iter().take(6) {
                        col += part.len() as u32 + 1;
                    }
                    col
                },
                parts[6].len() as u32,
            ) {
                diagnostics.push(diag);
            }
        }
    }

    fn validate_adjacencies_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        let rules = &self.scanner_data.adjacency_rules;
        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("From;To;") {
                continue;
            }
            let parts: Vec<&str> = trimmed.split(';').collect();
            if parts.first().map(|p| p.trim()) == Some("-1") {
                continue;
            }
            if parts.len() < 9 {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: i as u32,
                            character: 0,
                        },
                        end: Position {
                            line: i as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    message: format!("Expected at least 9 columns, found {}", parts.len()),
                    ..Default::default()
                });
                continue;
            }

            if parts.len() >= 9 {
                if let Ok(id) = parts[0].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: parts[0].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown start province ID: {}", id),
                            ..Default::default()
                        });
                    }
                } else {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: 0,
                            },
                            end: Position {
                                line: i as u32,
                                character: parts[0].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "Start province ID must be an integer".to_string(),
                        ..Default::default()
                    });
                }

                let p1_len = parts[0].len() as u32 + 1;
                if let Ok(id) = parts[1].parse::<u32>() {
                    if !provs.is_empty() && !provs.contains_key(&id) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: p1_len,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: p1_len + parts[1].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown end province ID: {}", id),
                            ..Default::default()
                        });
                    }
                } else {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: p1_len,
                            },
                            end: Position {
                                line: i as u32,
                                character: p1_len + parts[1].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "End province ID must be an integer".to_string(),
                        ..Default::default()
                    });
                }

                let mut p3_col = 0;
                for part in parts.iter().take(3) {
                    p3_col += part.len() as u32 + 1;
                }
                if let Ok(id) = parts[3].parse::<i32>() {
                    if id > 0 && !provs.is_empty() && !provs.contains_key(&(id as u32)) {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: p3_col,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: p3_col + parts[3].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Unknown through province ID: {}", id),
                            ..Default::default()
                        });
                    }

                    if parts[2].eq_ignore_ascii_case("sea") && id <= 0 {
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: p3_col,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: p3_col + parts[3].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::HINT),
                            message: "Sea adjacencies usually require a Through province unless they directly border.".to_string(),
                            ..Default::default()
                        });
                    }
                } else if !parts[3].trim().is_empty() {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: p3_col,
                            },
                            end: Position {
                                line: i as u32,
                                character: p3_col + parts[3].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        message: "Through province ID must be an integer".to_string(),
                        ..Default::default()
                    });
                }

                // Check coords
                for j in 4..=7 {
                    if !parts[j].trim().is_empty() && parts[j].parse::<i32>().is_err() {
                        let mut start_col = 0;
                        for part in parts.iter().take(j) {
                            start_col += part.len() as u32 + 1;
                        }
                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: i as u32,
                                    character: start_col,
                                },
                                end: Position {
                                    line: i as u32,
                                    character: start_col + parts[j].len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::ERROR),
                            message: "Coordinate must be an integer".to_string(),
                            ..Default::default()
                        });
                    }
                }

                let p8_col = {
                    let mut c = 0;
                    for part in parts.iter().take(8) {
                        c += part.len() as u32 + 1;
                    }
                    c
                };
                let rule_name = parts[8].trim();
                if !rule_name.is_empty() && !rules.is_empty() && !rules.contains_key(rule_name) {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: i as u32,
                                character: p8_col,
                            },
                            end: Position {
                                line: i as u32,
                                character: p8_col + parts[8].len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::WARNING),
                        message: format!("Unknown adjacency rule: {}", rule_name),
                        ..Default::default()
                    });
                }
            }
        }
    }

    fn validate_adjacency_rules_content(&self, content: &str, diagnostics: &mut Vec<Diagnostic>) {
        let provs = &self.scanner_data.provinces;
        let (script, errors) = parser::parse_script(content);
        let mapper = RangeMapper::new(content);
        for (msg, range) in errors {
            diagnostics.push(Diagnostic {
                range: mapper.range(&range),
                severity: Some(DiagnosticSeverity::ERROR),
                message: msg,
                ..Default::default()
            });
        }

        for entry in script.entries {
            if let ast::Entry::Assignment(ass) = entry {
                if ass.key_text(content).eq_ignore_ascii_case("adjacency_rule") {
                    if let ast::Value::Block(rule_entries) = &ass.value.value {
                        for rule_entry in rule_entries {
                            if let ast::Entry::Assignment(r_ass) = rule_entry {
                                if r_ass
                                    .key_text(content)
                                    .eq_ignore_ascii_case("required_provinces")
                                {
                                    if let ast::Value::Block(prov_entries) = &r_ass.value.value {
                                        for p_entry in prov_entries {
                                            if let ast::Entry::Value(p_val) = p_entry {
                                                if let ast::Value::Number(n) = &p_val.value {
                                                    let prov_id = *n as u32;
                                                    if !provs.is_empty()
                                                        && !provs.contains_key(&prov_id)
                                                    {
                                                        diagnostics.push(Diagnostic {
                                                            range: mapper.range(&p_val.range),
                                                            severity: Some(
                                                                DiagnosticSeverity::WARNING,
                                                            ),
                                                            message: format!(
                                                                "Unknown province ID: {}",
                                                                prov_id
                                                            ),
                                                            ..Default::default()
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn validate_strategic_region_content(
        &self,
        script: &ast::Script,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let provs = &self.scanner_data.provinces;
        let mapper = RangeMapper::new(&script.source);

        for entry in &script.entries {
            if let ast::Entry::Assignment(ass) = entry {
                if ass
                    .key_text(&script.source)
                    .eq_ignore_ascii_case("strategic_region")
                {
                    if let ast::Value::Block(region_entries) = &ass.value.value {
                        for region_entry in region_entries {
                            if let ast::Entry::Assignment(r_ass) = region_entry {
                                if r_ass
                                    .key_text(&script.source)
                                    .eq_ignore_ascii_case("provinces")
                                {
                                    if let ast::Value::Block(prov_entries) = &r_ass.value.value {
                                        for prov_entry in prov_entries {
                                            if let ast::Entry::Value(val) = prov_entry {
                                                if let ast::Value::Number(id) = &val.value {
                                                    let id_u32 = *id as u32;
                                                    if !provs.is_empty()
                                                        && !provs.contains_key(&id_u32)
                                                    {
                                                        diagnostics.push(Diagnostic {
                                                            range: mapper.range(&val.range),
                                                            severity: Some(
                                                                DiagnosticSeverity::WARNING,
                                                            ),
                                                            message: format!(
                                                                "Unknown province ID: {}",
                                                                id_u32
                                                            ),
                                                            ..Default::default()
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    } else if let ast::Value::TaggedBlock(_, prov_entries, _) =
                                        &r_ass.value.value
                                    {
                                        for prov_entry in prov_entries {
                                            if let ast::Entry::Value(val) = prov_entry {
                                                if let ast::Value::Number(id) = &val.value {
                                                    let id_u32 = *id as u32;
                                                    if !provs.is_empty()
                                                        && !provs.contains_key(&id_u32)
                                                    {
                                                        diagnostics.push(Diagnostic {
                                                            range: mapper.range(&val.range),
                                                            severity: Some(
                                                                DiagnosticSeverity::WARNING,
                                                            ),
                                                            message: format!(
                                                                "Unknown province ID: {}",
                                                                id_u32
                                                            ),
                                                            ..Default::default()
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn validate_localization_content(
        &self,
        uri: &Uri,
        content: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let path_str = uri
            .to_file_path()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // Use the shared loc parse cache (populated by did_open/did_change/
        // did_save) instead of re-parsing the whole .yml on every validation.
        let cached = self.ensure_loc_cached(uri.as_str(), content, &path_str);
        let (parsed, loc_diagnostics_structural, doc_lang) = (&cached.0, &cached.1, &cached.2);
        let mapper = RangeMapper::new(content);
        let doc_lang_str = doc_lang.clone().unwrap_or_else(|| "unknown".to_string());
        let event_targets = &self.scanner_data.event_targets;
        let scripted_locs = &self.scanner_data.scripted_locs;
        let color_codes = &self.scanner_data.color_codes;
        let dups = &self.scanner_data.duplicated_loc_keys;
        let game_loc_keys = &self.scanner_data.game_loc_keys;

        // BOM problems (zero or multiple UTF-8 BOMs) are only detectable on
        // raw disk bytes — the scan/did_save paths maintain the set. Emit one
        // file-level warning; the editor cannot show where a second BOM ends
        // because VS Code hides it, so line 0 col 0 is the anchor.
        let path_norm = crate::scanner::incremental_scanner::index_key(&path_str);
        if self.scanner_data.bom_issue_loc_files.contains(&path_norm) {
            diagnostics.push(Diagnostic {
                range: tower_lsp_server::ls_types::Range {
                    start: tower_lsp_server::ls_types::Position { line: 0, character: 0 },
                    end: tower_lsp_server::ls_types::Position { line: 0, character: 1 },
                },
                severity: Some(DiagnosticSeverity::ERROR),
                message: "Localization file must start with EXACTLY ONE UTF-8 BOM. \
                          The on-disk file has none (game may not load these strings) \
                          or has several (stray invisible characters corrupt the language header). \
                          Re-save with encoding 'UTF-8 with BOM' after removing any extra BOM bytes."
                    .to_string(),
                code: Some(NumberOrString::String(
                    crate::validation::advanced_validation::LOC_BOM_ISSUE.to_string(),
                )),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }

        // Add structural diagnostics
        // (d is a &LocDiagnostic from the shared cache — clone the owned fields)
        for d in loc_diagnostics_structural {
            diagnostics.push(Diagnostic {
                range: mapper.range(&d.range),
                severity: Some(match d.severity {
                    ast::DiagnosticSeverity::Error => DiagnosticSeverity::ERROR,
                    ast::DiagnosticSeverity::Warning => DiagnosticSeverity::WARNING,
                    ast::DiagnosticSeverity::Information => DiagnosticSeverity::INFORMATION,
                    ast::DiagnosticSeverity::Hint => DiagnosticSeverity::HINT,
                }),
                message: d.message.clone(),
                code: d.code.clone().map(NumberOrString::String),
                source: Some("Hearts of Modding".to_string()),
                tags: if d.tags.is_empty() {
                    None
                } else {
                    Some(d.tags.iter().map(ast_tag_to_lsp).collect())
                },
                related_information: if d.related_information.is_empty() {
                    None
                } else {
                    Some(
                        d.related_information
                            .iter()
                            .map(ast_related_info_to_lsp)
                            .collect(),
                    )
                },
                ..Default::default()
            });
        }

        // Pre-build these sets once before the entry loop instead of rebuilding
        // them on every iteration (1280 × 610 = 780k+ DashMap lookups per file).
        let color_code_set: std::collections::HashSet<String> =
            color_codes.iter().map(|e| e.key().to_string()).collect();
        // Union country tags with tag-alias keys (SOU, SPA, ...) so loc scopes
        // like [SOU.GetAdjective] validate. See R4-1.
        let mut country_tag_set: std::collections::HashSet<String> = self
            .scanner_data
            .country_tags
            .iter()
            .map(|e| e.key().to_string())
            .collect();
        for e in self.scanner_data.tag_aliases.iter() {
            country_tag_set.insert(e.key().to_string());
        }

        for entry in parsed.values() {
            // No yield needed: workspace scans run on Rayon's dedicated pool,
            // so the LSP runtime never blocks during large loc files.

            // Check for unnecessary version numbers is disabled by default:
            // `:0` is the canonical "new/updated" marker used by Paradox's
            // translation pipeline, so flagging every `:0` is noise (R4-3).
            let _ = entry;

            let loc_diagnostics = loc_parser::validate_loc_string(
                entry,
                event_targets,
                scripted_locs,
                &color_code_set,
                &country_tag_set,
                &self.scanner_data.characters,
            );
            for d in loc_diagnostics {
                diagnostics.push(Diagnostic {
                    range: mapper.range(&d.range),
                    severity: Some(match d.severity {
                        ast::DiagnosticSeverity::Error => DiagnosticSeverity::ERROR,
                        ast::DiagnosticSeverity::Warning => DiagnosticSeverity::WARNING,
                        ast::DiagnosticSeverity::Information => DiagnosticSeverity::INFORMATION,
                        ast::DiagnosticSeverity::Hint => DiagnosticSeverity::HINT,
                    }),
                    message: d.message,
                    code: d.code.map(NumberOrString::String),
                    source: Some("Hearts of Modding".to_string()),
                    tags: if d.tags.is_empty() {
                        None
                    } else {
                        Some(d.tags.iter().map(ast_tag_to_lsp).collect())
                    },
                    related_information: if d.related_information.is_empty() {
                        None
                    } else {
                        Some(
                            d.related_information
                                .iter()
                                .map(ast_related_info_to_lsp)
                                .collect(),
                        )
                    },
                    ..Default::default()
                });
            }

            // Check for duplicated localization keys across files
            let is_duplicated = dups.contains(&(doc_lang_str.clone().into(), entry.key.clone()));

            if is_duplicated {
                // If the key exists in the vanilla game's localization files,
                // it's an intentional override — no warning needed.
                let is_game_override =
                    game_loc_keys.contains(&(doc_lang_str.clone().into(), entry.key.clone()));

                if !is_game_override {
                    let loc_map = &self.scanner_data.localization;
                    let mut is_intentional_override = false;
                    if entry.path.contains("replace") {
                        is_intentional_override = true;
                    } else if let Some(existing) = loc_map.get(&entry.key) {
                        if existing.path.contains("replace") {
                            is_intentional_override = true;
                        }
                    }

                    if !is_intentional_override {
                        diagnostics.push(Diagnostic {
                            range: mapper.range(&entry.range),
                            severity: Some(DiagnosticSeverity::WARNING),
                            message: format!("Duplicate localization key found: '{}'. The game will only use one of them unless one is in a 'replace' folder.", entry.key),
                            source: Some("Hearts of Modding".to_string()),
                            code: Some(NumberOrString::String("duplicate_loc_key".to_string())),
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }

    fn check_styling(
        &self,
        content: &str,
        script_opt: Option<&ast::Script>,
        diagnostics: &mut Vec<Diagnostic>,
        is_yaml: bool,
        uri: &str,
    ) {
        // Pre-cache lines for O(1) index lookups — avoids content.lines().nth() O(n) scans
        // that were the main performance bottleneck in styling checks on large files.
        let lines: Vec<&str> = content.lines().collect();

        if !content.is_empty()
            && !content.ends_with('\n')
            && !content.ends_with("\r\n")
            && !uri.ends_with("map/buildings.txt")
        {
            let line_count = lines.len();
            let last_line = lines.last().copied().unwrap_or("");
            let line_idx = if line_count > 0 {
                line_count as u32 - 1
            } else {
                0
            };
            diagnostics.push(Diagnostic {
                range: Range {
                    start: Position {
                        line: line_idx,
                        character: last_line.len() as u32,
                    },
                    end: Position {
                        line: line_idx,
                        character: last_line.len() as u32,
                    },
                },
                severity: Some(DiagnosticSeverity::INFORMATION),
                code: Some(NumberOrString::String("styling_eof_newline".to_string())),
                message: "File should end with an empty newline.".to_string(),
                source: Some("Hearts of Modding".to_string()),
                ..Default::default()
            });
        }

        // Combined AST walk: indentations, single-line braces, assignment spacing.
        // Replaces 3 separate recursive walks (compute_expected_indentations,
        // check_single_line_braces, check_assignment_spacing) with a single traversal.
        // Also passes the pre-cached lines slice so helpers get O(1) line lookups.
        let mut expected_indents = HashMap::new();
        let mapper = RangeMapper::new(content);
        if let Some(script) = script_opt {
            Backend::check_styling_ast(
                &script.entries,
                &lines,
                &mapper,
                diagnostics,
                &mut expected_indents,
                0,
            );
        }

        for (line_idx, line) in lines.iter().enumerate() {
            // Skip styling checks for CSV files as they have their own formatting rules
            if uri.ends_with(".csv") {
                continue;
            }
            // 1. Trailing whitespace
            if line.ends_with(' ') || line.ends_with('\t') {
                let trimmed_len = line.trim_end().len();
                let start_col = utf16_len(&line[..trimmed_len]);
                let end_col = utf16_len(line);
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: line_idx as u32,
                            character: start_col,
                        },
                        end: Position {
                            line: line_idx as u32,
                            character: end_col,
                        },
                    },
                    severity: Some(DiagnosticSeverity::INFORMATION),
                    code: Some(NumberOrString::String("styling_trailing".to_string())),
                    message: "Trailing whitespace detected.".to_string(),
                    source: Some("Hearts of Modding".to_string()),
                    ..Default::default()
                });
            }

            // 2. Indentation consistency
            let leading = line
                .chars()
                .take_while(|c| c.is_whitespace())
                .collect::<String>();
            if line.trim().is_empty() {
                continue; // Skip empty lines for indentation checking
            }

            // For YAML localization files, allow flexible indentation after the first tab
            if is_yaml {
                // Skip header line (l_english:)
                let trimmed = line.trim();
                if trimmed.starts_with("l_") && trimmed.contains(':') {
                    continue;
                }

                // Skip comments
                if trimmed.starts_with('#') {
                    continue;
                }

                // For content lines, require at least one tab at the start
                if !leading.is_empty() && !leading.starts_with('\t') {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_idx as u32,
                                character: 0,
                            },
                            end: Position {
                                line: line_idx as u32,
                                character: leading.len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::INFORMATION),
                        code: Some(NumberOrString::String("styling_indent".to_string())),
                        message: "Localization entries must start with at least one tab."
                            .to_string(),
                        source: Some("Hearts of Modding".to_string()),
                        ..Default::default()
                    });
                }
                // Allow any additional indentation after the first tab for cosmetic alignment
            } else {
                // Regular script files: strict tab-only indentation
                if let Some(&expected_tabs) = expected_indents.get(&(line_idx as u32)) {
                    let expected_str = "\t".repeat(expected_tabs);
                    if leading != expected_str {
                        let mut data = serde_json::Map::new();
                        data.insert(
                            "expected_tabs".to_string(),
                            serde_json::Value::Number(expected_tabs.into()),
                        );

                        diagnostics.push(Diagnostic {
                            range: Range {
                                start: Position {
                                    line: line_idx as u32,
                                    character: 0,
                                },
                                end: Position {
                                    line: line_idx as u32,
                                    character: leading.len() as u32,
                                },
                            },
                            severity: Some(DiagnosticSeverity::INFORMATION),
                            code: Some(NumberOrString::String("styling_indent".to_string())),
                            message: format!(
                                "Inconsistent indentation. Expected {} tab(s).",
                                expected_tabs
                            ),
                            source: Some("Hearts of Modding".to_string()),
                            data: Some(serde_json::Value::Object(data)),
                            ..Default::default()
                        });
                    }
                } else if leading.contains(' ') {
                    // Fallback if line wasn't in AST (e.g. unparsed strings or comments)
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_idx as u32,
                                character: 0,
                            },
                            end: Position {
                                line: line_idx as u32,
                                character: leading.len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::INFORMATION),
                        code: Some(NumberOrString::String("styling_indent".to_string())),
                        message: "Spaces used in indentation. Please use tabs.".to_string(),
                        source: Some("Hearts of Modding".to_string()),
                        ..Default::default()
                    });
                }
            }
        }
    }

    fn check_semantic(
        &self,
        script: &ast::Script,
        diagnostics: &mut Vec<Diagnostic>,
        styling_enabled: bool,
        uri: &str,
    ) {
        let loc = &self.scanner_data.localization;
        let st = &self.scanner_data.scripted_triggers;
        let se = &self.scanner_data.scripted_effects;
        let id = &self.scanner_data.ideologies;
        let sid = &self.scanner_data.sub_ideologies;
        let tr = &self.scanner_data.traits;
        let sp = &self.scanner_data.sprites;
        let ids = &self.scanner_data.ideas;
        let provs = &self.scanner_data.provinces;
        let mod_maps = &self.scanner_data.modifier_mappings;
        let ig_loc = self.config.ignored_loc_regex();
        let buildings = &self.scanner_data.buildings;
        let resources = &self.scanner_data.resources;
        let state_categories = &self.scanner_data.state_categories;
        let s_effects = &self.scanner_data.sound_effects;
        let ct = &self.scanner_data.country_tags;

        let mut comments = Vec::new();
        for entry in &script.entries {
            if let ast::Entry::Comment(c, r) = entry {
                comments.push((*c, r.clone()));
            }
        }

        // Detect file type from URI for scope inference (shared with hover/completion).
        let initial_scope = scope::initial_scope_for_uri(uri);

        let game_path = self.config.game_path();

        // Load workspace roots for texture path resolution (wait-free read;
        // written once at startup in initialize)
        let workspace_roots = self.workspace_roots.load();
        let range_mapper = RangeMapper::new(&script.source);

        // Build validation context
        let ctx = ValidationContext {
            uri,
            source: &script.source,
            range_mapper: &range_mapper,
            loc,
            scripted_triggers: st,
            scripted_effects: se,
            ideologies: id,
            sub_ideologies: sid,
            traits: tr,
            sprites: sp,
            ideas: ids,
            characters: &self.scanner_data.characters,
            provinces: provs,
            modifier_mappings: mod_maps,
            ignored_loc_regex: &ig_loc,
            comments: &comments,
            sound_effects: s_effects,
            country_tags: ct,
            tag_aliases: &self.scanner_data.tag_aliases,
            buildings,
            resources,
            state_categories,
            continents: &self.scanner_data.continents,
            strategic_regions: &self.scanner_data.strategic_regions,
            states: &self.scanner_data.states,
            terrain_categories: &self.scanner_data.terrain_categories,
            abilities: &self.scanner_data.abilities,
            ace_modifiers: &self.scanner_data.ace_modifiers,
            game_path,
            styling_enabled,
            scope_validation_enabled: self.config.scope_validation_enabled(),
            workspace_roots: &workspace_roots,
            unit_types: &self.scanner_data.unit_types,
            event_targets: &self.scanner_data.event_targets,
            variables: &self.scanner_data.variables,
            arrays: &self.scanner_data.arrays,
            event_namespaces: &self.scanner_data.event_namespaces,
            events: &self.scanner_data.events,
            decisions: &self.scanner_data.decisions,
            decision_categories: &self.scanner_data.decision_categories,
            operation_phases: &self.scanner_data.operation_phases,
            operation_tokens: &self.scanner_data.operation_tokens,
        };

        // ── AST visitors (single traversal, replaces per-rule recursion) ──
        let mut visitors: Vec<Box<dyn rules::visitor::AstVisitor>> = vec![
            rules::buildings::BuildingRule::visitor(),
            rules::portraits::PortraitRule::visitor(),
            rules::characters::CharacterRule::visitor(),
            rules::abilities::AbilityRule::visitor(),
            rules::aces::AceVisitor::visitor(),
            rules::ai_areas::AiAreaRule::visitor(uri),
            rules::provinces::ProvinceRule::vp_visitor(),
            rules::state_definitions::StateDefinitionRule::map_visitor(uri),
            rules::strategic_regions::StrategicRegionRule::visitor(uri),
            rules::oob_regiments::OobRegimentVisitor::visitor(),
            rules::events::EventValidationRule::visitor(),
            rules::decisions::DecisionsRule::visitor(),
            rules::ideologies::IdeologyVisitor::visitor(),
            rules::ideologies::IdeologyDefinitionVisitor::visitor(uri),
            rules::modifier_usage::ModifierUsageVisitor::visitor(),
        ];

        // Rules that still use check_assignment / check_block
        let rules: Vec<Box<dyn ValidationRule>> = vec![
            Box::new(rules::achievements::AchievementRule),
            Box::new(rules::abilities::AbilityRule),
            Box::new(rules::country_tags::CountryTagRule),
            Box::new(rules::country_metadata::CountryMetadataRule),
            Box::new(rules::focus_search_filters::FocusSearchFilterRule),
            Box::new(rules::focus_cost::FocusCostRule),
            Box::new(rules::ideologies::IdeologyRule),
            Box::new(rules::ideas::IdeaRule),
            Box::new(rules::localization::LocalizationRule),
            Box::new(rules::provinces::ProvinceRule),
            Box::new(rules::sounds::SoundRule),
            Box::new(rules::sprites::SpriteRule),
            Box::new(rules::on_actions::OnActionsRule),
            Box::new(rules::state_definitions::StateDefinitionRule),
            Box::new(rules::terrains::TerrainRule),
            Box::new(rules::traits::TraitRule),
            Box::new(rules::events::EventValidationRule),
            Box::new(rules::decisions::DecisionsRule),
            Box::new(rules::operations::OperationDefinitionRule),
            Box::new(rules::v2_scope::V2ScopeRule),
            Box::new(rules::leader_role_skills::LeaderRoleSkillRule),
            // Variable/flag/array validation (Layer 1)
            Box::new(rules::variables::VariableRuleState::new(
                &self.scanner_data.variables,
                &self.scanner_data.arrays,
                &self.scanner_data.event_targets,
            )),
        ];

        // Block-level rules: top-level entries only, NO recursion.
        // Rules that did their own recursion (BuildingRule, PortraitRule, etc.)
        // have been converted to AstVisitor and have empty check_block.
        for rule in &rules {
            rule.check_block(&script.entries, &ctx, diagnostics);
        }

        // ── One AST traversal ──
        // This single walk replaces the old per-rule recursive pattern:
        // check_block (with internal recursion) × N rules
        // + check_entry_semantic (with inline recursion)
        // + check_value_semantic (with recursive entry calls)
        //
        // Now: 1 traversal, N visitor hooks + M check_assignment calls.
        rules::visitor::walk_script(
            &script.entries,
            &mut visitors,
            &rules,
            &ctx,
            diagnostics,
            initial_scope,
            false,
        );

        // Texture file path validation for .gfx and .gui files
        if uri.ends_with(".gfx") || uri.ends_with(".gui") {
            if let Ok(url) = uri.parse::<Uri>() {
                if let Some(gfx_path) = url.to_file_path() {
                    let gfx_rule = rules::gfx_textures::GfxTextureRule::new(&gfx_path);
                    gfx_rule.validate(&script.entries, &ctx, diagnostics);
                }
            }
        }
    }
}

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;
use rustc_hash::FxHashMap;

use dashmap::DashMap;
use tower_lsp_server::Client;
use tower_lsp_server::ls_types::*;

use crate::config::Config;
use crate::data::interner::InternedStr;
use crate::data::scanner_data::ScannerData;
use crate::lsp::semantic_tokens;
use crate::parser::ast;
use crate::parser::parser;
use crate::utils::lsp_convert::RangeMapper;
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
    /// Shared per-URI document state (buffers, AST/loc caches, parse cancel
    /// tokens). `Backend` derefs to it, so `self.documents`,
    /// `self.ensure_ast_cached`, `self.get_or_parse_ast` keep their call shapes.
    pub(crate) doc_store: Arc<crate::document::DocumentStore>,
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
    /// Scanner-derived semantic context: token keywords, entity-name map and
    /// the lazy completion-entity catalogue. Reached through thin `Backend`
    /// wrappers (`update_entity_token_context`, `build_semantic_token_context`,
    /// `ensure_completion_entity_cache`).
    pub(crate) semantic: crate::semantic_context::SemanticContext,
    /// URIs with outstanding non-empty diagnostics published by the last
    /// workspace scan. The next scan publishes `[]` for members that come back
    /// clean — or vanish from the scan entirely (deleted/unreadable) — so
    /// errors fixed outside the editor (git checkout, find-and-replace,
    /// dependency fixes) actually clear for unopened files. Drained the same
    /// way when the workspace scan is toggled off.
    /// Diagnostic publication + workspace-problem bookkeeping (publish/clear transitions).
    pub(crate) diagnostics: crate::lsp::diagnostics_service::DiagnosticsService,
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
        let diagnostics = crate::lsp::diagnostics_service::DiagnosticsService::new(client.clone());
        Backend {
            client,
            diagnostics,
            doc_store: Arc::new(crate::document::DocumentStore::new()),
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
            semantic: crate::semantic_context::SemanticContext::new(base_keywords),
        }
    }
}

impl std::ops::Deref for Backend {
    type Target = crate::document::DocumentStore;

    fn deref(&self) -> &crate::document::DocumentStore {
        self.doc_store.as_ref()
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
    pub(crate) doc_store: Arc<crate::document::DocumentStore>,
    pub(crate) config: Arc<Config>,
    pub(crate) workspace_roots: ArcSwap<Vec<std::path::PathBuf>>,
}

impl std::ops::Deref for ValidationCtx {
    type Target = crate::document::DocumentStore;

    fn deref(&self) -> &crate::document::DocumentStore {
        self.doc_store.as_ref()
    }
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
        let previous: HashSet<String> = self.diagnostics.marked_uris();
        for uri_str in cleared_problem_uris(&previous, &current_problems) {
            self.diagnostics
                .clear_workspace_problem(&uri_str, &self.documents)
                .await;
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
            if !self
                .diagnostics
                .publish_workspace_result(uri.clone(), diags.clone(), &self.documents)
                .await
            {
                continue;
            }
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
            if !self
                .diagnostics
                .publish_workspace_result(uri, diagnostics, &self.documents)
                .await
            {
                continue;
            }
            // Same throttle as the scan: let VS Code drain its socket.
            if i > 0 && i % 100 == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
    }

    pub(crate) async fn validate_document(&self, uri: Uri) {
        let content = match self.documents.get(uri.as_str()) {
            Some(c) => c.value().clone(),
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

        self.diagnostics
            .publish_open_document(uri, diagnostics)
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
    pub(crate) fn check_styling_ast(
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
}

impl Backend {
    /// Build the keyword + entity context used for semantic token resolution.
    ///
    /// Delegates to [`crate::semantic_context::SemanticContext`]; cheap Arc
    /// clones of the keyword set and entity map, plus freshly collected
    /// equipment group type names.
    pub(crate) fn build_semantic_token_context(&self) -> semantic_tokens::SemanticTokenContext {
        self.semantic.build_token_context(&self.scanner_data)
    }

    /// Refresh the scanner-derived caches used by semantic tokens and the
    /// completion catalogue. Call after EVERY mutation of scanner data (initial
    /// scan, watched-file rescans, incremental did_change/did_save updates).
    pub(crate) fn update_entity_token_context(&self) {
        self.semantic.update_from_scan(&self.scanner_data);
    }

    /// Completion catalogue for scanner-derived entities, rebuilt lazily on
    /// the first request after [`update_entity_token_context`] invalidated it.
    pub(crate) fn ensure_completion_entity_cache(
        &self,
    ) -> Arc<Vec<tower_lsp_server::ls_types::CompletionItem>> {
        self.semantic
            .ensure_completion_entity_cache(&self.scanner_data)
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

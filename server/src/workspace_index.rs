//! Workspace index: workspace-wide scan driver + workspace file collection and
//! root-based reference text search (ARCH-12 `WorkspaceIndex` cut).
//!
//! Moved out of `backend.rs` with no logic change; the methods remain inherent
//! `impl Backend` methods so `self.validate_workspace(..)` /
//! `self.collect_workspace_files(..)` / `self.find_references_in_root(..)` call
//! shapes are unchanged.

use std::collections::HashSet;

use tower_lsp_server::ls_types::*;

use crate::backend::{Backend, ValidationCtx, cleared_problem_uris, run_in_compute_pool};
use crate::parser::parser;

impl Backend {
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
}

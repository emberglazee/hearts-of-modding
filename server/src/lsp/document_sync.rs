use crate::backend::Backend;
use crate::document::DocKind;
use crate::lsp::diagnostics_service::DiagnosticsService;
use crate::parser::ast;
use crate::parser::parser;
use std::sync::Arc;
use tower_lsp_server::ls_types::*;

/// Outcome of the debounced document parse in `did_change`/`did_save` — either
/// a script AST (`.txt` etc.) or a localization parse (`.yml`, cached in
/// `document_locs` so hover and validation share one parse per file).
enum DocParse {
    Script(Arc<ast::Script>, Vec<(String, ast::Range)>),
    Loc(crate::parser::loc_parser::LocParseOutcome),
}

pub(crate) async fn did_open(backend: &Backend, params: DidOpenTextDocumentParams) {
    let _guard = backend.processing_guard();
    let uri = params.text_document.uri.as_str().to_string();
    let text = params.text_document.text;
    backend
        .documents
        .insert(uri.clone(), Arc::new(text.clone()));
    let kind = crate::document::classify_doc_kind(&uri, &backend.map_config_for_uri(&uri));

    if kind == DocKind::Loc {
        // Localization files populate the loc parse cache, not the script
        // AST — the script parser would wastefully re-parse the .yml as
        // HOI4 script. Loc scanner data refreshes on save / watched-file
        // changes (update_localization), not here.
        let path = params
            .text_document
            .uri
            .to_file_path()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let text_for_parse = text.clone();
        // BOM probe on did_open (raw disk bytes): without this, a file
        // opened before the workspace scan finishes would get its first
        // server publication from an unseeded bom_issue_loc_files set —
        // the client-side checker defers to us after ANY publication, so
        // this probe must run BEFORE that first publish to keep the
        // "server speaks → server owns" agreement sound.
        let path_clone = path.clone();
        let has_bom_issue = tokio::task::spawn_blocking(move || {
            std::fs::read(&path_clone)
                .map(|bytes| !crate::data::hoi4_data::has_exactly_one_bom(&bytes))
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false);
        if has_bom_issue {
            backend
                .scanner_data
                .bom_issue_loc_files
                .insert(crate::scanner::incremental_scanner::index_key(&path));
        }
        let result = tokio::task::spawn_blocking(move || {
            crate::parser::loc_parser::parse_loc_file(&text_for_parse, &path)
        })
        .await
        .unwrap_or_else(|e| {
            eprintln!("[hoi4] Loc parse task panicked: {e}");
            (std::collections::HashMap::new(), Vec::new(), None)
        });
        backend.cache_loc_parse(&uri, result);
    } else if kind == DocKind::LineData {
        // Line-data files (map/unitstacks.txt, *.csv, supply_nodes, …)
        // are NOT HOI4 scripts: the engine reads them line-by-line and
        // validation is line-based. Running them through the script
        // parser is catastrophic — a 10 MB unitstacks.txt takes minutes
        // (every `;` line fails, brace-resync scans the whole remaining
        // file: O(n²) over 264k lines). Keep the document text in
        // `documents` (validation reads it) but store NO script AST;
        // skip the parse entirely.
    } else {
        // Parse on a blocking thread to avoid blocking the LSP event loop.
        let result = tokio::task::spawn_blocking(move || {
            let (script, errors) = parser::parse_script(&text);
            (Arc::new(script), errors)
        })
        .await
        .unwrap_or_else(|e| {
            eprintln!("[hoi4] Parse task panicked: {e}");
            (
                Arc::new(ast::Script {
                    source: Arc::from(""),
                    entries: vec![],
                    closed_by_eof: false,
                }),
                vec![],
            )
        });

        backend.document_asts.insert(uri.clone(), result.clone());
    }

    backend.validate_document(params.text_document.uri).await;
}

pub(crate) async fn did_change(backend: &Backend, params: DidChangeTextDocumentParams) {
    let _guard = backend.processing_guard();
    let uri = params.text_document.uri.as_str().to_string();
    let text = params.content_changes[0].text.clone();
    backend
        .documents
        .insert(uri.clone(), Arc::new(text.clone()));

    // Cancel any previous in-flight parse for this document.
    // Rapid keystrokes cancel each other, preventing CPU spiking.
    let cancellation_token = backend.begin_debounced_parse(&uri);

    // Debounce: sleep for 80ms, but wake immediately if cancelled.
    // Unlike the old version-query approach, select! ensures we don't
    // accumulate sleeping futures — cancelled ones return instantly.
    tokio::select! {
        _ = tokio::time::sleep(std::time::Duration::from_millis(80)) => {},
        _ = cancellation_token.cancelled() => {
            return;
        }
    }

    // Gate 1: if cancelled during the sleep window, bail.
    if cancellation_token.is_cancelled() {
        return;
    }

    // Re-read the latest text (may have been updated multiple times during sleep)
    let Some(view) = backend.doc_view(&uri) else {
        return;
    };
    let kind = view.kind();
    let text = view.text().to_string();

    // Parse on a blocking thread (CPU-bound work, off the event loop).
    // .yml files get the loc parse cache; line-data files (map/unitstacks,
    // *.csv, …) get NO parse at all — script-parsing them is O(n²) and
    // pointless (validation is line-based); everything else the script AST.
    let is_yml = kind == DocKind::Loc;
    let is_line_data = kind == DocKind::LineData;
    if !is_line_data {
        let path_str_owned = params
            .text_document
            .uri
            .to_file_path()
            .map(|p| p.to_string_lossy().to_string());
        let result = tokio::task::spawn_blocking(move || {
            if is_yml {
                DocParse::Loc(crate::parser::loc_parser::parse_loc_file(
                    &text,
                    &path_str_owned.unwrap_or_default(),
                ))
            } else {
                let (script, errors) = parser::parse_script(&text);
                DocParse::Script(Arc::new(script), errors)
            }
        })
        .await
        .unwrap_or_else(|e| {
            eprintln!("[hoi4] Parse task panicked: {e}");
            if is_yml {
                DocParse::Loc((std::collections::HashMap::new(), Vec::new(), None))
            } else {
                DocParse::Script(
                    Arc::new(ast::Script {
                        source: Arc::from(""),
                        entries: vec![],
                        closed_by_eof: false,
                    }),
                    vec![],
                )
            }
        });

        // Gate 2: if cancelled during spawn_blocking, discard.
        if cancellation_token.is_cancelled() {
            return;
        }

        match result {
            DocParse::Script(script, errors) => {
                let script_for_scanner = script.clone();
                backend.document_asts.insert(uri.clone(), (script, errors));

                // Live-update scanner data from cached AST (no re-parse needed)
                if let Some(file_path) = params.text_document.uri.to_file_path() {
                    let path_str = file_path.to_string_lossy().to_string();
                    let scanner_updated =
                        crate::scanner::incremental_scanner::update_scanner_data_from_ast(
                            &backend.scanner_data,
                            &path_str,
                            &script_for_scanner,
                            &backend.map_config_for_uri(&uri).definitions,
                        );
                    // Semantic tokens resolve entity names from a cache of the
                    // scanner data; an edit that defines/removes/renames an
                    // entity must refresh it here or the unsaved name stays
                    // uncoloured until a scan-triggered refresh.
                    if scanner_updated {
                        backend.update_entity_token_context();
                    }
                }
            }
            DocParse::Loc(outcome) => {
                backend.cache_loc_parse(&uri, outcome);
            }
        }
    } else {
        // Line-data: no script parse — EXCEPT the definitions csv, whose
        // province rows refresh incrementally from content (cheap line
        // split, never parse_script). This keeps province hovers and
        // state/region diags live while the csv is being edited.
        let definitions = backend.map_config_for_uri(&uri).definitions;
        let is_definitions = uri
            .replace('\\', "/")
            .to_ascii_lowercase()
            .ends_with(&definitions.to_ascii_lowercase());
        if is_definitions {
            if let Some(file_path) = params.text_document.uri.to_file_path() {
                let path_str = file_path.to_string_lossy().to_string();
                crate::scanner::incremental_scanner::update_scanner_data_for_file(
                    &backend.scanner_data,
                    &path_str,
                    &text,
                    &definitions,
                );
                // Province entities feed semantic tokens the same way; keep
                // the derived context in step with this incremental update.
                backend.update_entity_token_context();
            }
        }
    } // line-data fallthrough: still validate below

    backend.validate_document(params.text_document.uri).await;
}

pub(crate) async fn did_save(backend: &Backend, params: DidSaveTextDocumentParams) {
    let _guard = backend.processing_guard();
    let uri = params.text_document.uri;
    let uri_str = uri.as_str().to_string();

    // Use the text from the save notification if available, otherwise from documents cache
    let content = if let Some(ref text) = params.text {
        Arc::new(text.clone())
    } else if let Some(cached) = backend.documents.get(&uri_str) {
        cached.value().clone()
    } else {
        return;
    };

    // Update scanner data for changed file (fast DashMap ops, safe on event loop)
    if let Some(file_path) = uri.to_file_path() {
        let path_str = file_path.to_string_lossy().to_string();
        crate::scanner::incremental_scanner::update_scanner_data_for_file(
            &backend.scanner_data,
            &path_str,
            &content,
            &backend.map_config_for_uri(&uri_str).definitions,
        );
        // Every scanner mutation must refresh the derived caches, not only
        // the watched-file rescan path — otherwise an entity added or renamed
        // on save keeps rendering with its pre-save colour/name.
        backend.update_entity_token_context();
    }

    // Parse on a blocking thread to avoid blocking the LSP event loop.
    // .yml files populate the loc parse cache; line-data files get NO
    // parse (script-parsing unitstacks.csv-like data is O(n²)); everything
    // else the AST.
    let kind = crate::document::classify_doc_kind(&uri_str, &backend.map_config_for_uri(&uri_str));
    let is_yml = kind == DocKind::Loc;
    let is_line_data = kind == DocKind::LineData;
    if !is_line_data {
        let path_str_owned = uri.to_file_path().map(|p| p.to_string_lossy().to_string());
        let result = tokio::task::spawn_blocking(move || {
            if is_yml {
                DocParse::Loc(crate::parser::loc_parser::parse_loc_file(
                    &content,
                    &path_str_owned.unwrap_or_default(),
                ))
            } else {
                let (script, errors) = parser::parse_script(&content);
                DocParse::Script(Arc::new(script), errors)
            }
        })
        .await
        .unwrap_or_else(|e| {
            eprintln!("[hoi4] Parse task panicked: {e}");
            if is_yml {
                DocParse::Loc((std::collections::HashMap::new(), Vec::new(), None))
            } else {
                DocParse::Script(
                    Arc::new(ast::Script {
                        source: Arc::from(""),
                        entries: vec![],
                        closed_by_eof: false,
                    }),
                    vec![],
                )
            }
        });

        match result {
            DocParse::Script(script, errors) => {
                backend.document_asts.insert(uri_str, (script, errors));
            }
            DocParse::Loc(outcome) => {
                backend.cache_loc_parse(&uri_str, outcome);
            }
        }
    }
    backend.validate_document(uri).await;
    // The game may have appended error.log since the last poll; saving is a
    // natural moment to refresh the game-log diagnostics.
    backend.refresh_error_log().await;
}

pub(crate) async fn did_close(backend: &Backend, params: DidCloseTextDocumentParams) {
    let uri = params.text_document.uri.as_str().to_string();
    // Cancel any in-flight parse for this document
    backend.cancel_parse(&uri);
    // VS Code keeps the LAST publishDiagnostics payload for a closed file in
    // the Problems panel until something publishes again — in push mode the
    // client's close-time cleanup only handles pull-mode bookkeeping. If the
    // backing file is gone (a branch checkout deleted it while the tab was
    // open, and the tab is only now closing), nothing can EVER publish for
    // this URI again: `validate_document` early-returns for closed URIs and
    // the workspace scan no longer sees the path, so the last non-empty
    // publish ghosts until the extension host restarts. Clear it here.
    // Files that still exist keep their panel entries: real problems in a
    // closed file stay visible, and the workspace scan owns those URIs.
    if DiagnosticsService::orphaned(&params.text_document.uri) {
        backend
            .diagnostics
            .clear_uri_diagnostics(&params.text_document.uri)
            .await;
    }
    backend.documents.remove(&uri);
    backend.document_asts.remove(&uri);
    backend.document_locs.remove(&uri);
    // Run interner GC: the dropped AST may free interned strings
    // that were only referenced by this document's parse tree.
    backend.scanner_data.interner.gc();
}

pub(crate) async fn did_change_watched_files(
    backend: &Backend,
    params: DidChangeWatchedFilesParams,
) {
    let _guard = backend.processing_guard();
    use std::sync::Arc;

    // Collect affected re-validation prefixes across ALL change events
    // so we only re-validate documents that could actually be affected.
    let mut all_affected: Vec<&'static str> = Vec::new();
    let mut has_wildcard = false;
    // Closed files created/changed by an external operation (a branch
    // checkout, a script) whose on-disk content is validated as a batch
    // once every event is read. Without this, a new file's diagnostics
    // wait for a tab or an extension host restart — the mirror of the
    // deleted-file ghost.
    let mut closed_batch: Vec<(Uri, String)> = Vec::new();

    for event in params.changes {
        let uri = &event.uri;
        let path_str = match uri.to_file_path() {
            Some(p) => p.to_string_lossy().to_string(),
            None => continue,
        };

        // Accumulate dependency prefixes (skip if already wildcard)
        if !has_wildcard {
            let definitions = backend.map_config_for_uri(&path_str).definitions;
            let prefixes = crate::scanner::incremental_scanner::dependency_affected_prefixes(
                &path_str,
                &definitions,
            );
            if prefixes.contains(&"/") {
                has_wildcard = true;
                all_affected.clear();
            } else {
                all_affected.extend(prefixes);
            }
        }

        match event.typ {
            FileChangeType::CREATED | FileChangeType::CHANGED => {
                // Try to read the file from disk and route through
                // the incremental scanner to add/refresh entities.
                match tokio::fs::read_to_string(&path_str).await {
                    Ok(content) => {
                        crate::scanner::incremental_scanner::update_scanner_data_for_file(
                            &backend.scanner_data,
                            &path_str,
                            &content,
                            &backend.map_config_for_uri(&path_str).definitions,
                        );
                        // Track in workspace_files for rename operations
                        backend
                            .scanner_data
                            .workspace_files
                            .insert(Arc::from(path_str.as_str()));
                        // Open documents are validated from their buffers
                        // by the re-validation pass below. Everything else
                        // is validated here, on disk contents — but only
                        // for the file types the workspace scan covers
                        // (txt/yml minus the ignore filter), so the watcher
                        // cannot start publishing for asset types the scan
                        // deliberately leaves alone.
                        if !backend.documents.contains_key(uri.as_str()) {
                            let path = std::path::Path::new(&path_str);
                            let scan_target = matches!(
                                path.extension().and_then(|ext| ext.to_str()),
                                Some("txt") | Some("yml")
                            );
                            if scan_target
                                && !crate::utils::fs_util::is_path_ignored(
                                    path,
                                    &backend.config.ignored_files_regex(),
                                )
                            {
                                closed_batch.push((uri.clone(), content));
                            }
                        }
                    }
                    Err(_) => {
                        // File disappeared between the event and our
                        // attempt to read it — treat as deletion.
                        crate::scanner::incremental_scanner::remove_path_from_scanner_data(
                            &backend.scanner_data,
                            &path_str,
                            &backend.map_config_for_uri(&path_str).definitions,
                        );
                        backend
                            .scanner_data
                            .workspace_files
                            .remove(path_str.as_str());
                        if !backend.documents.contains_key(uri.as_str())
                            && DiagnosticsService::orphaned(uri)
                        {
                            backend.diagnostics.clear_uri_diagnostics(uri).await;
                        }
                    }
                }
            }
            FileChangeType::DELETED => {
                crate::scanner::incremental_scanner::remove_path_from_scanner_data(
                    &backend.scanner_data,
                    &path_str,
                    &backend.map_config_for_uri(&path_str).definitions,
                );
                backend
                    .scanner_data
                    .workspace_files
                    .remove(path_str.as_str());
                // A deleted file whose tab is ALREADY closed has no
                // publisher left — validate_document only serves open URIs
                // and the workspace scan no longer sees the path — so its
                // last publish would ghost in the Problems panel until the
                // extension host restarts. Release that entry now. While
                // the tab is still open its buffer diagnostics stay (the
                // user sees that content; didClose clears it later).
                if !backend.documents.contains_key(uri.as_str())
                    && DiagnosticsService::orphaned(uri)
                {
                    backend.diagnostics.clear_uri_diagnostics(uri).await;
                }
            }
            _ => {}
        }
    }

    // Publish diagnostics for files that appeared or changed on disk while
    // no tab was open on them (the incremental scan covers detectors, this
    // covers the Problems panel). Open buffers are re-validated from their
    // live content just below.
    if !closed_batch.is_empty() {
        backend.validate_and_publish_closed(closed_batch).await;
    }

    // Re-validate only the open documents whose paths intersect
    // with the accumulated affected prefixes.
    for entry in backend.documents.iter() {
        let doc_uri_str = entry.key();
        if has_wildcard || all_affected.iter().any(|p| doc_uri_str.contains(p)) {
            if let Ok(uri) = doc_uri_str.parse::<Uri>() {
                backend.validate_document(uri).await;
            }
        }
    }
    // Update entity token context since scanner data may have changed,
    // so semantic tokens reflect the updated entity names on the next request.
    backend.update_entity_token_context();
}

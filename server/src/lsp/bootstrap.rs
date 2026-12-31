use crate::backend::Backend;
use crate::lsp::capabilities::server_capabilities;
use crate::lsp::handler::ColorCodesNotification;
use crate::lsp::handler::compile_ignore_regexes;
use std::sync::Arc;
use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::ls_types::*;

pub(crate) async fn initialize(
    backend: &Backend,
    params: InitializeParams,
) -> Result<InitializeResult> {
    // The workspace folders the client opened. Read here (and only here):
    // `initialized` needs them, and by then `params` is gone. The server must
    // NOT fall back to `.` — it is spawned with the extension host's CWD,
    // which is the user's home directory, not the folder they opened.
    let mut client_roots: Vec<std::path::PathBuf> = Vec::new();
    if let Some(folders) = params.workspace_folders.as_ref() {
        for folder in folders {
            if let Some(path) = folder.uri.to_file_path() {
                client_roots.push(path.into_owned());
            }
        }
    }
    if client_roots.is_empty() {
        #[allow(deprecated)] // fallback for clients that predate workspaceFolders
        if let Some(uri) = params.root_uri.as_ref() {
            if let Some(path) = uri.to_file_path() {
                client_roots.push(path.into_owned());
            }
        }
    }
    backend
        .client_workspace_roots
        .store(std::sync::Arc::new(client_roots));

    if let Some(options) = params.initialization_options {
        if let Some(path) = options.get("gamePath").and_then(|v| v.as_str()) {
            if !path.is_empty() {
                backend.config.set_game_path(Some(path.to_string()));
                let _gp = backend.config.game_path();
            }
        }
        if let Some(ignore_list) = options.get("ignoreLocalization").and_then(|v| v.as_array()) {
            backend
                .config
                .set_ignored_loc_regex(compile_ignore_regexes(ignore_list));
            let _ig = backend.config.ignored_loc_regex();
        }
        if let Some(ignore_list) = options.get("ignoreFiles").and_then(|v| v.as_array()) {
            backend
                .config
                .set_ignored_files_regex(compile_ignore_regexes(ignore_list));
            let _ig = backend.config.ignored_files_regex();
        }
        if let Some(enabled) = options
            .get("workspaceScanEnabled")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_workspace_scan_enabled(enabled);
            let _ws = backend.config.workspace_scan_enabled();
        }
        if let Some(enabled) = options.get("stylingEnabled").and_then(|v| v.as_bool()) {
            backend.config.set_styling_enabled(enabled);
            let _st = backend.config.styling_enabled();
        }
        if let Some(enabled) = options.get("cosmeticLocIndent").and_then(|v| v.as_bool()) {
            backend.config.set_cosmetic_loc_indent(enabled);
            let _ci = backend.config.cosmetic_loc_indent();
        }
        if let Some(enabled) = options
            .get("scopeValidationEnabled")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_scope_validation_enabled(enabled);
        }
        if let Some(level_str) = options.get("logLevel").and_then(|v| v.as_str()) {
            // Read at startup, not just on change: without this the server
            // ran at the default INFO until the user re-picked the setting
            // live, so a configured `debug`/`trace` never applied to the
            // workspace scan — the noisiest, most useful part to trace.
            backend
                .config
                .set_log_level(crate::log_level::LogLevel::from_setting(level_str));
        }
        if let Some(enabled) = options
            .get("inlayHintsIdeaPicturePrefix")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_inlay_hint_idea_picture_prefix(enabled);
        }
        if let Some(enabled) = options
            .get("inlayHintsLocalizationPreviews")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_inlay_hint_localization_previews(enabled);
        }
        if let Some(enabled) = options
            .get("inlayHintsMissingLocalization")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_inlay_hint_missing_localization(enabled);
        }
        if let Some(enabled) = options
            .get("inlayHintsConstantValues")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_inlay_hint_constant_values(enabled);
        }
        if let Some(enabled) = options
            .get("inlayHintsTranslationReference")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_inlay_hint_translation_reference(enabled);
        }
        if let Some(enabled) = options
            .get("scriptFormattingEnabled")
            .and_then(|v| v.as_bool())
        {
            backend.config.set_script_formatting_enabled(enabled);
        }
        if let Some(enabled) = options.get("errorLogEnabled").and_then(|v| v.as_bool()) {
            backend.config.set_error_log_enabled(enabled);
        }
        if let Some(dep_paths) = options.get("dependencyModPaths").and_then(|v| v.as_array()) {
            let mut paths = Vec::new();
            for val in dep_paths {
                if let Some(s) = val.as_str() {
                    if !s.is_empty() {
                        paths.push(s.to_string());
                    }
                }
            }
            backend.config.set_dependency_mod_paths(paths);
            let _dp = backend.config.dependency_mod_paths();
        }
        if let Some(path) = options.get("modRegistryPath").and_then(|v| v.as_str()) {
            if !path.is_empty() {
                backend.config.set_mod_registry_path(Some(path.to_string()));
                let _mrp = backend.config.mod_registry_path();
            }
        }
    }
    Ok(InitializeResult {
        capabilities: server_capabilities(),
        // Reported back to the client so a bug report identifies which
        // server build is actually running. `env!` is resolved at compile
        // time from server/Cargo.toml, so this cannot drift from the
        // binary it is baked into — unlike a filename or a cache directory
        // name, both of which have lied about provenance before.
        server_info: Some(ServerInfo {
            name: "hom-lsp".to_string(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        }),
        ..Default::default()
    })
}

pub(crate) async fn initialized(backend: &Backend, _: InitializedParams) {
    let _guard = backend.processing_guard();
    backend
        .client
        .log_message(MessageType::INFO, "server initialized!")
        .await;

    // Log current configuration
    backend.client
            .log_message(
                MessageType::INFO,
                format!(
                    "Config: styling={}, workspace_scan={}, log_level={}, cosmetic_loc_indent={}, loc_ignore={:?}, files_ignore={:?}",
                    if backend.config.styling_enabled() { "on" } else { "off" },
                    if backend.config.workspace_scan_enabled() { "on" } else { "off" },
                    backend.config.log_level().prefix(),
                    if backend.config.cosmetic_loc_indent() { "on" } else { "off" },
                    backend.config.ignored_loc_regex().iter().map(|r| r.as_str()).collect::<Vec<_>>(),
                    backend.config.ignored_files_regex().iter().map(|r| r.as_str()).collect::<Vec<_>>(),
                ),
            )
            .await;

    // Workspace folders the user opened, captured in `initialize` from the
    // client's `workspaceFolders`. Every "workspace root" use below reads
    // this instead of the process CWD (see the field docs in backend.rs).
    let client_roots: Vec<std::path::PathBuf> =
        backend.client_workspace_roots.load().as_ref().clone();

    // Build the VFS root stack: game path (lowest priority) → dependency
    // mods → workspace (highest priority). The scan_dashmap_layered! macro
    // iterates roots in order, pushing each root's entries into LayeredValue
    // so that later roots override earlier ones.
    let mut roots: Vec<std::path::PathBuf> = Vec::new();

    // 1. Game path (vanilla files, lowest priority)
    let gp = backend.config.game_path();
    let game_path_configured = gp.is_some();
    if let Some(ref path) = gp {
        roots.push(std::path::PathBuf::from(path));
        backend
            .client
            .log_message(MessageType::INFO, format!("Using HOI4 game path: {}", path))
            .await;
    }

    // 2. Auto-discover dependency mods via the Paradox mod registry.
    //
    //    Only engages when the user has configured `hoi4.gamePath` — no
    //    game path means no vanilla HOI4 reference, so dependency mods
    //    wouldn't be meaningful either.
    //
    //    Registry path resolution order:
    //      a) User-configured `hoi4.modRegistryPath` setting
    //      b) OS default (`~/.local/share/...`, `~/Documents/...`)
    //      c) None → no auto-discovery
    //
    //    If the registry exists we parse `descriptor.mod` from the workspace
    //    for `dependencies = { ... }`, then resolve each dependency name
    //    to a mod directory via `.mod` files in the registry.
    //
    // 3. Explicit `hoi4.modPaths` paths — these are inserted AFTER the
    //    auto-discovered ones, so they take higher priority (but the
    //    workspace root always wins).
    // -----------------------------------------------------------------

    if !game_path_configured {
        backend
            .client
            .log_message(
                MessageType::LOG,
                "Game path not configured — skipping auto-discovery of dependency mods",
            )
            .await;
    }

    // Parse replace_path directives from the workspace descriptor.mod.
    // Total-conversion mods declare replace_path to wipe entire subdirectories
    // from lower-priority layers (vanilla game path and dependency mods).
    let mut replace_paths: Vec<String> = Vec::new();

    if game_path_configured {
        let registry_path = backend.config.mod_registry_path().or_else(|| {
            crate::utils::mod_registry::default_mod_registry_path()
                .map(|p| p.to_string_lossy().to_string())
        });

        match registry_path {
            Some(ref reg) => {
                let reg_path = std::path::Path::new(reg);
                backend
                    .client
                    .log_message(
                        MessageType::INFO,
                        format!("Using Paradox mod registry: {}", reg),
                    )
                    .await;

                // Read the workspace descriptor.mod to find declared dependencies
                // and replace_path directives. It lives in the workspace folder
                // the user opened — resolved against that root, never against
                // the server CWD (which is the extension host's, i.e. $HOME).
                let descriptor_path = client_roots
                    .iter()
                    .map(|root| root.join("descriptor.mod"))
                    .find(|path| path.exists());
                if let Some(descriptor_path) = descriptor_path.as_ref() {
                    match std::fs::read_to_string(descriptor_path) {
                        Ok(content) => {
                            // Parse replace_path declarations first — these must be
                            // available when the overlay is built, regardless of
                            // whether any dependencies were found.
                            replace_paths =
                                crate::utils::mod_registry::parse_replace_paths(&content);
                            if !replace_paths.is_empty() {
                                backend
                                    .client
                                    .log_message(
                                        MessageType::INFO,
                                        format!(
                                            "Workspace mod declares replace_path: {:?}",
                                            replace_paths
                                        ),
                                    )
                                    .await;
                            }

                            let dep_names =
                                crate::utils::mod_registry::parse_dependencies(&content);
                            if !dep_names.is_empty() {
                                let resolved = crate::utils::mod_registry::resolve_dependency_paths(
                                    reg_path, &dep_names,
                                );
                                for resolved_path in &resolved {
                                    roots.push(resolved_path.clone());
                                    backend
                                        .client
                                        .log_message(
                                            MessageType::INFO,
                                            format!(
                                                "Resolved dependency mod: {}",
                                                resolved_path.display()
                                            ),
                                        )
                                        .await;
                                }
                                backend.client
                                        .log_message(
                                            MessageType::INFO,
                                            format!(
                                                "Resolved {}/{} dependency mods from workspace descriptor.mod",
                                                resolved.len(),
                                                dep_names.len(),
                                            ),
                                        )
                                        .await;
                            } else {
                                backend
                                    .client
                                    .log_message(
                                        MessageType::INFO,
                                        "No dependencies found in workspace descriptor.mod",
                                    )
                                    .await;
                            }
                        }
                        Err(e) => {
                            backend
                                .client
                                .log_message(
                                    MessageType::WARNING,
                                    format!("Failed to read descriptor.mod: {}", e),
                                )
                                .await;
                        }
                    }
                } else {
                    backend
                        .client
                        .log_message(
                            MessageType::LOG,
                            "No descriptor.mod found in workspace — skipping dependency resolution",
                        )
                        .await;
                }
            }
            None => {
                // Game path is configured but we couldn't find a mod registry
                backend.client
                        .show_message(
                            MessageType::WARNING,
                            "Hearts of Modding: could not find the Paradox Interactive mod registry folder. \
                             Dependency mods from descriptor.mod won't be resolved. \
                             Set hoi4.modRegistryPath in settings to point to the correct location, \
                             or add paths manually via hoi4.modPaths."
                        )
                        .await;
                backend.client
                        .log_message(
                            MessageType::WARNING,
                            "Mod registry not found. Set hoi4.modRegistryPath or add paths via hoi4.modPaths.",
                        )
                        .await;
            }
        }
    }

    // 4. Explicit dependency mod paths (higher priority than auto-discovered)
    let dep_paths = backend.config.dependency_mod_paths();
    for dep_path in dep_paths {
        let path_buf = std::path::PathBuf::from(&dep_path);
        if path_buf.exists() {
            roots.push(path_buf);
            backend
                .client
                .log_message(
                    MessageType::INFO,
                    format!("Using explicit dependency mod path: {}", dep_path),
                )
                .await;
        } else {
            backend
                .client
                .log_message(
                    MessageType::WARNING,
                    format!("Explicit dependency mod path does not exist: {}", dep_path),
                )
                .await;
        }
    }

    // 5. Workspace folder(s) the user opened (active mod, highest priority)
    //
    // These come from the client's `workspaceFolders` (captured in
    // `initialize`) — NOT from `.`. The server's CWD is the extension host's
    // CWD, which is `$HOME` for a normally-launched VS Code; walking `.`
    // therefore walked the entire home directory (and, through a Wine
    // bottle's `dosdevices/z: -> /` symlink, the whole filesystem) before
    // ever returning.
    //
    // If a workspace folder IS the HOI4 game installation directory we skip
    // it: the game path root (step 1) already covers those files, and
    // pushing it again would walk them twice through the overlay, giving
    // every entity an identical duplicate layer and false-positive
    // "everything is a duplicate of everything else" diagnostics.
    if client_roots.is_empty() {
        backend
            .client
            .log_message(
                MessageType::WARNING,
                "No workspace folder was reported by the client — the workspace \
                     root is not scanned. Open the mod folder in the editor so the \
                     server can index it.",
            )
            .await;
    }
    for ws_root in &client_roots {
        let same_as_game = gp.as_ref().is_some_and(|gp_path| {
            let ws = ws_root.canonicalize().unwrap_or_else(|_| ws_root.clone());
            let gp_real = std::path::Path::new(gp_path)
                .canonicalize()
                .unwrap_or_else(|_| std::path::PathBuf::from(gp_path));
            ws == gp_real
        });

        if same_as_game {
            backend
                .client
                .log_message(
                    MessageType::INFO,
                    "Workspace root is the configured HOI4 game installation path — \
                         skipping duplicate workspace root to avoid double-scanning.",
                )
                .await;
        } else {
            roots.push(ws_root.clone());
        }
    }

    // Store roots for texture file path resolution and other validation.
    // Canonicalize so every root is a real absolute path — per-URI lookups
    // (map config resolution, etc.) match document URIs against these roots.
    let stored_roots: Vec<std::path::PathBuf> = roots
        .iter()
        .map(|r| r.canonicalize().unwrap_or_else(|_| r.clone()))
        .collect();
    backend
        .workspace_roots
        .store(Arc::new(stored_roots.clone()));
    // Priority order for retain_path! layer re-insertion (lowest first).
    crate::scanner::incremental_scanner::set_scan_roots(stored_roots);

    // Build file-level overlay for path-priority-based scanning.
    // Script files (events, ideas, focuses, etc.) use file-path-level override:
    // a mod file at the same relative path completely replaces the vanilla file.
    // Localization and defines still use key-level merge (LayeredValue).
    let overlay = crate::scanner::file_overlay::FileOverlay::build_script_only(
        &roots,
        &["txt", "yml", "asset", "gfx", "gui", "csv", "lua"],
        backend.get_sync_filter(),
        &replace_paths,
    );

    let scan_start = std::time::Instant::now();
    tokio::join!(
        backend.scan_localization(&roots), // merges by key — keeps root-based scanning
        backend.load_assets(),             // no roots needed
        backend.scan_standard_scanners(&overlay), // descriptor-backed 1:1 scanners
        backend.scan_scripted(&overlay),
        backend.scan_ideologies(&overlay),
        backend.scan_traits(&overlay),
        backend.scan_sprites(&overlay),
        backend.scan_variables(&overlay),
        backend.scan_provinces(&overlay),
        backend.scan_states(&overlay),
        backend.scan_logistics(&overlay),
        backend.scan_map_objects(&overlay),
        backend.scan_adjacencies(&overlay),
        backend.scan_strategic_regions(&overlay),
        backend.scan_modifiers(&overlay),
        backend.scan_decisions(&overlay),
        backend.scan_defines(&roots),
        backend.scan_events(&overlay),
        backend.scan_music(&overlay),
        backend.scan_sounds(&overlay),
        backend.scan_continents(&overlay),
        backend.scan_countries(&overlay),
        backend.scan_tag_aliases(&overlay),
        backend.scan_technologies(&overlay),
        backend.scan_technology_tags(&overlay),
        backend.scan_oobs(&overlay),
    );
    let scan_elapsed = scan_start.elapsed();
    backend
        .client
        .log_message(
            MessageType::INFO,
            format!("All scanners completed in {:.1?}", scan_elapsed),
        )
        .await;

    // Rebuild reverse file-path indices so incremental updates are O(K) not O(N)
    backend.scanner_data.rebuild_all_file_indices();
    // Update entity token context so semantic tokens reflect the freshly scanned entities
    backend.update_entity_token_context();

    // Push scanned color codes to the client — the startup one-shot query
    // raced this scan and got an empty map, so without this push the loc
    // decorator kept wiki defaults. Sent after update_entity_token_context
    // so every color code the scan found is included.
    let color_codes = backend.color_codes_map();
    backend
        .client
        .send_notification::<ColorCodesNotification>(color_codes)
        .await;

    // First error.log pass (a no-op when the log is absent or disabled).
    backend.refresh_error_log().await;

    // Collect workspace file paths for rename operations
    // Use the workspace folder(s) — never the CWD, and never the game path
    if !client_roots.is_empty() {
        backend.collect_workspace_files(&client_roots).await;
    }

    // Re-validate all open documents now that we have all data
    for entry in backend.documents.iter() {
        if let Ok(uri) = entry.key().parse::<Uri>() {
            backend.validate_document(uri).await;
        }
    }

    // Workspace-wide scan (per opened folder — never the CWD)
    if backend.config.workspace_scan_enabled() {
        for root in &client_roots {
            backend.validate_workspace(root).await;
        }
    }

    // Register file watchers so did_change_watched_files fires for
    // external file operations (Git branch switch, rename/delete via
    // VS Code file explorer, etc.)
    let watchers = vec![FileSystemWatcher {
        glob_pattern: GlobPattern::String("**/*.{txt,yml,asset,gfx,gui,csv,lua,mod}".into()),
        kind: Some(WatchKind::Create | WatchKind::Change | WatchKind::Delete),
    }];
    let registration = Registration {
        id: "hoi4-watched-files".to_string(),
        method: "workspace/didChangeWatchedFiles".to_string(),
        register_options: Some(
            serde_json::to_value(DidChangeWatchedFilesRegistrationOptions { watchers })
                .unwrap_or_default(),
        ),
    };
    if let Err(e) = backend.client.register_capability(vec![registration]).await {
        backend
            .client
            .log_message(
                MessageType::WARNING,
                format!("Failed to register file watchers: {}", e),
            )
            .await;
    }
}

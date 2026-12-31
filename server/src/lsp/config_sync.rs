use crate::backend::Backend;
use crate::lsp::handler::compile_ignore_regexes;
use tower_lsp_server::ls_types::*;

pub(crate) async fn did_change_configuration(
    backend: &Backend,
    params: DidChangeConfigurationParams,
) {
    let _guard = backend.processing_guard();
    let mut inlay_hints_changed = false;
    if let Some(settings) = params.settings.as_object() {
        if let Some(hoi4) = settings.get("hoi4").and_then(|v| v.as_object()) {
            if let Some(validator) = hoi4.get("validator").and_then(|v| v.as_object()) {
                if let Some(ignore_list) = validator
                    .get("ignoreLocalization")
                    .and_then(|v| v.as_array())
                {
                    backend
                        .config
                        .set_ignored_loc_regex(compile_ignore_regexes(ignore_list));
                    let _ig = backend.config.ignored_loc_regex();
                }
                if let Some(ignore_list) = validator.get("ignoreFiles").and_then(|v| v.as_array()) {
                    backend
                        .config
                        .set_ignored_files_regex(compile_ignore_regexes(ignore_list));
                    let _ig = backend.config.ignored_files_regex();
                }
                if let Some(enabled) = validator
                    .get("scopeValidationEnabled")
                    .and_then(|v| v.as_bool())
                {
                    // Live-toggle HOM004 scope validation. The client sends
                    // this in workspace/didChangeConfiguration on setting
                    // change; without this arm the toggle only applied on
                    // server restart.
                    backend.config.set_scope_validation_enabled(enabled);
                    let _sv = backend.config.scope_validation_enabled();
                }
                if let Some(enabled) = validator
                    .get("workspaceScan")
                    .and_then(|v| v.as_object())
                    .and_then(|v| v.get("enabled"))
                    .and_then(|v| v.as_bool())
                {
                    backend.config.set_workspace_scan_enabled(enabled);
                    let _ws = backend.config.workspace_scan_enabled();
                    // If the user just enabled the workspace scan, trigger it now
                    // (per opened folder — never the CWD).
                    if enabled {
                        let roots: Vec<std::path::PathBuf> =
                            backend.client_workspace_roots.load().as_ref().clone();
                        for root in &roots {
                            backend.validate_workspace(root).await;
                        }
                    } else {
                        // Toggling off orphans every Problems entry the
                        // last scan published — no re-scan will ever clear
                        // them, so broadcast `[]` now.
                        backend
                            .diagnostics
                            .clear_all_workspace_problems(&backend.documents)
                            .await;
                    }
                }
            }
            if let Some(styling) = hoi4.get("styling").and_then(|v| v.as_object()) {
                if let Some(enabled) = styling.get("enabled").and_then(|v| v.as_bool()) {
                    backend.config.set_styling_enabled(enabled);
                    let _st = backend.config.styling_enabled();
                }
                if let Some(enabled) = styling
                    .get("cosmeticLocalizationIndentation")
                    .and_then(|v| v.as_bool())
                {
                    backend.config.set_cosmetic_loc_indent(enabled);
                    let _ci = backend.config.cosmetic_loc_indent();
                }
            }
            if let Some(level_str) = hoi4.get("logLevel").and_then(|v| v.as_str()) {
                backend
                    .config
                    .set_log_level(crate::log_level::LogLevel::from_setting(level_str));
            }
            if let Some(error_log) = hoi4.get("errorLog").and_then(|v| v.as_object()) {
                if let Some(enabled) = error_log.get("enabled").and_then(|v| v.as_bool()) {
                    backend.config.set_error_log_enabled(enabled);
                    let _el = backend.config.error_log_enabled();
                }
            }
            if let Some(formatting) = hoi4.get("formatting").and_then(|v| v.as_object()) {
                if let Some(enabled) = formatting
                    .get("script")
                    .and_then(|v| v.as_object())
                    .and_then(|v| v.get("enabled"))
                    .and_then(|v| v.as_bool())
                {
                    backend.config.set_script_formatting_enabled(enabled);
                    let _sf = backend.config.script_formatting_enabled();
                }
            }
            if let Some(inlay) = hoi4.get("inlayHints").and_then(|v| v.as_object()) {
                // Per-provider inlay hint toggles. The payload nests under
                // `hoi4.inlayHints`, matching the client arm; follow it
                // with a refresh request so open editors repaint at once.
                if let Some(enabled) = inlay.get("ideaPicturePrefix").and_then(|v| v.as_bool()) {
                    backend.config.set_inlay_hint_idea_picture_prefix(enabled);
                    inlay_hints_changed = true;
                }
                if let Some(enabled) = inlay.get("localizationPreviews").and_then(|v| v.as_bool()) {
                    backend.config.set_inlay_hint_localization_previews(enabled);
                    inlay_hints_changed = true;
                }
                if let Some(enabled) = inlay.get("missingLocalization").and_then(|v| v.as_bool()) {
                    backend.config.set_inlay_hint_missing_localization(enabled);
                    inlay_hints_changed = true;
                }
                if let Some(enabled) = inlay.get("constantValues").and_then(|v| v.as_bool()) {
                    backend.config.set_inlay_hint_constant_values(enabled);
                    inlay_hints_changed = true;
                }
                if let Some(enabled) = inlay.get("translationReference").and_then(|v| v.as_bool()) {
                    backend.config.set_inlay_hint_translation_reference(enabled);
                    inlay_hints_changed = true;
                }
            }
            // Re-validate all documents
            for entry in backend.documents.iter() {
                if let Ok(uri) = entry.key().parse::<Uri>() {
                    backend.validate_document(uri).await;
                }
            }
        }
    }
    backend.refresh_error_log().await;
    if inlay_hints_changed {
        // VS Code re-requests inlay hints only when told to; without this
        // a toggled provider kept its old hints until the next edit.
        if let Err(e) = backend.client.inlay_hint_refresh().await {
            backend
                .client
                .log_message(
                    MessageType::WARNING,
                    format!("Failed to refresh inlay hints: {e}"),
                )
                .await;
        }
    }
}

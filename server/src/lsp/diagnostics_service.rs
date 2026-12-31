//! Diagnostic publication service: owns the workspace-problem bookkeeping and
//! the publish/clear transitions shared by open-document validation, the
//! workspace scan and the closed-file batches.
//!
//! Ownership rule: an OPEN document's diagnostics belong to
//! `validate_document` (the live buffer is the truth); disk-based paths
//! (workspace scan, closed-file batches, watcher rescans) skip open URIs and
//! track only the URIs whose visible problems they wrote themselves
//! (`workspace_problem_uris`), so a later scan can clear exactly those.

use std::sync::Arc;

use dashmap::{DashMap, DashSet};
use tower_lsp_server::Client;
use tower_lsp_server::ls_types::{Diagnostic, Uri};

pub(crate) struct DiagnosticsService {
    client: Client,
    /// URIs whose currently-published problems came from a workspace scan /
    /// closed-file batch (not from an open document's `validate_document`).
    workspace_problem_uris: DashSet<String>,
    /// Last HOM diagnostics per URI and the game-log (`error.log`) diagnostics
    /// published alongside them. Every publish path publishes the union so a
    /// game-log refresh never wipes HOM's problems on the same URI and a
    /// re-validation never wipes the game-log ones.
    hom_diagnostics: DashMap<String, Vec<Diagnostic>>,
    game_log_diagnostics: DashMap<String, Vec<Diagnostic>>,
}

impl DiagnosticsService {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            workspace_problem_uris: DashSet::new(),
            hom_diagnostics: DashMap::new(),
            game_log_diagnostics: DashMap::new(),
        }
    }

    fn merged(&self, uri: &str, hom: Vec<Diagnostic>) -> Vec<Diagnostic> {
        let mut out = hom;
        if let Some(gl) = self.game_log_diagnostics.get(uri) {
            out.extend(gl.value().iter().cloned());
        }
        out
    }

    pub(crate) fn has_game_log_diagnostics(&self) -> bool {
        !self.game_log_diagnostics.is_empty()
    }

    /// Replace the whole game-log diagnostic set and republish every URI whose
    /// union changed (HOM + game log).
    pub(crate) async fn set_game_log_diagnostics(
        &self,
        per_uri: std::collections::HashMap<String, Vec<Diagnostic>>,
    ) {
        let mut affected: std::collections::HashSet<String> = self
            .game_log_diagnostics
            .iter()
            .map(|e| e.key().clone())
            .collect();
        affected.extend(per_uri.keys().cloned());
        self.game_log_diagnostics.clear();
        for (k, v) in per_uri {
            self.game_log_diagnostics.insert(k, v);
        }
        for uri_str in affected {
            if let Ok(uri) = uri_str.parse::<Uri>() {
                let hom = self
                    .hom_diagnostics
                    .get(&uri_str)
                    .map(|v| v.clone())
                    .unwrap_or_default();
                let merged = self.merged(&uri_str, hom);
                self.client.publish_diagnostics(uri, merged, None).await;
            }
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
    pub(crate) fn orphaned(uri: &Uri) -> bool {
        let scheme = uri.scheme();
        if scheme.as_str().eq_ignore_ascii_case("untitled") {
            true
        } else if scheme.as_str().eq_ignore_ascii_case("file") {
            !uri.to_file_path().is_some_and(|path| path.exists())
        } else {
            false
        }
    }

    /// Publish diagnostics for an open document (`validate_document`). Open
    /// documents are not workspace-owned, so bookkeeping is untouched.
    pub(crate) async fn publish_open_document(&self, uri: Uri, diagnostics: Vec<Diagnostic>) {
        let key = uri.as_str().to_string();
        let merged = self.merged(&key, diagnostics.clone());
        if diagnostics.is_empty() {
            self.hom_diagnostics.remove(&key);
        } else {
            self.hom_diagnostics.insert(key, diagnostics);
        }
        self.client.publish_diagnostics(uri, merged, None).await;
    }

    /// Publish a workspace-scan / closed-file result for `uri` and keep the
    /// workspace-problem marks in sync: non-empty sets the mark, empty drops
    /// it. Skips open documents (their live buffer is the truth) and returns
    /// whether the result was published.
    pub(crate) async fn publish_workspace_result(
        &self,
        uri: Uri,
        diagnostics: Vec<Diagnostic>,
        documents: &DashMap<String, Arc<String>>,
    ) -> bool {
        if documents.contains_key(uri.as_str()) {
            return false;
        }
        let empty = diagnostics.is_empty();
        let key = uri.as_str().to_string();
        let merged = self.merged(&key, diagnostics.clone());
        if empty {
            self.hom_diagnostics.remove(&key);
        } else {
            self.hom_diagnostics.insert(key, diagnostics);
        }
        self.client
            .publish_diagnostics(uri.clone(), merged, None)
            .await;
        if empty {
            self.workspace_problem_uris.remove(uri.as_str());
        } else {
            self.workspace_problem_uris.insert(uri.as_str().to_string());
        }
        true
    }

    /// Publish `[]` for a previously workspace-owned URI that came back clean
    /// (or vanished from the scan) and release its mark. Open documents are
    /// skipped like `publish_workspace_result`: their visible diagnostics were
    /// last written from the live buffer and a disk pass must not wipe them.
    pub(crate) async fn clear_workspace_problem(
        &self,
        uri_str: &str,
        documents: &DashMap<String, Arc<String>>,
    ) {
        self.workspace_problem_uris.remove(uri_str);
        if documents.contains_key(uri_str) {
            return;
        }
        self.hom_diagnostics.remove(uri_str);
        if let Ok(uri) = uri_str.parse::<Uri>() {
            let merged = self.merged(uri_str, Vec::new());
            self.client.publish_diagnostics(uri, merged, None).await;
        }
    }

    /// Publish `[]` for `uri` and drop its mark — the orphaned-close /
    /// deleted-file release path. Callers decide WHEN it is safe; this only
    /// does the release.
    pub(crate) async fn clear_uri_diagnostics(&self, uri: &Uri) {
        self.hom_diagnostics.remove(uri.as_str());
        let merged = self.merged(uri.as_str(), Vec::new());
        self.client
            .publish_diagnostics(uri.clone(), merged, None)
            .await;
        self.workspace_problem_uris.remove(uri.as_str());
    }

    /// Publish `[]` for every URI with outstanding workspace problems and drain
    /// the marks (called when the workspace scan is toggled off, so the
    /// Problems panel doesn't keep stale entries no re-scan will clear). Open
    /// documents are skipped — the config-change re-validation repopulates
    /// their real diagnostics.
    pub(crate) async fn clear_all_workspace_problems(
        &self,
        documents: &DashMap<String, Arc<String>>,
    ) {
        let uris: Vec<String> = self
            .workspace_problem_uris
            .iter()
            .map(|entry| entry.clone())
            .collect();
        self.workspace_problem_uris.clear();
        for uri_str in uris {
            if documents.contains_key(&uri_str) {
                continue;
            }
            self.hom_diagnostics.remove(&uri_str);
            if let Ok(uri) = uri_str.parse::<Uri>() {
                let merged = self.merged(&uri_str, Vec::new());
                self.client.publish_diagnostics(uri, merged, None).await;
            }
        }
    }

    /// Snapshot of the workspace-owned marks (the scan's clear-diff pass).
    pub(crate) fn marked_uris(&self) -> std::collections::HashSet<String> {
        self.workspace_problem_uris
            .iter()
            .map(|entry| entry.clone())
            .collect()
    }
}

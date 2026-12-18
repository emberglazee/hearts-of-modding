//! Per-document snapshot: the live text plus the UTF-16 conversion helpers
//! shared by every LSP capability.
//!
//! Phase 0 skeleton of the document layer. Today it bundles values handlers
//! rebuild ad hoc at each request (`RangeMapper::new(content)` per request,
//! `.yml` / line-data kind checks at each dispatch) behind one type. A later
//! phase grows it into the `DocumentStore` snapshot that also hands out the
//! cached AST and loc parse.

use std::sync::{Arc, OnceLock};

use tower_lsp_server::ls_types::Range as LspRange;

use crate::parser::ast;
use crate::utils::line_index::LineIndex;
use crate::utils::lsp_convert::RangeMapper;
use crate::utils::map_config::MapConfig;

/// The parse family a document belongs to, from its URI and map config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocKind {
    /// Localisation YAML (`*.yml`).
    Loc,
    /// Line-oriented map data (`*.csv`, the map tables, the configured
    /// definitions csv): never passed through the script parser.
    LineData,
    /// HOI4 script, including `.gfx` and `.gui`.
    Script,
}

/// True when `uri` names a line-data file rather than HOI4 script.
///
/// Non-script, line-oriented data files (csv + the map-adjacent text files the
/// engine parses line-by-line) must NOT be run through the HOI4 script parser:
/// every `;`-terminated line is data, the parser fails each one, and each
/// failure scans the remaining file for brace-resync — O(n²), observed >200 s
/// on a 10 MB `map/unitstacks.txt`. The list lives in
/// `scanner::incremental_scanner::is_line_data_path` so the LSP entry points
/// and the incremental updater cannot drift; the map-config-named `adjacencies`
/// file is checked here too (`map/adjacency_rules.txt` is script, not line
/// data). The single URI-level definition behind [`classify_doc_kind`];
/// handlers and the incremental classifier resolve their document-kind checks
/// through this.
pub(crate) fn is_line_data_uri(uri: &str, map_config: &MapConfig) -> bool {
    let norm = uri.replace('\\', "/");
    (!map_config.adjacencies.is_empty() && norm.ends_with(&map_config.adjacencies))
        || crate::scanner::incremental_scanner::is_line_data_path(uri, &map_config.definitions)
}

/// Classify a document for handler dispatch.
///
/// Mirrors the checks handlers repeat inline: `.yml` is loc (line-based tokens
/// and validation), line data is [`is_line_data_uri`], everything else is
/// script.
pub(crate) fn classify_doc_kind(uri: &str, map_config: &MapConfig) -> DocKind {
    if uri.replace('\\', "/").ends_with(".yml") {
        DocKind::Loc
    } else if is_line_data_uri(uri, map_config) {
        DocKind::LineData
    } else {
        DocKind::Script
    }
}

/// A borrowed view of one document: its URI, live text, kind, and lazily built
/// UTF-16 conversions.
///
/// Phase 0 skeleton: the accessors are wired into handlers in Phase 1, so they
/// carry a narrow `allow(dead_code)` until then; the unit tests below exercise
/// them now.
#[allow(dead_code)]
pub(crate) struct DocumentSnapshot<'a> {
    uri: &'a str,
    text: &'a str,
    kind: DocKind,
    line_index: OnceLock<LineIndex>,
    range_mapper: OnceLock<RangeMapper>,
}

#[allow(dead_code)]
impl<'a> DocumentSnapshot<'a> {
    pub(crate) fn new(uri: &'a str, text: &'a str, map_config: &MapConfig) -> Self {
        Self {
            uri,
            text,
            kind: classify_doc_kind(uri, map_config),
            line_index: OnceLock::new(),
            range_mapper: OnceLock::new(),
        }
    }

    pub(crate) fn uri(&self) -> &'a str {
        self.uri
    }

    pub(crate) fn text(&self) -> &'a str {
        self.text
    }

    pub(crate) fn kind(&self) -> DocKind {
        self.kind
    }

    /// UTF-8 byte ↔ UTF-16 code-unit index, built on first use.
    pub(crate) fn line_index(&self) -> &LineIndex {
        self.line_index.get_or_init(|| LineIndex::new(self.text))
    }

    /// AST-byte-column → LSP UTF-16 range mapper, built on first use.
    pub(crate) fn range_mapper(&self) -> &RangeMapper {
        self.range_mapper
            .get_or_init(|| RangeMapper::new(self.text))
    }

    /// Map an AST byte-column range to an LSP UTF-16 range.
    pub(crate) fn lsp_range(&self, range: &ast::Range) -> LspRange {
        self.range_mapper().range(range)
    }
}

/// An owned request-scoped view of one open document: a cheap `Arc` clone of
/// the live buffer text (no map guard held across awaits), the classified
/// [`DocKind`], and lazily built UTF-16 conversions.
///
/// Handlers take one through [`Backend::doc_view`] and branch on
/// [`DocView::kind`] instead of repeating `.yml` / `is_line_data_uri(
/// map_config_for_uri(..))` checks, and share one range mapper per request.
pub(crate) struct DocView {
    /// Kept for the next migration stages (handlers that need the URI back);
    /// exercised by the unit test below.
    #[cfg_attr(not(test), allow(dead_code))]
    uri: String,
    text: Arc<String>,
    kind: DocKind,
    #[cfg_attr(not(test), allow(dead_code))]
    line_index: OnceLock<LineIndex>,
    range_mapper: OnceLock<RangeMapper>,
}

impl DocView {
    pub(crate) fn new(uri: String, text: Arc<String>, map_config: &MapConfig) -> Self {
        let kind = classify_doc_kind(&uri, map_config);
        Self {
            uri,
            text,
            kind,
            line_index: OnceLock::new(),
            range_mapper: OnceLock::new(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn uri(&self) -> &str {
        &self.uri
    }

    pub(crate) fn text(&self) -> &str {
        self.text.as_str()
    }

    pub(crate) fn kind(&self) -> DocKind {
        self.kind
    }

    /// UTF-8 byte ↔ UTF-16 code-unit index, built on first use.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn line_index(&self) -> &LineIndex {
        self.line_index.get_or_init(|| LineIndex::new(self.text()))
    }

    /// AST-byte-column → LSP UTF-16 range mapper, built on first use.
    pub(crate) fn range_mapper(&self) -> &RangeMapper {
        self.range_mapper
            .get_or_init(|| RangeMapper::new(self.text()))
    }

    /// Map an AST byte-column range to an LSP UTF-16 range.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn lsp_range(&self, range: &ast::Range) -> LspRange {
        self.range_mapper().range(range)
    }
}

impl crate::backend::Backend {
    /// Snapshot of an open document for one request: live text (cheap `Arc`
    /// clone), kind from the URI + map config, lazy UTF-16 helpers.
    /// `None` when `uri` is not an open document.
    pub(crate) fn doc_view(&self, uri: &str) -> Option<DocView> {
        let text = self.documents.get(uri)?.value().clone();
        let map_config = self.map_config_for_uri(uri);
        Some(DocView::new(uri.to_string(), text, &map_config))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_map() -> MapConfig {
        MapConfig::default()
    }

    #[test]
    fn doc_kind_matches_handler_dispatch() {
        let map = default_map();
        // Loc: any .yml (the capability handlers check the extension alone).
        assert_eq!(
            classify_doc_kind("file:///mod/localisation/english/test_l_english.yml", &map),
            DocKind::Loc
        );
        // Script: ordinary .txt, .gfx and .gui.
        assert_eq!(
            classify_doc_kind("file:///mod/common/ideas/00_ideas.txt", &map),
            DocKind::Script
        );
        assert_eq!(
            classify_doc_kind("file:///mod/interface/00_sprites.gfx", &map),
            DocKind::Script
        );
        assert_eq!(
            classify_doc_kind("file:///mod/interface/00_window.gui", &map),
            DocKind::Script
        );
        // Line data: map tables, csv, and the configured adjacencies csv.
        assert_eq!(
            classify_doc_kind("file:///mod/map/unitstacks.txt", &map),
            DocKind::LineData
        );
        assert_eq!(
            classify_doc_kind("file:///mod/map/definition.csv", &map),
            DocKind::LineData
        );
        assert_eq!(
            classify_doc_kind("file:///mod/map/adjacencies.csv", &map),
            DocKind::LineData
        );
        // adjacency_rules.txt is script, not line data (documented invariant).
        assert_eq!(
            classify_doc_kind("file:///mod/map/adjacency_rules.txt", &map),
            DocKind::Script
        );
    }

    #[test]
    fn custom_map_names_classify_as_line_data() {
        let map = MapConfig {
            definitions: "provinces.csv".to_string(),
            adjacencies: "links.csv".to_string(),
        };
        assert_eq!(
            classify_doc_kind("file:///mod/map/provinces.csv", &map),
            DocKind::LineData
        );
        assert_eq!(
            classify_doc_kind("file:///mod/map/links.csv", &map),
            DocKind::LineData
        );
        // Other csv files are line data through the `.csv` rule regardless.
        assert_eq!(
            classify_doc_kind("file:///mod/map/other.csv", &map),
            DocKind::LineData
        );
    }

    #[test]
    fn snapshot_ranges_match_a_fresh_range_mapper() {
        let text = "name = \"café §A\"\nvalue = \"🔥 x\"\n";
        let map = default_map();
        let snap = DocumentSnapshot::new("file:///mod/common/ideas/x.txt", text, &map);
        let range = ast::Range {
            start_line: 0,
            start_col: 7,
            end_line: 1,
            end_col: 9,
        };
        assert_eq!(snap.lsp_range(&range), RangeMapper::new(text).range(&range));
        assert_eq!(
            snap.line_index().byte_to_utf16(text.len()),
            LineIndex::new(text).byte_to_utf16(text.len())
        );
        assert_eq!(snap.kind(), DocKind::Script);
        assert_eq!(snap.uri(), "file:///mod/common/ideas/x.txt");
        assert_eq!(snap.text(), text);
    }

    #[test]
    fn doc_view_keeps_arc_text_kind_and_lazy_mappers() {
        let map = default_map();
        let text = Arc::new("name = \"café §A\"\n".to_string());
        let view = DocView::new(
            "file:///mod/common/ideas/x.txt".to_string(),
            text.clone(),
            &map,
        );
        assert_eq!(view.uri(), "file:///mod/common/ideas/x.txt");
        assert_eq!(view.kind(), DocKind::Script);
        assert_eq!(view.text(), text.as_str());
        let range = ast::Range {
            start_line: 0,
            start_col: 7,
            end_line: 0,
            end_col: 15,
        };
        assert_eq!(
            view.lsp_range(&range),
            RangeMapper::new(text.as_str()).range(&range)
        );
        assert_eq!(
            view.line_index().byte_to_utf16(text.len()),
            LineIndex::new(text.as_str()).byte_to_utf16(text.len())
        );
    }
}

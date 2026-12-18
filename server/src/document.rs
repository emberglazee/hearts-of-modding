//! Per-document snapshot: the live text plus the UTF-16 conversion helpers
//! shared by every LSP capability.
//!
//! Phase 0 skeleton of the document layer. Today it bundles values handlers
//! rebuild ad hoc at each request (`RangeMapper::new(content)` per request,
//! `.yml` / line-data kind checks at each dispatch) behind one type. A later
//! phase grows it into the `DocumentStore` snapshot that also hands out the
//! cached AST and loc parse.

use std::sync::OnceLock;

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
/// The single URI-level definition: `Backend::is_line_data_uri` delegates
/// here, and the body stays identical to its old inline check (configured
/// `adjacencies` filename first, then `incremental_scanner::is_line_data_path`).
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
}

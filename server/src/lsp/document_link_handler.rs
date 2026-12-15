//! Document links: clickable references to other files.
//!
//! Three link families, all resolved from existing scanner indexes:
//! - localization keys: values of loc-bearing script keys (`title`, `desc`,
//!   `name`, `text`, `tooltip`, `*_tooltip`, `localization_key`, ...) that
//!   name a scanned loc entry link to the loc file that defines the key;
//!   `$KEY$` placeholders in localization values link to the defining loc
//!   file. The key table is `utils::loc_preview::loc_reference_kind`, shared
//!   with the localization inlay hints: country tags, ideologies and
//!   idea/focus ids all have same-named loc keys, so matching every script
//!   value against the loc index turns `tag = GER` or `ideology = fascism`
//!   into loc links.
//! - sprite references: script values that match a scanned sprite name link
//!   to the `.gfx` file that defines it.
//! - texture paths: values of `texturefile` / `texturefile1` / `texturefile2`
//!   / `animationtexturefile` resolve against the root stack (workspace
//!   first, game path last) and link to the image file.
//!
//! Links whose target resolves to the current document are dropped: a
//! DocumentLink target carries no line/column, so a self-link would only
//! re-open the file at the top. Line-data files have no links.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use dashmap::DashMap;
use tower_lsp_server::ls_types::{DocumentLink, Uri};

use crate::data::interner::InternedStr;
use crate::data::layered_value::LayeredValue;
use crate::lsp::text_scan::{LineOffsets, Span, collect_loc_data, strip_bom};
use crate::parser::ast;
use crate::parser::loc_parser::LocEntry;
use crate::scanner::sprite_scanner::Sprite;
use crate::utils::lsp_convert::RangeMapper;

/// Scanner-data indexes and filesystem roots needed to resolve link targets.
pub(crate) struct LinkIndex<'a> {
    pub localization: &'a DashMap<InternedStr, LayeredValue<LocEntry>>,
    pub sprites: &'a DashMap<InternedStr, LayeredValue<Sprite>>,
    /// Root stack in scan order (lowest priority first: game path, dependency
    /// mods, workspace) — resolvers walk it in reverse.
    pub roots: &'a [PathBuf],
    /// Canonical path of the document being linked, for self-link filtering.
    pub current_path: Option<&'a Path>,
}

fn is_localization_reference_key(key: &str) -> bool {
    crate::utils::loc_preview::is_loc_reference_key(key)
}

fn is_texture_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "texturefile" | "texturefile1" | "texturefile2" | "animationtexturefile"
    )
}

fn loc_definition(index: &LinkIndex, key: &str) -> Option<(PathBuf, u32)> {
    let layered = index.localization.get(key)?;
    let entry = layered.resolve();
    Some((PathBuf::from(&*entry.path), entry.range.start_line))
}

fn sprite_definition(index: &LinkIndex, name: &str) -> Option<(PathBuf, u32)> {
    let layered = index.sprites.get(name)?;
    let sprite = layered.resolve();
    Some((PathBuf::from(&*sprite.path), sprite.range.start_line))
}

fn same_file(target: &Path, current: Option<&Path>) -> bool {
    let Some(current) = current else {
        return false;
    };
    target == current || target.canonicalize().ok().as_deref() == Some(current)
}

fn file_label(path: &Path, roots: &[PathBuf]) -> String {
    for root in roots.iter().rev() {
        if let Ok(rel) = path.strip_prefix(root) {
            return rel.to_string_lossy().replace('\\', "/");
        }
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Resolve a mod-relative asset path (`gfx/...`) to the winning root file.
/// Workspace layers shadow the game path, matching the overlay's priorities.
fn resolve_asset_path(value: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let normalized = value.trim().replace('\\', "/");
    let relative = normalized.trim_start_matches('/');
    let mut rel_path = PathBuf::new();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            _ => rel_path.push(part),
        }
    }
    if rel_path.as_os_str().is_empty() {
        return None;
    }
    for root in roots.iter().rev() {
        let candidate = root.join(&rel_path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn finish_links(mut links: Vec<DocumentLink>) -> Option<Vec<DocumentLink>> {
    links.sort_by_key(|link| {
        (
            link.range.start.line,
            link.range.start.character,
            link.range.end.line,
            link.range.end.character,
        )
    });
    links.dedup_by(|a, b| a.range == b.range);
    (!links.is_empty()).then_some(links)
}

struct LinkBuilder<'a, 'b> {
    index: &'a LinkIndex<'b>,
    source: &'a str,
    offsets: LineOffsets,
    mapper: RangeMapper,
    texture_cache: HashMap<String, Option<PathBuf>>,
    links: Vec<DocumentLink>,
}

impl LinkBuilder<'_, '_> {
    fn push_link(&mut self, span: Span, target: &Path, tooltip: String) {
        if same_file(target, self.index.current_path) {
            return;
        }
        let Some(uri) = Uri::from_file_path(target) else {
            return;
        };
        self.links.push(DocumentLink {
            range: self.mapper.range(&self.offsets.to_ast_range(span)),
            target: Some(uri),
            tooltip: Some(tooltip),
            data: None,
        });
    }

    fn walk_entries(&mut self, entries: &[ast::Entry]) {
        for entry in entries {
            match entry {
                ast::Entry::Assignment(assignment) => {
                    let key = assignment.key_text(self.source).to_string();
                    self.consider(Some(&key), &assignment.value);
                }
                ast::Entry::Value(nodeed) => self.consider(None, nodeed),
                ast::Entry::Comment(_, _) => {}
            }
        }
    }

    fn consider(&mut self, key: Option<&str>, nodeed: &ast::NodeedValue) {
        match &nodeed.value {
            ast::Value::Block(entries) => self.walk_entries(entries),
            ast::Value::TaggedBlock(_, entries, _) => self.walk_entries(entries),
            ast::Value::String(byte_span) => {
                let span = (byte_span.start, byte_span.end);
                let Some(value) = self.source.get(span.0..span.1).map(str::to_string) else {
                    return;
                };
                self.emit_value_link(key, span, &value);
            }
            ast::Value::QuotedString(_) => {
                let span = self.offsets.ast_to_span(&nodeed.range);
                let Some(value) = nodeed.value.as_str(self.source).map(str::to_string) else {
                    return;
                };
                self.emit_value_link(key, span, &value);
            }
            _ => {}
        }
    }

    fn emit_value_link(&mut self, key: Option<&str>, span: Span, value: &str) {
        if let Some(key) = key {
            if is_texture_key(key) {
                let target = match self.texture_cache.get(value) {
                    Some(hit) => hit.clone(),
                    None => {
                        let resolved = resolve_asset_path(value, self.index.roots);
                        self.texture_cache
                            .insert(value.to_string(), resolved.clone());
                        resolved
                    }
                };
                if let Some(target) = target {
                    let tooltip = format!(
                        "Texture {value} — {}",
                        file_label(&target, self.index.roots)
                    );
                    self.push_link(span, &target, tooltip);
                }
                return;
            }
            if is_localization_reference_key(key) {
                if let Some((path, line)) = loc_definition(self.index, value) {
                    let tooltip = format!(
                        "Localization key {value} — {}:{}",
                        file_label(&path, self.index.roots),
                        line + 1
                    );
                    self.push_link(span, &path, tooltip);
                    return;
                }
            }
        }
        if let Some((path, line)) = sprite_definition(self.index, value) {
            let tooltip = format!(
                "Sprite {value} — {}:{}",
                file_label(&path, self.index.roots),
                line + 1
            );
            self.push_link(span, &path, tooltip);
        }
    }
}

/// Document links for a script document (`hoi4`, including `.gfx`/`.gui`).
pub(crate) fn script_links(script: &ast::Script, index: &LinkIndex) -> Option<Vec<DocumentLink>> {
    let source: &str = &script.source;
    let mut builder = LinkBuilder {
        index,
        source,
        offsets: LineOffsets::new(source),
        mapper: RangeMapper::new(source),
        texture_cache: HashMap::new(),
        links: Vec::new(),
    };
    builder.walk_entries(&script.entries);
    finish_links(builder.links)
}

/// Document links for a localization file (`hoi4-localisation`).
pub(crate) fn loc_links(text: &str, index: &LinkIndex) -> Option<Vec<DocumentLink>> {
    let (clean, shift) = strip_bom(text);
    let offsets = LineOffsets::new(text);
    let mapper = RangeMapper::new(text);
    let data = collect_loc_data(clean);
    let mut links = Vec::new();
    for reference in &data.refs {
        let Some(name) = clean
            .get(reference.name.0..reference.name.1)
            .map(str::to_string)
        else {
            continue;
        };
        let Some((path, line)) = loc_definition(index, &name) else {
            continue;
        };
        if same_file(&path, index.current_path) {
            continue;
        }
        let Some(uri) = Uri::from_file_path(&path) else {
            continue;
        };
        let span = (reference.name.0 + shift, reference.name.1 + shift);
        links.push(DocumentLink {
            range: mapper.range(&offsets.to_ast_range(span)),
            target: Some(uri),
            tooltip: Some(format!(
                "Localization key {name} — {}:{}",
                file_label(&path, index.roots),
                line + 1
            )),
            data: None,
        });
    }
    finish_links(links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parser::parse_script;
    use std::sync::Arc;

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "hom_doclink_{name}_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let path = self.root.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&path, content).unwrap();
            path
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn loc_entry(key: &str, path: &Path, line: u32) -> LocEntry {
        LocEntry {
            key: Arc::from(key),
            value: String::new(),
            range: ast::Range {
                start_line: line,
                start_col: 0,
                end_line: line,
                end_col: key.len() as u32,
            },
            path: Arc::from(path.to_string_lossy().as_ref()),
            value_start_col: 0,
            version: None,
            version_range: None,
        }
    }

    fn sprite(name: &str, path: &Path, line: u32) -> Sprite {
        Sprite {
            name: name.to_string(),
            texture_file: String::new(),
            path: Arc::from(path.to_string_lossy().as_ref()),
            range: ast::Range {
                start_line: line,
                start_col: 0,
                end_line: line,
                end_col: 1,
            },
        }
    }

    fn insert_loc(
        map: &DashMap<InternedStr, LayeredValue<LocEntry>>,
        key: &str,
        path: &Path,
        line: u32,
    ) {
        map.insert(
            Arc::from(key),
            LayeredValue::new(loc_entry(key, path, line)),
        );
    }

    fn insert_sprite(
        map: &DashMap<InternedStr, LayeredValue<Sprite>>,
        name: &str,
        path: &Path,
        line: u32,
    ) {
        map.insert(Arc::from(name), LayeredValue::new(sprite(name, path, line)));
    }

    fn link_tuples(links: Option<Vec<DocumentLink>>) -> Vec<((u32, u32), (u32, u32), String)> {
        links
            .unwrap_or_default()
            .into_iter()
            .map(|link| {
                (
                    (link.range.start.line, link.range.start.character),
                    (link.range.end.line, link.range.end.character),
                    link.target.unwrap().to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn script_loc_key_values_link_to_loc_file() {
        let tree = TempTree::new("loc_link");
        let loc_path = tree.write(
            "localisation/english/a_l_english.yml",
            "l_english:\n TEST_KEY: \"x\"\n",
        );
        let localization = DashMap::new();
        insert_loc(&localization, "TEST_KEY", &loc_path, 1);
        let sprites = DashMap::new();
        let roots = vec![tree.root.clone()];
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };

        let text = "country_event = {\n\ttitle = TEST_KEY\n\tshow_ideas_tooltip = TEST_KEY\n\tset_country_flag = TEST_KEY\n}\n";
        let (script, _) = parse_script(text);
        let links = link_tuples(script_links(&script, &index));
        let uri = Uri::from_file_path(&loc_path).unwrap().to_string();
        assert_eq!(
            links,
            vec![((1, 9), (1, 17), uri.clone()), ((2, 22), (2, 30), uri),]
        );
    }

    #[test]
    fn script_non_loc_keys_and_missing_keys_do_not_link() {
        let tree = TempTree::new("no_false_links");
        let loc_path = tree.write(
            "localisation/english/a_l_english.yml",
            "l_english:\n GER: \"x\"\n fascism: \"x\"\n",
        );
        let localization = DashMap::new();
        insert_loc(&localization, "GER", &loc_path, 1);
        insert_loc(&localization, "fascism", &loc_path, 2);
        let sprites = DashMap::new();
        let roots = vec![tree.root.clone()];
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };

        let text = "tag = GER\nideology = fascism\ntitle = MISSING_KEY\nadd_ideas = GER\n";
        let (script, _) = parse_script(text);
        assert!(script_links(&script, &index).is_none());
    }

    #[test]
    fn script_links_use_the_shared_loc_reference_key_table() {
        let tree = TempTree::new("shared_loc_keys");
        let loc_path = tree.write(
            "localisation/english/a_l_english.yml",
            "l_english:\n KEY: \"x\"\n",
        );
        let localization = DashMap::new();
        insert_loc(&localization, "KEY", &loc_path, 1);
        let sprites = DashMap::new();
        let roots = vec![tree.root.clone()];
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };

        // Strict keys added by sharing the table with the inlay provider:
        // flavor and custom_tooltip now link just like title/desc.
        let text = "flavor = KEY\ncustom_tooltip = KEY\n";
        let (script, _) = parse_script(text);
        let links = link_tuples(script_links(&script, &index));
        assert_eq!(links.len(), 2, "both shared-table keys link: {links:?}");
    }

    #[test]
    fn script_quoted_loc_value_links_whole_literal() {
        let tree = TempTree::new("quoted_loc");
        let loc_path = tree.write(
            "localisation/english/a_l_english.yml",
            "l_english:\n TEST_KEY: \"x\"\n",
        );
        let localization = DashMap::new();
        insert_loc(&localization, "TEST_KEY", &loc_path, 1);
        let sprites = DashMap::new();
        let roots = vec![tree.root.clone()];
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };

        let text = "title = \"TEST_KEY\"\n";
        let (script, _) = parse_script(text);
        let links = link_tuples(script_links(&script, &index));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, (0, 8));
        assert_eq!(links[0].1, (0, 18));
    }

    #[test]
    fn script_texture_path_resolves_workspace_over_game() {
        let tree = TempTree::new("textures");
        let game = tree.root.join("game");
        let workspace = tree.root.join("workspace");
        std::fs::create_dir_all(game.join("gfx")).unwrap();
        std::fs::create_dir_all(workspace.join("gfx")).unwrap();
        std::fs::write(game.join("gfx/test.dds"), b"game").unwrap();
        let winning = workspace.join("gfx/test.dds");
        std::fs::write(&winning, b"workspace").unwrap();
        let localization = DashMap::new();
        let sprites = DashMap::new();
        let roots = vec![game.clone(), workspace.clone()];
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };

        let text = "spriteTypes = {\n\tspriteType = {\n\t\ttexturefile = \"gfx/test.dds\"\n\t\ttexturefile1 = \"gfx/missing.dds\"\n\t\ttexturefile2 = \"../escape.dds\"\n\t}\n}\n";
        let (script, _) = parse_script(text);
        let links = link_tuples(script_links(&script, &index));
        assert_eq!(
            links,
            vec![(
                (2, 16),
                (2, 30),
                Uri::from_file_path(&winning).unwrap().to_string()
            )]
        );
    }

    #[test]
    fn script_sprite_reference_links_and_self_definition_is_skipped() {
        let tree = TempTree::new("sprites");
        let gfx_path = tree.write("interface/x.gfx", "spriteTypes = {}\n");
        let localization = DashMap::new();
        let sprites = DashMap::new();
        insert_sprite(&sprites, "GFX_x", &gfx_path, 7);
        let roots = vec![tree.root.clone()];
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };

        let text = "option = { picture = GFX_x }\n";
        let (script, _) = parse_script(text);
        let links = link_tuples(script_links(&script, &index));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, (0, 21));
        assert_eq!(links[0].1, (0, 26));

        let gfx_text = "name = \"GFX_x\"\n";
        let (gfx_script, _) = parse_script(gfx_text);
        let index_self = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: Some(&gfx_path),
        };
        assert!(script_links(&gfx_script, &index_self).is_none());
    }

    #[test]
    fn loc_placeholder_links_to_other_loc_file() {
        let tree = TempTree::new("loc_placeholder");
        let other = tree.write(
            "localisation/english/other_l_english.yml",
            "l_english:\n KEY_A: \"x\"\n",
        );
        let current = tree.write(
            "localisation/english/current_l_english.yml",
            "l_english:\n KEY_B: \"Uses $KEY_A$ here\"\n",
        );
        let localization = DashMap::new();
        insert_loc(&localization, "KEY_A", &other, 0);
        insert_loc(&localization, "KEY_B", &current, 1);
        let sprites = DashMap::new();
        let roots = vec![tree.root.clone()];
        let text = "l_english:\n KEY_B: \"Uses $KEY_A$ here\"\n";

        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };
        let links = link_tuples(loc_links(text, &index));
        assert_eq!(
            links,
            vec![(
                (1, 15),
                (1, 20),
                Uri::from_file_path(&other).unwrap().to_string()
            )]
        );

        let index_self = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: Some(&other),
        };
        assert!(loc_links(text, &index_self).is_none());
    }

    #[test]
    fn resolve_asset_path_normalizes_separators_and_rejects_escape() {
        let tree = TempTree::new("resolve_path");
        let file = tree.write("gfx/interface/x.dds", "x");
        let roots = vec![tree.root.clone()];
        assert_eq!(
            resolve_asset_path("gfx//interface//x.dds", &roots),
            Some(file.clone())
        );
        assert_eq!(
            resolve_asset_path("gfx\\interface\\x.dds", &roots),
            Some(file)
        );
        assert_eq!(resolve_asset_path("gfx/../../escape.dds", &roots), None);
        assert_eq!(resolve_asset_path("gfx/missing.dds", &roots), None);
    }

    #[test]
    fn loc_placeholder_unknown_key_has_no_link() {
        let localization = DashMap::new();
        let sprites = DashMap::new();
        let roots: Vec<PathBuf> = Vec::new();
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };
        let text = "l_english:\n KEY_B: \"Uses $MISSING$ here\"\n";
        assert!(loc_links(text, &index).is_none());
    }

    #[test]
    fn loc_bom_placeholder_columns_are_shifted() {
        let tree = TempTree::new("loc_bom");
        let other = tree.write(
            "localisation/english/other_l_english.yml",
            "l_english:\n KEY: \"x\"\n",
        );
        let localization = DashMap::new();
        insert_loc(&localization, "KEY", &other, 0);
        let sprites = DashMap::new();
        let roots = vec![tree.root.clone()];
        let index = LinkIndex {
            localization: &localization,
            sprites: &sprites,
            roots: &roots,
            current_path: None,
        };
        let text = "\u{feff}l_english:\n KEY: \"$KEY$\"\n";
        let links = link_tuples(loc_links(text, &index));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, (1, 8));
        assert_eq!(links[0].1, (1, 11));
    }
}

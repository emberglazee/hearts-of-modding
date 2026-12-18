//! Scanner-derived semantic context: token keywords, the entity-name map and
//! the lazy completion-entity catalogue (ARCH-12 `SemanticContext` cut).
//!
//! Extracted from `Backend` so the token-keyword / entity-name / completion
//! caches and their rebuild policy live in one place. `Backend` keeps thin
//! wrappers (`update_entity_token_context`, `build_semantic_token_context`,
//! `ensure_completion_entity_cache`) forwarding here with `&ScannerData`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use arc_swap::ArcSwap;

use crate::backend::{BUILDING_MODIFIER_PREFIXES, IDEOLOGY_MODIFIER_SUFFIXES};
use crate::data::entity_lookup;
use crate::data::scanner_data::ScannerData;

pub(crate) struct SemanticContext {
    /// Base static token keywords — computed once from TRIGGERS, EFFECTS,
    /// MODIFIERS, DEFINITIONS, SCOPES and the hardcoded keyword list.
    base_token_keywords: Arc<HashSet<String>>,
    /// Base keywords merged with dynamic ideology/building-derived keywords.
    token_keywords: ArcSwap<HashSet<String>>,
    /// Entity names from scanner data (builtin dynamic names merged in).
    entity_token_context: ArcSwap<HashMap<String, entity_lookup::EntityKind>>,
    /// Prebuilt completion catalogue for scanner-derived entities.
    completion_entity_cache: ArcSwap<Vec<tower_lsp_server::ls_types::CompletionItem>>,
    /// Set when scanner data changed; consumed by `ensure_completion_entity_cache`.
    completion_cache_dirty: AtomicBool,
}

impl SemanticContext {
    pub(crate) fn new(base_keywords: Arc<HashSet<String>>) -> Self {
        Self {
            token_keywords: ArcSwap::from_pointee((*base_keywords).clone()),
            base_token_keywords: base_keywords,
            entity_token_context: ArcSwap::from_pointee(HashMap::new()),
            completion_entity_cache: ArcSwap::from_pointee(Vec::new()),
            completion_cache_dirty: AtomicBool::new(true),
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
    pub(crate) fn build_token_context(
        &self,
        scanner_data: &ScannerData,
    ) -> crate::lsp::semantic_tokens::SemanticTokenContext {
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
        for entry in scanner_data.equipments.iter() {
            if let Some(ty) = entry.value().resolve().group_type.as_ref() {
                equipment_groups.insert(ty.clone());
            }
        }
        crate::lsp::semantic_tokens::SemanticTokenContext::new(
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
    pub(crate) fn update_from_scan(&self, scanner_data: &ScannerData) {
        let lookup = entity_lookup::EntityLookup::new(scanner_data);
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
        for ik in build_dynamic_ideology_keywords(scanner_data) {
            keywords.insert(ik);
        }
        // Same pattern for per-building construction/repair modifiers
        // (`production_speed_<building>_factor` etc.) — building names come
        // from the scan, so mod-added buildings highlight with no data change.
        for bk in build_dynamic_building_keywords(scanner_data) {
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
        scanner_data: &ScannerData,
    ) -> Arc<Vec<tower_lsp_server::ls_types::CompletionItem>> {
        if self.completion_cache_dirty.swap(false, Ordering::AcqRel) {
            let cache = Arc::new(self.build_completion_entity_cache(scanner_data));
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
    fn build_completion_entity_cache(
        &self,
        scanner_data: &ScannerData,
    ) -> Vec<tower_lsp_server::ls_types::CompletionItem> {
        use tower_lsp_server::ls_types::{CompletionItem, CompletionItemKind, Documentation};
        let mut items: Vec<CompletionItem> = Vec::new();
        let sd = scanner_data;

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

use crate::ScannerData;
use crate::data::interner::InternedStr;
use crate::parser::ast;
use crate::scanner::incremental_scanner::{index_key, path_matches};
use crate::standard_scanners;
use crate::utils::lsp_convert::{is_pos_in_range, to_byte_position};
use std::collections::HashMap;
use tower_lsp_server::ls_types::Position;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// Closed set of entity kinds. The map/logistics families
/// (`SupplyNode`, `Railway`, `MapBuilding`, `UnitStack`, `WeatherPosition`,
/// `Adjacency`) have no lookup path that constructs them yet — goto-definition
/// resolves script entities only — but they document the mapping.
#[allow(dead_code)]
pub enum EntityKind {
    ScriptedTrigger,
    ScriptedEffect,
    ScriptedLoc,
    Ideology,
    SubIdeology,
    Trait,
    Sprite,
    Idea,
    Character,
    Event,
    Focus,
    Ability,
    AceModifier,
    Achievement,
    AiArea,
    Variable,
    Array,
    EventTarget,
    CustomModifier,
    MusicAsset,
    MusicStation,
    Song,
    Sound,
    SoundEffect,
    Falloff,
    SoundCategory,
    AdjacencyRule,
    BalanceOfPower,
    EventNamespace,
    StrategicRegion,
    TerrainCategory,
    Portrait,
    Building,
    AiStrategyPlan,
    Province,
    State,
    SupplyNode,
    Railway,
    MapBuilding,
    UnitStack,
    WeatherPosition,
    Adjacency,
    Localization,
    ModifierMapping,
    CountryTag,
    ColorCode,
    Decision,
    DecisionCategory,
    Resource,
    StateCategory,
    OobDivisionTemplate,
    OobFleet,
    UnitType,
    Equipment,
    Technology,
    TechnologyTag,
    Operation,
    OperationPhase,
    OperationToken,
}

/// Semantic-token role of an entity kind. `lsp::semantic_tokens` maps each
/// role to its legend index; keeping the classification on the data side puts
/// colour metadata next to `EntityKind` (the start of the `EntitySpec` seam).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SemanticRole {
    Function,
    Enum,
    EnumMember,
    Struct,
    Class,
    Event,
    Property,
    Type,
    Variable,
    String,
}

impl EntityKind {
    /// Semantic-token role for this kind (drives the colour of definition and
    /// reference tokens in semantic tokens).
    pub(crate) fn semantic_role(self) -> SemanticRole {
        match self {
            // Callable/behavioural constructs → Function
            EntityKind::ScriptedTrigger
            | EntityKind::ScriptedEffect
            | EntityKind::ScriptedLoc
            | EntityKind::Ability
            | EntityKind::AdjacencyRule => SemanticRole::Function,

            // Named categories → Enum
            EntityKind::Ideology
            | EntityKind::SoundCategory
            | EntityKind::StateCategory
            | EntityKind::DecisionCategory
            | EntityKind::TechnologyTag => SemanticRole::Enum,

            // Members of named categories → EnumMember
            EntityKind::SubIdeology | EntityKind::ColorCode | EntityKind::Resource => {
                SemanticRole::EnumMember
            }

            // Data structures → Struct
            EntityKind::Trait
            | EntityKind::Character
            | EntityKind::Building
            | EntityKind::Equipment => SemanticRole::Struct,

            // Named concept definitions → Class
            EntityKind::Idea
            | EntityKind::AiArea
            | EntityKind::AiStrategyPlan
            | EntityKind::Technology
            | EntityKind::Operation => SemanticRole::Class,

            // Narrative / event-like → Event
            EntityKind::Event | EntityKind::Focus | EntityKind::Achievement => SemanticRole::Event,

            // Asset references → Property
            EntityKind::Sprite
            | EntityKind::MusicAsset
            | EntityKind::MusicStation
            | EntityKind::Song
            | EntityKind::Sound
            | EntityKind::SoundEffect
            | EntityKind::Falloff
            | EntityKind::Portrait
            | EntityKind::CustomModifier
            | EntityKind::ModifierMapping => SemanticRole::Property,

            // Identifiers → Type
            EntityKind::CountryTag
            | EntityKind::StrategicRegion
            | EntityKind::State
            | EntityKind::Province => SemanticRole::Type,

            EntityKind::Variable | EntityKind::EventTarget => SemanticRole::Variable,

            // Arrays — distinct from scalars: Type for `array = my_array` vs
            // Variable for `var = my_var`. Builtins and user arrays both.
            EntityKind::Array => SemanticRole::Type,

            EntityKind::Localization => SemanticRole::String,

            // Unit type names (infantry, engineer, ...) → Type
            EntityKind::OobDivisionTemplate | EntityKind::OobFleet | EntityKind::UnitType => {
                SemanticRole::Type
            }

            // Intelligence operation phase/token members → EnumMember
            EntityKind::OperationPhase | EntityKind::OperationToken => SemanticRole::EnumMember,

            // Fallback for any unexpected kind
            _ => SemanticRole::Type,
        }
    }

    /// Workspace-symbol kind for entity kinds that `lsp::workspace_symbols`
    /// enumerates (`None` for kinds with no workspace-symbol row). Single
    /// source for the SymbolKind literals the symbol loops used to hardcode.
    pub(crate) fn symbol_kind(self) -> Option<tower_lsp_server::ls_types::SymbolKind> {
        use tower_lsp_server::ls_types::SymbolKind;
        Some(match self {
            EntityKind::CustomModifier => SymbolKind::PROPERTY,
            EntityKind::Achievement | EntityKind::Event => SymbolKind::EVENT,
            EntityKind::Idea => SymbolKind::CLASS,
            EntityKind::Trait => SymbolKind::STRUCT,
            EntityKind::ScriptedTrigger
            | EntityKind::ScriptedEffect
            | EntityKind::ScriptedLoc
            | EntityKind::AdjacencyRule
            | EntityKind::Ability => SymbolKind::FUNCTION,
            EntityKind::State
            | EntityKind::SupplyNode
            | EntityKind::Railway
            | EntityKind::MapBuilding
            | EntityKind::UnitStack
            | EntityKind::WeatherPosition
            | EntityKind::Adjacency
            | EntityKind::StrategicRegion
            | EntityKind::Technology => SymbolKind::OBJECT,
            EntityKind::Localization => SymbolKind::STRING,
            EntityKind::Ideology | EntityKind::Portrait => SymbolKind::ENUM,
            EntityKind::SubIdeology => SymbolKind::ENUM_MEMBER,
            EntityKind::Sprite | EntityKind::ColorCode => SymbolKind::CONSTANT,
            EntityKind::Character => SymbolKind::STRUCT,
            EntityKind::Variable => SymbolKind::VARIABLE,
            EntityKind::Sound
            | EntityKind::SoundEffect
            | EntityKind::Falloff
            | EntityKind::SoundCategory => SymbolKind::EVENT,
            EntityKind::TechnologyTag => SymbolKind::NAMESPACE,
            EntityKind::UnitType => SymbolKind::CLASS,
            _ => return None,
        })
    }

    /// True for the symbol families the rename capability edits
    /// (`Event`, `ScriptedTrigger`, `ScriptedEffect`, `Idea`, `Character`,
    /// `Variable`, `Ability`, `ColorCode`). Single source for rename
    /// eligibility (`lsp::rename`).
    pub(crate) fn is_renameable(self) -> bool {
        matches!(
            self,
            EntityKind::Event
                | EntityKind::ScriptedTrigger
                | EntityKind::ScriptedEffect
                | EntityKind::Idea
                | EntityKind::Character
                | EntityKind::Variable
                | EntityKind::Ability
                | EntityKind::ColorCode
        )
    }
}

#[derive(Debug, Clone)]
pub struct EntityLocation {
    /// Constructed at every result site; no live reader yet.
    #[allow(dead_code)]
    pub kind: EntityKind,
    pub range: ast::Range,
    pub path: InternedStr,
}

pub struct EntityLookup<'a> {
    data: &'a ScannerData,
}

impl<'a> EntityLookup<'a> {
    pub fn new(data: &'a ScannerData) -> Self {
        EntityLookup { data }
    }

    pub fn find_definition(&self, key: &str) -> Vec<EntityLocation> {
        let mut results = Vec::new();

        macro_rules! try_lookup {
            ($kind:ident, $name:ident) => {
                if let Some(entity) = self.data.$name.get(key) {
                    results.push(EntityLocation {
                        kind: EntityKind::$kind,
                        range: entity.range.clone(),
                        path: entity.path.clone(),
                    });
                }
            };
        }

        // Standard scanners (generated from the descriptor table)
        macro_rules! std_lookup_get {
            ($(($module:ident, $ty:ident, $kind:ident, $field:ident, $dirs:expr, $exts:expr, $scan:ident, $msg:literal, $category:ident, $extract:ident, $path_style:ident, $affected:expr, $exclude:expr)),* $(,)?) => {
                $(
                    if let Some(entity) = self.data.$field.get(key) {
                        results.push(EntityLocation {
                            kind: EntityKind::$kind,
                            range: entity.range.clone(),
                            path: entity.path.clone(),
                        });
                    }
                )*
            };
        }
        standard_scanners!(std_lookup_get);

        // Special scanners (manual)
        try_lookup!(ScriptedTrigger, scripted_triggers);
        try_lookup!(ScriptedEffect, scripted_effects);
        try_lookup!(ScriptedLoc, scripted_locs);
        try_lookup!(Ideology, ideologies);

        {
            let map = &self.data.sub_ideologies;
            if let Some(entry) = map.get(key) {
                results.push(EntityLocation {
                    kind: EntityKind::SubIdeology,
                    range: entry.1.clone(),
                    path: entry.2.clone(),
                });
            }
        }

        try_lookup!(Trait, traits);
        try_lookup!(Event, events);

        {
            let map = &self.data.variables;
            if let Some(vars) = map.get(key) {
                for var in vars.iter() {
                    results.push(EntityLocation {
                        kind: EntityKind::Variable,
                        range: var.range.clone(),
                        path: var.path.clone(),
                    });
                }
            }
        }

        {
            let map = &self.data.arrays;
            if let Some(arrs) = map.get(key) {
                for arr in arrs.iter() {
                    results.push(EntityLocation {
                        kind: EntityKind::Array,
                        range: arr.range.clone(),
                        path: arr.path.clone(),
                    });
                }
            }
        }

        {
            let map = &self.data.event_targets;
            if let Some(targets) = map.get(key) {
                for target in targets.iter() {
                    results.push(EntityLocation {
                        kind: EntityKind::EventTarget,
                        range: target.range.clone(),
                        path: target.path.clone(),
                    });
                }
            }
        }

        try_lookup!(CustomModifier, custom_modifiers);
        try_lookup!(MusicAsset, music_assets);
        try_lookup!(MusicStation, music_stations);
        try_lookup!(Song, songs);
        try_lookup!(Sound, sounds);
        try_lookup!(SoundEffect, sound_effects);
        try_lookup!(Falloff, falloffs);
        try_lookup!(SoundCategory, sound_categories);
        try_lookup!(AdjacencyRule, adjacency_rules);

        if let Ok(id) = key.parse::<u32>() {
            let map = &self.data.strategic_regions;
            if let Some(region) = map.get(&id) {
                results.push(EntityLocation {
                    kind: EntityKind::StrategicRegion,
                    range: region.range.clone(),
                    path: region.path.clone(),
                });
            }
        }

        try_lookup!(CountryTag, country_tags);
        try_lookup!(OobDivisionTemplate, oob_division_templates);
        try_lookup!(OobFleet, oob_fleets);
        try_lookup!(EventNamespace, event_namespaces);
        try_lookup!(TechnologyTag, technology_tags);

        {
            let map = &self.data.modifier_mappings;
            if let Some(loc_key) = map.get(key) {
                let loc = &self.data.localization;
                if let Some(entry) = loc.get(loc_key.as_str()) {
                    results.push(EntityLocation {
                        kind: EntityKind::ModifierMapping,
                        range: entry.range.clone(),
                        path: entry.path.clone(),
                    });
                }
            }
        }

        {
            let loc = &self.data.localization;
            // Exact match only. (A `{key}:`-prefixed scan used to live here;
            // stored loc keys are the text before the first `:` — e.g. `foo`
            // from `foo:0 "..."` — so they can never contain `:` and that scan
            // was O(N) dead work even gated behind the exact-loc hit.)
            if let Some(entry) = loc.get(key) {
                results.push(EntityLocation {
                    kind: EntityKind::Localization,
                    range: entry.range.clone(),
                    path: entry.path.clone(),
                });
            }
        }

        results
    }

    /// Resolve a **numeric** reference to a u32-keyed entity (state, strategic
    /// region, province) to its definition location.
    ///
    /// `find_definition` looks up string-keyed entities and can never resolve
    /// `state = 422` — for a `key = <number>` assignment the identifier
    /// returned by `find_identifier_at` is the *key text* (`"state"`), not the
    /// number, and the maps below are keyed by `u32`. This method takes the
    /// parsed number plus the surrounding identifier/context key and applies
    /// the same guards the hover uses (a bare number in an unrelated key must
    /// not jump to a state of the same id).
    pub fn find_numeric_definition(
        &self,
        id: u32,
        identifier: &str,
        context_key: Option<&str>,
    ) -> Vec<EntityLocation> {
        let mut results = Vec::new();
        let ident_lower = identifier.to_ascii_lowercase();
        let ctx_lower = context_key.map(|s| s.to_ascii_lowercase());
        // Mirrors `hover_handler`'s guards for the state/region sections.
        let is_state_key = ident_lower.contains("state")
            || ident_lower.contains("capital")
            || (ident_lower == "id" && ctx_lower.as_deref() == Some("state"))
            || ident_lower == "add_core_of"
            || ident_lower == "add_claim_by"
            || (identifier.parse::<u32>().is_ok()
                && ctx_lower.as_ref().is_some_and(|ck| ck.contains("state")));
        let is_region_key = ident_lower.contains("strategic_region")
            || (ident_lower == "id" && ctx_lower.as_deref() == Some("strategic_region"))
            || (identifier.parse::<u32>().is_ok()
                && ctx_lower
                    .as_ref()
                    .is_some_and(|ck| ck.contains("strategic_region")));
        let is_province_key = ident_lower.contains("province")
            || ident_lower == "victory_points"
            || (identifier.parse::<u32>().is_ok()
                && ctx_lower
                    .as_ref()
                    .is_some_and(|ck| ck.contains("province") || ck == "victory_points"));

        if is_state_key {
            if let Some(state) = self.data.states.get(&id) {
                results.push(EntityLocation {
                    kind: EntityKind::State,
                    range: state.range.clone(),
                    path: state.path.clone(),
                });
            }
        }
        if is_region_key {
            if let Some(region) = self.data.strategic_regions.get(&id) {
                results.push(EntityLocation {
                    kind: EntityKind::StrategicRegion,
                    range: region.range.clone(),
                    path: region.path.clone(),
                });
            }
        }
        if is_province_key {
            if let Some(province) = self.data.provinces.get(&id) {
                results.push(EntityLocation {
                    kind: EntityKind::Province,
                    range: province.range.clone(),
                    path: province.path.clone(),
                });
            }
        }
        results
    }

    pub fn entity_at(
        &self,
        path: &str,
        content: &str,
        pos: Position,
    ) -> Option<(EntityKind, ast::Range, String)> {
        // The client position is in UTF-16; AST ranges are byte columns. Convert
        // the cursor to byte so `is_pos_in_range` matches multi-byte lines too.
        let pos = to_byte_position(content, pos);
        macro_rules! check_entity {
            ($kind:ident, $name:ident) => {
                // Reverse per-path index (path -> declared names) — O(entities-at-path).
                // The index is keyed by forward-slash-normalized paths, so the
                // lookup normalizes too — on Windows, `path` arrives from
                // `Uri::to_file_path()` (forward slashes) while the index was
                // built from raw PathBuf strings (backslashes).
                paste::paste! {
                    let index = &self.data.[<$name _file_index>];
                    if let Some(names) = index.get(&index_key(path)) {
                        for name in names.value() {
                            if let Some(entity) = self.data.$name.get(&**name) {
                                let e = entity.value();
                                if is_pos_in_range(pos, &e.range) {
                                    return Some((
                                        EntityKind::$kind,
                                        e.range.clone(),
                                        name.to_string(),
                                    ));
                                }
                            }
                        }
                    }
                }
            };
        }

        // Standard scanners (generated from the descriptor table)
        macro_rules! std_check_entity {
            ($(($module:ident, $ty:ident, $kind:ident, $field:ident, $dirs:expr, $exts:expr, $scan:ident, $msg:literal, $category:ident, $extract:ident, $path_style:ident, $affected:expr, $exclude:expr)),* $(,)?) => {
                $(
                    // Reverse per-path index (`<field>_file_index`: path → declared
                    // names) so we only iterate the entities declared in THIS file,
                    // instead of scanning every entity in the map. The index is
                    // keyed by forward-slash-normalized paths; the lookup
                    // normalizes `path` to match (see `index_key`).
                    paste::paste! {
                        let index = &self.data.[<$field _file_index>];
                        if let Some(names) = index.get(&index_key(path)) {
                            for name in names.value() {
                                if let Some(entity) = self.data.$field.get(&**name) {
                                    let e = entity.value();
                                    if is_pos_in_range(pos, &e.range) {
                                        return Some((
                                            EntityKind::$kind,
                                            e.range.clone(),
                                            name.to_string(),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                )*
            };
        }
        standard_scanners!(std_check_entity);

        // Special scanners (manual)
        check_entity!(Event, events);
        check_entity!(TechnologyTag, technology_tags);

        {
            // Reverse per-path index (path → variable names) — the last
            // O(workspace)-per-call entity type; everything else uses an index.
            // The variables map is Vec-valued, so check each declaration's path
            // + range after the index narrows to this file's names.
            let index = &self.data.variables_file_index;
            if let Some(names) = index.get(&index_key(path)) {
                for name in names.value() {
                    if let Some(vars) = self.data.variables.get(&**name) {
                        for var in vars.iter() {
                            // Normalized compare: var.path is a raw stored path
                            // (backslashes on Windows), `path` comes from
                            // to_file_path (forward slashes).
                            if path_matches(var.path.as_ref(), path)
                                && is_pos_in_range(pos, &var.range)
                            {
                                return Some((
                                    EntityKind::Variable,
                                    var.range.clone(),
                                    name.to_string(),
                                ));
                            }
                        }
                    }
                }
            }
        }

        {
            let index = &self.data.arrays_file_index;
            if let Some(names) = index.get(&index_key(path)) {
                for name in names.value() {
                    if let Some(arrs) = self.data.arrays.get(&**name) {
                        for arr in arrs.iter() {
                            if path_matches(arr.path.as_ref(), path)
                                && is_pos_in_range(pos, &arr.range)
                            {
                                return Some((
                                    EntityKind::Array,
                                    arr.range.clone(),
                                    name.to_string(),
                                ));
                            }
                        }
                    }
                }
            }
        }

        None
    }

    pub fn entity_names(&self) -> HashMap<String, EntityKind> {
        let mut names = HashMap::new();

        macro_rules! collect_names {
            ($kind:ident, $name:ident) => {
                for entry in self.data.$name.iter() {
                    names.insert(entry.key().to_string(), EntityKind::$kind);
                }
            };
        }

        // Standard scanners (generated from the descriptor table)
        macro_rules! std_collect_names {
            ($(($module:ident, $ty:ident, $kind:ident, $field:ident, $dirs:expr, $exts:expr, $scan:ident, $msg:literal, $category:ident, $extract:ident, $path_style:ident, $affected:expr, $exclude:expr)),* $(,)?) => {
                $(
                    for entry in self.data.$field.iter() {
                        names.insert(entry.key().to_string(), EntityKind::$kind);
                    }
                )*
            };
        }
        standard_scanners!(std_collect_names);

        // Decision categories — derived from decisions DashMap
        {
            let map = &self.data.decisions;
            for entry in map.iter() {
                let cat = entry.value().resolve().category.clone();
                names.insert(cat, EntityKind::DecisionCategory);
            }
        }

        // Special scanners (manual)

        {
            let map = &self.data.sub_ideologies;
            for entry in map.iter() {
                names.insert(entry.key().to_string(), EntityKind::SubIdeology);
            }
        }

        collect_names!(Event, events);
        collect_names!(ScriptedTrigger, scripted_triggers);
        collect_names!(ScriptedEffect, scripted_effects);
        collect_names!(ScriptedLoc, scripted_locs);
        collect_names!(Ideology, ideologies);
        collect_names!(Trait, traits);
        collect_names!(CustomModifier, custom_modifiers);
        collect_names!(MusicAsset, music_assets);
        collect_names!(MusicStation, music_stations);
        collect_names!(Song, songs);
        collect_names!(Sound, sounds);
        collect_names!(SoundEffect, sound_effects);
        collect_names!(Falloff, falloffs);
        collect_names!(SoundCategory, sound_categories);
        collect_names!(AdjacencyRule, adjacency_rules);
        collect_names!(CountryTag, country_tags);
        // Tag aliases come from common/country_tag_aliases/*.txt and are
        // functionally country tags (they resolve to a country at runtime).
        // Without them, semantic tokens classify ASP/IMR/etc. as plain
        // strings/localization tokens and skip the country-tag token type.
        collect_names!(CountryTag, tag_aliases);
        collect_names!(OobDivisionTemplate, oob_division_templates);
        collect_names!(OobFleet, oob_fleets);
        collect_names!(EventNamespace, event_namespaces);
        collect_names!(TechnologyTag, technology_tags);

        // Variables and arrays — user-defined names from `set_variable` /
        // `add_to_array`. They resolve as `Variable`/`Array` token types so
        // `var = my_var` and `array = my_array` highlight distinct from
        // plain strings. Builtins are added in `Backend::update_entity_token_context`
        // so they also appear here without needing a scan.
        for entry in self.data.variables.iter() {
            names.insert(entry.key().to_string(), EntityKind::Variable);
        }
        for entry in self.data.arrays.iter() {
            names.insert(entry.key().to_string(), EntityKind::Array);
        }

        names
    }
}

// ---------------------------------------------------------------------------
// SECTION - Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::interner::InternedStr;
    use crate::parser::ast;
    use crate::scanner::province_scanner::Province;
    use crate::scanner::state_scanner::State;
    use crate::scanner::strategic_region_scanner::StrategicRegion;

    fn range(line: u32) -> ast::Range {
        ast::Range {
            start_line: line,
            start_col: 0,
            end_line: line,
            end_col: 5,
        }
    }

    fn lookup_with_state() -> (EntityLookup<'static>, InternedStr) {
        let data = Box::leak(Box::new(ScannerData::new()));
        let path: InternedStr = InternedStr::from("history/states/422.txt");
        data.states.insert(
            422,
            State {
                id: 422,
                name: "STATE_422".to_string(),
                provinces: vec![10928, 10435],
                path: path.clone(),
                range: range(0),
            },
        );
        data.strategic_regions.insert(
            12,
            StrategicRegion {
                id: 12,
                name: "STRATEGICREGION_12".to_string(),
                provinces: vec![422],
                weather: None,
                naval_terrain: None,
                path: InternedStr::from("map/strategicregions/12.txt"),
                range: range(0),
            },
        );
        data.provinces.insert(
            422,
            Province {
                id: 422,
                rgb: (255, 0, 0),
                terrain: "plains".to_string(),
                is_coastal: false,
                prov_type: "land".to_string(),
                continent: 1,
                path: InternedStr::from("map/definition.csv"),
                range: ast::Range {
                    start_line: 422,
                    start_col: 0,
                    end_line: 422,
                    end_col: 30,
                },
            },
        );
        (EntityLookup { data }, path)
    }

    /// `state = 422` resolves to the state definition.
    #[test]
    fn test_numeric_state_resolves() {
        let (lookup, state_path) = lookup_with_state();
        let locations = lookup.find_numeric_definition(422, "state", Some("state"));
        assert_eq!(
            locations.len(),
            1,
            "state=422 should resolve to exactly one location"
        );
        assert_eq!(locations[0].kind, EntityKind::State);
        assert_eq!(locations[0].path, state_path);
    }

    /// A bare number inside a state-context block (e.g. `any_state_of = { 422 }`)
    /// resolves via the number-parse guard.
    #[test]
    fn test_bare_number_in_state_context_resolves() {
        let (lookup, _) = lookup_with_state();
        let locations = lookup.find_numeric_definition(422, "422", Some("any_state_of"));
        assert_eq!(
            locations.len(),
            1,
            "bare 422 in state context should resolve"
        );
        assert_eq!(locations[0].kind, EntityKind::State);
    }

    /// `strategic_region = 12` resolves to the region definition.
    #[test]
    fn test_numeric_strategic_region_resolves() {
        let (lookup, _) = lookup_with_state();
        let locations =
            lookup.find_numeric_definition(12, "strategic_region", Some("strategic_region"));
        assert_eq!(locations.len(), 1, "strategic_region=12 should resolve");
        assert_eq!(locations[0].kind, EntityKind::StrategicRegion);
    }

    /// `province = 422` resolves to the province's line in definition.csv.
    #[test]
    fn test_numeric_province_resolves() {
        let (lookup, _) = lookup_with_state();
        let locations = lookup.find_numeric_definition(422, "province", Some("province"));
        assert_eq!(locations.len(), 1, "province=422 should resolve");
        assert_eq!(locations[0].kind, EntityKind::Province);
        assert_eq!(locations[0].path, InternedStr::from("map/definition.csv"));
        assert_eq!(
            locations[0].range.start_line, 422,
            "range must point at the definition.csv line"
        );
    }

    /// `victory_points = { 422 3 }`-style bare number in a province-ish block
    /// also resolves via the number-parse guard.
    #[test]
    fn test_victory_points_province_resolves() {
        let (lookup, _) = lookup_with_state();
        let locations = lookup.find_numeric_definition(422, "422", Some("victory_points"));
        assert_eq!(
            locations.len(),
            1,
            "bare 422 in victory_points context should resolve"
        );
        assert_eq!(locations[0].kind, EntityKind::Province);
    }

    /// A bare number in a *non*-state key must NOT jump to a state with the
    /// same id — guards must keep unrelated numeric keys out.
    #[test]
    fn test_unrelated_numeric_key_does_not_resolve() {
        let (lookup, _) = lookup_with_state();
        // `factor = 422` — the id exists as a state, but the key is unrelated.
        let locations = lookup.find_numeric_definition(422, "factor", Some("factor"));
        assert!(
            locations.is_empty(),
            "a bare number under an unrelated key must not resolve to a state"
        );
    }

    /// `capital = 422` (a state reference) resolves; `add_core_of` too.
    #[test]
    fn test_capital_and_core_keys_resolve() {
        let (lookup, _) = lookup_with_state();
        assert_eq!(
            lookup
                .find_numeric_definition(422, "capital", Some("capital"))
                .len(),
            1,
            "capital=422 should resolve to a state"
        );
        assert_eq!(
            lookup
                .find_numeric_definition(422, "add_core_of", Some("add_core_of"))
                .len(),
            1,
            "add_core_of=422 should resolve to a state"
        );
    }

    /// End-to-end: replicate the goto_definition resolution for the real
    /// snippet shape (`highlight_states_trigger = { state = 422 }` inside a
    /// decision). `find_identifier_at` must report "state" with the number in
    /// `assigned_value`, and the string lookup must stay empty so the numeric
    /// fallback fires.
    #[test]
    fn test_goto_path_state_nested_in_decision() {
        use crate::scope::scope::ScopeStack;
        use crate::utils::symbol_search::find_identifier_at;
        use tower_lsp_server::ls_types::Position;

        let content = "X = {\n\thighlight_states_trigger = { state = 422 }\n}\n";
        let (script, _) = crate::parser::parser::parse_script(content);
        let uri = "/common/decisions/fke_decisions.txt".to_string();

        let (lookup, _) = lookup_with_state();
        let data = lookup.data;

        let mut scope_stack = ScopeStack::new(crate::scope::scope::initial_scope_for_uri(&uri));
        let sctx = crate::scope::scope::ScopeCtx::new(
            &uri,
            Some(&data.event_targets),
            Some(&data.characters),
            Some(&data.achievements),
            Some(&data.variables),
        )
        .with_arrays(Some(&data.arrays));
        let line = 1u32;
        let col = content.lines().nth(1).unwrap().find("422").unwrap() as u32;
        let res = find_identifier_at(
            &script,
            Position {
                line,
                character: col,
            },
            &mut scope_stack,
            &sctx,
        );
        let (identifier, _, assigned_value, context_key) = res.expect("identifier at cursor");
        assert_eq!(identifier, "state", "identifier must be the key text");
        let mut locations = lookup.find_definition(&identifier);
        assert!(
            locations.is_empty(),
            "string lookup must stay empty for 'state' so the numeric fallback fires"
        );
        if let Some(ast::Value::Number(n)) = &assigned_value {
            locations.extend(lookup.find_numeric_definition(
                *n as u32,
                &identifier,
                context_key.as_deref(),
            ));
        }
        assert_eq!(locations.len(), 1, "goto must resolve state 422");
        assert_eq!(locations[0].kind, EntityKind::State);
    }

    #[test]
    fn renameable_entities_are_the_eight_rename_symbols() {
        for kind in [
            EntityKind::Event,
            EntityKind::ScriptedTrigger,
            EntityKind::ScriptedEffect,
            EntityKind::Idea,
            EntityKind::Character,
            EntityKind::Variable,
            EntityKind::Ability,
            EntityKind::ColorCode,
        ] {
            assert!(kind.is_renameable(), "{kind:?} must be renameable");
        }
        for kind in [
            EntityKind::Trait,
            EntityKind::Focus,
            EntityKind::Technology,
            EntityKind::OperationPhase,
        ] {
            assert!(!kind.is_renameable(), "{kind:?} must not be renameable");
        }
    }

    #[test]
    fn workspace_symbol_kinds_cover_enumerated_entities() {
        use tower_lsp_server::ls_types::SymbolKind;
        assert_eq!(
            EntityKind::Achievement.symbol_kind(),
            Some(SymbolKind::EVENT)
        );
        assert_eq!(
            EntityKind::SupplyNode.symbol_kind(),
            Some(SymbolKind::OBJECT)
        );
        assert_eq!(
            EntityKind::TechnologyTag.symbol_kind(),
            Some(SymbolKind::NAMESPACE)
        );
        assert_eq!(
            EntityKind::Localization.symbol_kind(),
            Some(SymbolKind::STRING)
        );
        assert_eq!(EntityKind::UnitType.symbol_kind(), Some(SymbolKind::CLASS));
        assert_eq!(EntityKind::EventNamespace.symbol_kind(), None);
    }

    #[test]
    fn semantic_roles_cover_the_legend() {
        assert_eq!(EntityKind::Ability.semantic_role(), SemanticRole::Function);
        assert_eq!(EntityKind::Ideology.semantic_role(), SemanticRole::Enum);
        assert_eq!(
            EntityKind::OperationToken.semantic_role(),
            SemanticRole::EnumMember
        );
        assert_eq!(EntityKind::Building.semantic_role(), SemanticRole::Struct);
        assert_eq!(EntityKind::Technology.semantic_role(), SemanticRole::Class);
        assert_eq!(EntityKind::Event.semantic_role(), SemanticRole::Event);
        assert_eq!(EntityKind::Sprite.semantic_role(), SemanticRole::Property);
        assert_eq!(EntityKind::UnitType.semantic_role(), SemanticRole::Type);
        assert_eq!(EntityKind::Variable.semantic_role(), SemanticRole::Variable);
        assert_eq!(
            EntityKind::Localization.semantic_role(),
            SemanticRole::String
        );
    }
}

// ---------------------------------------------------------------------------
// !SECTION
// ---------------------------------------------------------------------------

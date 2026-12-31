use crate::data::interner::InternedStr;
use crate::data::layered_value::LayeredValue;
use crate::parser::ast;
use crate::scanner::building_scanner;
use crate::scanner::event_namespace_scanner;
use crate::scope::scope;
use crate::utils::lsp_convert::RangeMapper;
use dashmap::DashMap;
use regex::Regex;
use tower_lsp_server::ls_types::Diagnostic;

pub(crate) mod abilities;
pub(crate) mod aces;
pub(crate) mod achievements;
pub(crate) mod ai_areas;
pub(crate) mod buildings;
pub(crate) mod characters;
pub(crate) mod country_metadata;
pub(crate) mod country_tags;
pub(crate) mod decisions;
pub(crate) mod descriptor;
pub(crate) mod events;
pub(crate) mod focus_cost;
pub(crate) mod focus_search_filters;
pub(crate) mod gfx_textures;
pub(crate) mod ideas;
pub(crate) mod ideologies;
pub(crate) mod leader_role_skills;
pub(crate) mod localization;
pub(crate) mod modifier_usage;
pub(crate) mod on_actions;
pub(crate) mod oob_regiments;
pub(crate) mod operations;
pub(crate) mod portraits;
pub(crate) mod provinces;
pub(crate) mod registry;
pub(crate) mod sounds;
pub(crate) mod sprites;
pub(crate) mod state_definitions;
pub(crate) mod strategic_regions;
pub(crate) mod terrains;
pub(crate) mod traits;
pub(crate) mod v2_scope;
pub(crate) mod variables;
pub(crate) mod visitor;

/// Context passed to validation rules during semantic checking.
///
/// Holds all scanner data and config references that rules may need,
/// eliminating the 17-parameter pass-through that `check_entry_semantic`
/// previously required.
pub(crate) struct ValidationContext<'a> {
    pub(crate) uri: &'a str,
    pub(crate) source: &'a str,
    pub(crate) loc: &'a DashMap<InternedStr, LayeredValue<crate::parser::loc_parser::LocEntry>>,
    /// Scripted triggers - available for rule use (not yet used by any rule)
    #[allow(dead_code)]
    pub(crate) scripted_triggers:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::scripted_scanner::ScriptedEntity>>,
    /// Scripted effects - available for rule use (not yet used by any rule)
    #[allow(dead_code)]
    pub(crate) scripted_effects:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::scripted_scanner::ScriptedEntity>>,
    pub(crate) ideologies:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::ideology_scanner::Ideology>>,
    pub(crate) sub_ideologies:
        &'a DashMap<InternedStr, LayeredValue<(InternedStr, ast::Range, InternedStr)>>,
    pub(crate) traits: &'a DashMap<InternedStr, LayeredValue<crate::scanner::trait_scanner::Trait>>,
    pub(crate) sprites:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::sprite_scanner::Sprite>>,
    pub(crate) ideas: &'a DashMap<InternedStr, LayeredValue<crate::scanner::idea_scanner::Idea>>,
    pub(crate) characters:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::character_scanner::Character>>,
    pub(crate) provinces: &'a DashMap<u32, crate::scanner::province_scanner::Province>,
    pub(crate) modifier_mappings: &'a DashMap<InternedStr, String>,
    pub(crate) ignored_loc_regex: &'a [Regex],
    pub(crate) comments: &'a [(ast::ByteSpan, ast::Range)],
    pub(crate) sound_effects:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::sound_scanner::SoundEffect>>,
    pub(crate) country_tags:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::country_scanner::CountryTag>>,
    pub(crate) tag_aliases:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::tag_alias_scanner::TagAlias>>,
    pub(crate) buildings: &'a DashMap<InternedStr, LayeredValue<building_scanner::Building>>,
    pub(crate) resources:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::resource_scanner::Resource>>,
    pub(crate) state_categories: &'a DashMap<
        InternedStr,
        LayeredValue<crate::scanner::state_category_scanner::StateCategory>,
    >,
    pub(crate) continents:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::continent_scanner::Continent>>,
    pub(crate) strategic_regions:
        &'a DashMap<u32, crate::scanner::strategic_region_scanner::StrategicRegion>,
    pub(crate) states: &'a DashMap<u32, crate::scanner::state_scanner::State>,
    pub(crate) terrain_categories:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::terrain_scanner::TerrainCategory>>,
    pub(crate) abilities:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::ability_scanner::Ability>>,
    pub(crate) ace_modifiers:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::ace_scanner::AceModifier>>,
    pub(crate) game_path: Option<String>,
    pub(crate) styling_enabled: bool,
    pub(crate) scope_validation_enabled: bool,
    pub(crate) workspace_roots: &'a [std::path::PathBuf],
    pub(crate) unit_types:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::unit_scanner::UnitType>>,
    pub(crate) event_targets:
        &'a DashMap<InternedStr, Vec<crate::scanner::variable_scanner::EventTarget>>,
    /// Tracked variables with inferred value scopes (powers `var:` blocks).
    pub(crate) variables: &'a DashMap<InternedStr, Vec<crate::scanner::variable_scanner::Variable>>,
    /// Tracked arrays with inferred element scopes (powers scope-loop bodies).
    pub(crate) arrays: &'a DashMap<InternedStr, Vec<crate::scanner::variable_scanner::Array>>,
    pub(crate) event_namespaces:
        &'a DashMap<InternedStr, LayeredValue<event_namespace_scanner::EventNamespace>>,
    pub(crate) events: &'a DashMap<InternedStr, LayeredValue<crate::scanner::event_scanner::Event>>,

    // Decision validation data
    #[allow(dead_code)]
    pub(crate) decisions:
        &'a DashMap<InternedStr, LayeredValue<crate::scanner::decision_scanner::Decision>>,
    pub(crate) decision_categories: &'a DashMap<InternedStr, LayeredValue<()>>,
    /// Operation phase definitions — cross-reference target for `phases` blocks.
    pub(crate) operation_phases: &'a DashMap<
        InternedStr,
        LayeredValue<crate::scanner::operation_phase_scanner::OperationPhase>,
    >,
    /// Operation token definitions — cross-reference target for token lists.
    pub(crate) operation_tokens: &'a DashMap<
        InternedStr,
        LayeredValue<crate::scanner::operation_token_scanner::OperationToken>,
    >,
    /// Byte→UTF-16 range mapper for this document (built once from `source`).
    /// Rules must emit diagnostics through [`ValidationContext::range`] so the
    /// squiggle columns are correct even on lines with multi-byte characters.
    pub(crate) range_mapper: &'a RangeMapper,
}

impl<'a> ValidationContext<'a> {
    /// Convert an AST byte range to an LSP UTF-16 range for this document.
    pub(crate) fn range(&self, r: &ast::Range) -> tower_lsp_server::ls_types::Range {
        self.range_mapper.range(r)
    }

    /// Assemble a validation context from the shared scanner data plus the
    /// per-document parts.
    ///
    /// The field mapping lives once here instead of in a hand-wired 42-field
    /// literal at every call site (`Backend::check_semantic`, the test
    /// builders): adding a context field is a one-place change.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        scanner_data: &'a crate::data::scanner_data::ScannerData,
        uri: &'a str,
        source: &'a str,
        range_mapper: &'a RangeMapper,
        comments: &'a [(ast::ByteSpan, ast::Range)],
        ignored_loc_regex: &'a [Regex],
        game_path: Option<String>,
        styling_enabled: bool,
        scope_validation_enabled: bool,
        workspace_roots: &'a [std::path::PathBuf],
    ) -> Self {
        let d = scanner_data;
        Self {
            uri,
            source,
            range_mapper,
            loc: &d.localization,
            scripted_triggers: &d.scripted_triggers,
            scripted_effects: &d.scripted_effects,
            ideologies: &d.ideologies,
            sub_ideologies: &d.sub_ideologies,
            traits: &d.traits,
            sprites: &d.sprites,
            ideas: &d.ideas,
            characters: &d.characters,
            provinces: &d.provinces,
            modifier_mappings: &d.modifier_mappings,
            ignored_loc_regex,
            comments,
            sound_effects: &d.sound_effects,
            country_tags: &d.country_tags,
            tag_aliases: &d.tag_aliases,
            buildings: &d.buildings,
            resources: &d.resources,
            state_categories: &d.state_categories,
            continents: &d.continents,
            strategic_regions: &d.strategic_regions,
            states: &d.states,
            terrain_categories: &d.terrain_categories,
            abilities: &d.abilities,
            ace_modifiers: &d.ace_modifiers,
            game_path,
            styling_enabled,
            scope_validation_enabled,
            workspace_roots,
            unit_types: &d.unit_types,
            event_targets: &d.event_targets,
            variables: &d.variables,
            arrays: &d.arrays,
            event_namespaces: &d.event_namespaces,
            events: &d.events,
            decisions: &d.decisions,
            decision_categories: &d.decision_categories,
            operation_phases: &d.operation_phases,
            operation_tokens: &d.operation_tokens,
        }
    }
}

/// The block that encloses the assignment currently being checked.
///
/// Recursion context threaded down the single AST walk so a rule can tell a
/// nested *invocation* from a *parameter* of the block it sits in — the two
/// are indistinguishable from the key alone. `promote_leader = yes` inside
/// `add_country_leader_role = { ... }` is the canonical case: the same key
/// also names a Character-scope effect, so a key-only scope check reports a
/// false mismatch for a line the engine parses as a boolean parameter.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ParentContext<'a> {
    /// Key of the immediately enclosing assignment (`None` at file top level).
    pub key: Option<&'a str>,
    /// Threaded param-container anchor — see
    /// [`crate::data::hoi4_data::is_param_container`]. Matches the context
    /// semantic tokens, hover, and completion resolve against, so HOM004
    /// cannot drift from what the editor shows.
    pub param_anchor: Option<&'a str>,
}

/// A validation rule for HOI4 script semantics.
///
/// Rules are registered in [`Backend::check_semantic`] and invoked during
/// AST traversal. Two lifecycle hooks:
///
/// * `check_assignment` — called for every `Assignment` entry during the
///   tree walk. Receives the current scope so rules can be scope-aware.
/// * `check_block` — called once at the start with all file-level entries.
///   Use for cross-entry analysis (e.g. country tag ratios, AI area refs).
///
/// Both methods have default empty implementations so rules only override
/// what they need.
pub(crate) trait ValidationRule {
    /// Called for every `Assignment` during AST traversal.
    ///
    /// `pushed_scope` is true when this assignment's value is a block AND the
    /// scope stack was pushed for it (i.e. it's a structural node, not a
    /// simple value assignment). Rules can use this to distinguish definition
    /// entries from their children.
    ///
    /// `parent` is the enclosing block of this assignment (see
    /// [`ParentContext`]). Rules that treat a key as an invocation must check
    /// it before reporting: a documented parameter of the enclosing block is
    /// parsed positionally by the engine, not invoked.
    fn check_assignment(
        &self,
        _ass: &ast::Assignment,
        _ctx: &ValidationContext,
        _scope: &scope::ScopeStack,
        _pushed_scope: bool,
        _parent: ParentContext<'_>,
        _diags: &mut Vec<Diagnostic>,
    ) {
    }

    /// Called once at the start with all file-level entries.
    fn check_block(
        &self,
        _entries: &[ast::Entry],
        _ctx: &ValidationContext,
        _diags: &mut Vec<Diagnostic>,
    ) {
    }
}

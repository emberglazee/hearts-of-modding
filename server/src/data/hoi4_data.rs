use crate::scope::scope::Scope;
use serde::Deserialize;
use std::collections::HashMap;

use once_cell::sync::Lazy;

/// The usage restriction context for scopes
#[derive(Debug, Clone, Deserialize)]
pub struct ScopeUsage {
    pub usage: Vec<Scope>,
    #[allow(dead_code)]
    #[serde(default)]
    pub usage_restriction: String,
}

impl ScopeUsage {
    /// Check if this entity can be used in the given scope
    pub fn allows(&self, scope: &Scope) -> bool {
        self.usage.contains(scope) || self.usage.contains(&Scope::Global)
    }

    /// Check if the usage list contains a specific scope
    pub fn contains(&self, scope: &Scope) -> bool {
        self.usage.contains(scope)
    }
}

/// A parameter definition for a structured block (e.g. the `idea = X`,
/// `days = 180` sub-keys of `add_timed_idea`). Documented per-entity in the
/// JSON so sub-keys are not global keywords: a `days` key inside
/// `add_timed_idea` is this block's parameter, not a generic modifier.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct ParameterDef {
    /// Base value kind: `string`, `int`, `float`, `bool`, ... (from `<type>`
    /// placeholders in the wiki docs). Loose, not an enum — docs vary.
    #[serde(rename = "type")]
    pub param_type: String,
    /// Cross-reference kind when the value points at a scanner entity
    /// (`idea`, `country`, `equipment`, `character`, `trait`, `state`, ...).
    /// Empty string for plain values. Powers goto-definition / value
    /// completion / hover cross-links for reference-typed parameters.
    #[serde(default)]
    pub value_type: String,
    #[serde(default)]
    pub description: String,
    /// Best-effort from docs ("optional" / "mandatory" wording); default
    /// false = not known to be optional. Display hint only.
    #[serde(default)]
    pub optional: bool,
    /// Key may legitimately appear multiple times in the block (e.g.
    /// `tooltip`, `custom_effect_tooltip`, `add_idea`).
    #[serde(default)]
    pub repeated: bool,
}

/// How a block behaves on the scope stack
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
pub enum StackBehaviour {
    /// Pushes a new scope onto the stack (e.g., every_state, any_country)
    #[serde(rename = "push")]
    Push,
    /// Keeps the current scope (e.g., has_stability, add_manpower)
    #[serde(rename = "passthrough")]
    #[default]
    Passthrough,
    /// Transparent block that passes parent scope through (e.g., AND, OR, limit, if)
    #[serde(rename = "transparent")]
    Transparent,
}

/// The type of a trigger/effect/modifier block
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum BlockType {
    #[serde(rename = "trigger_scope")]
    TriggerScope,
    #[serde(rename = "value_trigger")]
    ValueTrigger,
    #[serde(rename = "effect_scope")]
    EffectScope,
    #[serde(rename = "value_effect")]
    ValueEffect,
    #[serde(rename = "modifier")]
    Modifier,
    #[serde(rename = "flow_control")]
    FlowControl,
    #[serde(rename = "dual_scope")]
    DualScope,
    #[serde(rename = "idea_property")]
    IdeaProperty,
    #[serde(rename = "array_scope")]
    ArrayScope,
    #[serde(rename = "scripted_trigger")]
    ScriptedTrigger,
    #[serde(rename = "scripted_effect")]
    ScriptedEffect,
}

fn default_block_type() -> BlockType {
    BlockType::ValueEffect
}

/// Custom deserializer for `scopes` that handles both V1 (list of Scope) and V2 (ScopeUsage) formats.
fn deserialize_scopes_v1_v2<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ScopeUsage, D::Error> {
    #[derive(Deserialize)]
    struct ScopeUsageHelper {
        usage: Vec<Scope>,
        #[serde(default)]
        usage_restriction: String,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ScopesFormat {
        V1(Vec<Scope>),
        V2(ScopeUsageHelper),
    }

    match ScopesFormat::deserialize(d)? {
        ScopesFormat::V1(scopes) => Ok(ScopeUsage {
            usage: scopes,
            usage_restriction: String::new(),
        }),
        ScopesFormat::V2(helper) => Ok(ScopeUsage {
            usage: helper.usage,
            usage_restriction: helper.usage_restriction,
        }),
    }
}

/// A game-defined trigger, effect, or modifier with its metadata.
#[derive(Debug, Clone, Deserialize)]
pub struct HOI4Entity {
    pub name: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub description: String,
    /// Backward-compat: deserializes from either Vec<Scope> (V1) or ScopeUsage (V2)
    #[serde(deserialize_with = "deserialize_scopes_v1_v2")]
    pub scopes: ScopeUsage,
    #[serde(default)]
    pub pushes_scope: Option<Scope>,
    #[allow(dead_code)]
    #[serde(default)]
    pub parameters: HashMap<String, ParameterDef>,
    #[allow(dead_code)]
    #[serde(default)]
    pub examples: Vec<String>,
    #[allow(dead_code)]
    #[serde(default)]
    pub stack_behaviour: StackBehaviour,
    #[allow(dead_code)]
    #[serde(default = "default_block_type")]
    pub block_type: BlockType,
    #[allow(dead_code)]
    #[serde(default)]
    pub version_added: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub notes: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub vanilla_usage_count: u32,
    #[allow(dead_code)]
    #[serde(default)]
    pub deprecated: bool,
    /// True when this block's documented `parameters` describe the DIRECT
    /// sub-blocks nested inside it rather than scalar sub-keys of itself
    /// (e.g. `technology_folders` documents `ledger`/`doctrine` for the
    /// per-folder blocks it contains). Walkers thread this block key down as
    /// a parameter anchor so `ledger` inside `industry_folder = { ... }`
    /// resolves against `technology_folders`' parameter table; any deeper
    /// block (e.g. a folder's `available`) consumes the anchor.
    #[serde(default)]
    pub param_container: bool,
}

/// A declarative definition-block schema (national focuses, technology
/// folders, ...): a top-level block with a FIXED set of documented sub-keys,
/// but NOT an invocable trigger/effect/modifier.
///
/// Definitions live in their own `definitions` table rather than inside
/// `effects` for one reason: triggers/effects/modifiers carry SCOPE contracts
/// (`usage`, `pushes_scope`, `stack_behaviour`) that say where a key may be
/// INVOKED, while a definition carries POSITIONAL contracts (file type, depth,
/// parent) that say where a block may be DECLARED. Storing a definition as an
/// effect asserts it is invocable wherever its scope allows — e.g. `focus`
/// with Country usage would complete inside event options — and forces every
/// consumer to remember an unwritten exclusion. The split makes the leak
/// impossible: [`lookup_entity`] can never return a definition.
///
/// Parameter resolution ([`lookup_parameter`], [`block_parameters`],
/// [`lookup_parameter_with_anchor`]) spans BOTH tables — params are params
/// regardless of owner kind — but scope-filtered completion, HOM004, and the
/// semantic keyword set only ever read the trigger/effect/modifier tables
/// (plus definition NAMES where explicitly opted in).
#[derive(Debug, Clone, Deserialize)]
pub struct BlockSchema {
    pub name: String,
    pub description: String,
    /// FileCategory variant names where this block may be declared
    /// (e.g. `["Focuses"]`, `["TechnologyTags"]`). Completion offers
    /// definition names only in files of these categories.
    #[serde(default)]
    pub file_types: Vec<String>,
    #[serde(default)]
    pub parameters: HashMap<String, ParameterDef>,
    /// Same anchor semantics as [`HOI4Entity::param_container`]: when true,
    /// this block's `parameters` describe its DIRECT SUB-BLOCKS rather than
    /// scalar sub-keys of itself.
    #[serde(default)]
    pub param_container: bool,
    /// Scope this block's body runs in, when the block changes scope without
    /// being an invocable trigger/effect. `highlight_states_trigger` is the
    /// motivating case: a decision's per-state filter, evaluated once for every
    /// state on the map, so its body holds State triggers even though no state
    /// scope was entered by an iterator.
    #[serde(default)]
    pub pushes_scope: Option<Scope>,
    /// True when instances of this schema are ARBITRARILY NAMED blocks reached
    /// by file type plus an enclosing container, not by their own key:
    /// decision/mission instances, idea entries, character entries. The token,
    /// hover and completion walkers anchor the instance body to this schema.
    #[serde(default)]
    pub instance_scoped: bool,
    /// For `instance_scoped` schemas whose instances sit inside a named
    /// container (`ideas`, `characters`), that container key. `None` keeps the
    /// original decision shape: an instance directly below an arbitrary
    /// category, identified by file type alone.
    #[serde(default)]
    pub instance_container: Option<String>,
}

/// Scope chain target (for dot-notation resolution like ROOT.owner.capital)
#[derive(Debug, Clone, Deserialize)]
pub struct ChainTarget {
    pub scope: Scope,
    #[allow(dead_code)]
    #[serde(default)]
    pub restriction: String,
}

/// Information about a scope type and its chain targets
#[derive(Debug, Clone, Deserialize)]
pub struct ScopeInfo {
    #[allow(dead_code)]
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub chain_targets: HashMap<String, ChainTarget>,
}

/// A built-in dynamic variable (engine-provided, never needs `set_variable`).
///
/// Sourced from `documentation/dynamic_variables_documentation.md` via
/// `server/scripts/parse_dynamic_variables.py` → `dynamic_variables` in
/// `hoi4_data.json`. `is_array` is true when the doc description
/// contains "array" (e.g. `faction_members`, `allies`, `owned_states`);
/// scalars like `stability` are `is_array: false`.
#[derive(Debug, Clone, Deserialize)]
pub struct DynamicVariable {
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub description: String,
    #[allow(dead_code)]
    #[serde(deserialize_with = "deserialize_scopes_v1_v2")]
    pub scopes: ScopeUsage,
    #[allow(dead_code)]
    #[serde(default)]
    pub is_array: bool,
}

/// All data loaded from the V2 JSON file
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct AllDataV2 {
    pub version: u32,
    pub triggers: HashMap<String, HOI4Entity>,
    pub effects: HashMap<String, HOI4Entity>,
    pub modifiers: HashMap<String, HOI4Entity>,
    /// Declarative definition-block schemas (focuses, technology folders,
    /// ...). Separate table from triggers/effects/modifiers on purpose — see
    /// [`BlockSchema`]. Absent (pre-v5 JSON) defaults to empty.
    #[serde(default)]
    pub definitions: HashMap<String, BlockSchema>,
    #[serde(default)]
    pub scopes: HashMap<String, ScopeInfo>,
    /// Blocks rendered as structural keywords. A **superset** of
    /// [`Self::transparent_block_types`]: every scope-neutral block is also a
    /// keyword, but not every keyword is scope-neutral — `allowed` is the
    /// canonical case (a structural keyword whose body the engine evaluates on
    /// the owning country, so it must push `Country`, not inherit).
    #[serde(default)]
    pub keyword_block_types: Vec<String>,
    /// Blocks that inherit the enclosing scope unchanged (AND/OR/NOT, `limit`,
    /// `if`, `random_list`, tooltip wrappers, ...). Scope-pushing keywords such
    /// as `allowed` deliberately do NOT belong here — listing one here bypasses
    /// `Scope::from_str`'s mapping and makes its body validate in the
    /// enclosing scope instead of its own.
    #[serde(default)]
    pub transparent_block_types: Vec<String>,
    #[serde(default)]
    pub dynamic_variables: HashMap<String, DynamicVariable>,
}

static DATA: Lazy<AllDataV2> = Lazy::new(|| {
    // build.rs minifies assets/hoi4_data.json into OUT_DIR at compile
    // time; embed the minified copy so shipped binaries don't carry the
    // pretty-print whitespace (~144KB). Content is identical after the
    // serde_json round-trip.
    let bytes = include_str!(concat!(env!("OUT_DIR"), "/hoi4_data.min.json"));
    serde_json::from_str(bytes)
        .expect("Failed to parse hoi4_data.json — file is malformed or missing")
});

/// Get a reference to the static triggers map
pub fn get_triggers() -> &'static HashMap<String, HOI4Entity> {
    &DATA.triggers
}

/// Get a reference to the static effects map
pub fn get_effects() -> &'static HashMap<String, HOI4Entity> {
    &DATA.effects
}

/// Get a reference to the static modifiers map
pub fn get_modifiers() -> &'static HashMap<String, HOI4Entity> {
    &DATA.modifiers
}

/// Get a reference to the static definition-block schemas map
pub fn get_definitions() -> &'static HashMap<String, BlockSchema> {
    &DATA.definitions
}

/// Get scope info (chain targets, descriptions)
#[allow(dead_code)]
pub fn get_scope_info() -> &'static HashMap<String, ScopeInfo> {
    &DATA.scopes
}

/// Get keyword block type names — every block the editor renders as a
/// structural keyword. Superset of the scope-transparent set (see
/// [`is_transparent_block`]): includes scope-pushing keywords such as `allowed`
/// that must not be treated as scope-neutral.
pub fn get_keyword_block_types() -> &'static [String] {
    &DATA.keyword_block_types
}

/// Look up what scope a keyword pushes (if it has a pushes_scope)
pub fn lookup_pushes_scope(key: &str) -> Option<Scope> {
    // DB keys are lowercase in JSON; HOI4 files can write them in any case, so
    // fall back to a case-insensitive lookup (mirrors lookup_chain_target). The
    // exact hit short-circuits, so the lowercase fallback only allocates when
    // the raw key isn't found.
    // Check triggers first
    if let Some(entity) = DATA
        .triggers
        .get(key)
        .or_else(|| DATA.triggers.get(&key.to_ascii_lowercase()))
    {
        return entity.pushes_scope;
    }
    // Then effects
    if let Some(entity) = DATA
        .effects
        .get(key)
        .or_else(|| DATA.effects.get(&key.to_ascii_lowercase()))
    {
        return entity.pushes_scope;
    }
    // Then definition blocks — structural containers that are not invocable
    // but whose body still runs in a different scope
    // (`highlight_states_trigger` is evaluated per state).
    if let Some(def) = DATA
        .definitions
        .get(key)
        .or_else(|| DATA.definitions.get(&key.to_ascii_lowercase()))
    {
        return def.pushes_scope;
    }
    None
}

/// Check if a keyword is a known trigger, effect, or modifier
#[allow(dead_code)]
pub fn is_known_entity(key: &str) -> bool {
    DATA.triggers.contains_key(key)
        || DATA.effects.contains_key(key)
        || DATA.modifiers.contains_key(key)
}

/// Look up a scope chain target — returns ChainTarget scoped to the static DATA
pub fn lookup_chain_target(from_scope: &Scope, target_name: &str) -> Option<&'static ChainTarget> {
    let scope_str = from_scope.as_str();
    let info = DATA.scopes.get(scope_str)?;
    // Chain target keys are lowercase in JSON; HOI4 files can use uppercase (e.g. OWNER)
    let lower = target_name.to_ascii_lowercase();
    info.chain_targets.get(&lower)
}

/// Look up a trigger, effect, or modifier by key, case-insensitively.
///
/// DB keys are lowercase in the JSON; HOI4 files can write them in any case.
/// The exact hit short-circuits so the lowercase fallback only allocates when
/// the raw key isn't found. Checks triggers first, then effects, then
/// modifiers (mirrors [`lookup_pushes_scope`]).
///
/// NEVER returns a definition-block schema — `focus`, `technology_folders`
/// and friends live in the `definitions` table ([`lookup_definition`]).
/// Scope-filtered completion and HOM004 go through here, so definitions can
/// never leak into effect/trigger suggestions or validation.
pub fn lookup_entity(key: &str) -> Option<&'static HOI4Entity> {
    if let Some(entity) = DATA
        .triggers
        .get(key)
        .or_else(|| DATA.triggers.get(&key.to_ascii_lowercase()))
    {
        return Some(entity);
    }
    if let Some(entity) = DATA
        .effects
        .get(key)
        .or_else(|| DATA.effects.get(&key.to_ascii_lowercase()))
    {
        return Some(entity);
    }
    if let Some(entity) = DATA
        .modifiers
        .get(key)
        .or_else(|| DATA.modifiers.get(&key.to_ascii_lowercase()))
    {
        return Some(entity);
    }
    None
}

/// Look up a modifier by key, case-insensitively. Unlike [`lookup_entity`],
/// this consults only the `modifiers` table — a trigger or effect sharing the
/// name is not a modifier. Used by ideology modifier validation.
pub fn lookup_modifier(key: &str) -> Option<&'static HOI4Entity> {
    DATA.modifiers
        .get(key)
        .or_else(|| DATA.modifiers.get(&key.to_ascii_lowercase()))
}

/// Look up a declarative definition-block schema by key, case-insensitively.
///
/// DB keys are lowercase in the JSON; HOI4 files can write them in any case.
/// The exact hit short-circuits so the lowercase fallback only allocates when
/// the raw key isn't found. This is the ONLY path to the `definitions` table —
/// [`lookup_entity`] (triggers/effects/modifiers) never returns these.
pub fn lookup_definition(key: &str) -> Option<&'static BlockSchema> {
    if let Some(def) = DATA.definitions.get(key) {
        return Some(def);
    }
    DATA.definitions.get(&key.to_ascii_lowercase())
}

/// Look up a documented parameter (sub-key) of a structured block.
///
/// `block_key` is the block's key (e.g. `add_timed_idea`, or a definition
/// like `focus`), `param` the sub-key inside it (e.g. `days`). Returns the
/// parameter's definition when the block documents it, `None` otherwise.
/// Both lookups are case-insensitive.
///
/// Spans BOTH the trigger/effect/modifier tables and the `definitions` table
/// (entities first): params are params regardless of owner kind, so hover,
/// semantic tokens, and completion resolve `ledger` inside a folder block
/// exactly like `days` inside `add_timed_idea`.
pub fn lookup_parameter(block_key: &str, param: &str) -> Option<&'static ParameterDef> {
    if let Some(p) = lookup_entity(block_key).and_then(|entity| {
        entity
            .parameters
            .get(param)
            .or_else(|| entity.parameters.get(&param.to_ascii_lowercase()))
    }) {
        return Some(p);
    }
    lookup_definition(block_key).and_then(|def| {
        def.parameters
            .get(param)
            .or_else(|| def.parameters.get(&param.to_ascii_lowercase()))
    })
}

/// Iterate the documented parameters of a block, if any.
///
/// Spans entities and definitions like [`lookup_parameter`]: returns the map
/// for documented blocks, an (empty) map for undocumented entities —
/// consumers check `is_empty()`. Returns `None` only when the key names
/// neither an entity nor a definition.
pub fn block_parameters(block_key: &str) -> Option<&'static HashMap<String, ParameterDef>> {
    if let Some(entity) = lookup_entity(block_key) {
        return Some(&entity.parameters);
    }
    lookup_definition(block_key).map(|d| &d.parameters)
}

/// One leader-role effect and the skill stats it documents.
pub struct LeaderRoleSchema {
    /// Effect key as spelled in the data table (e.g. `add_naval_commander_role`).
    pub block: &'static str,
    /// Sorted skill parameters: always `skill` plus the role's own stats.
    pub skills: Vec<&'static str>,
}

/// Every effect whose parameter table documents a full leader stat block —
/// `skill` plus at least three `<stat>_skill` stats.
///
/// Derived, not named: the six leader-role effects (`add_corps_commander_role`,
/// `add_field_marshal_role`, `add_naval_commander_role` and their `create_*`
/// forms) are the only entries in the table with this shape. A stat added
/// upstream flows into the rule without a code change, and a block that is not
/// a leader role can never be mistaken for one.
static LEADER_ROLES: Lazy<Vec<LeaderRoleSchema>> = Lazy::new(|| {
    fn push(
        out: &mut Vec<LeaderRoleSchema>,
        name: &'static str,
        params: &'static HashMap<String, ParameterDef>,
    ) {
        if !params.contains_key("skill") {
            return;
        }
        let mut skills: Vec<&'static str> = params
            .keys()
            .map(|k| k.as_str())
            .filter(|k| k.ends_with("_skill"))
            .collect();
        if skills.len() < 3 {
            return;
        }
        skills.push("skill");
        skills.sort_unstable();
        out.push(LeaderRoleSchema {
            block: name,
            skills,
        });
    }

    let mut out = Vec::new();
    for (name, entity) in &DATA.effects {
        push(&mut out, name.as_str(), &entity.parameters);
    }
    // Character definitions declare the same stat block in `common/characters`
    // (`corps_commander`, `field_marshal`, `navy_leader`), so the rule covers
    // both ways a leader role is written.
    for (name, def) in &DATA.definitions {
        push(&mut out, name.as_str(), &def.parameters);
    }
    out.sort_by_key(|s| s.block);
    out
});

/// Every skill stat any leader role documents — the vocabulary a misplaced
/// stat has to come from. `skill`, `attack_skill`, `defense_skill`,
/// `planning_skill`, `logistics_skill`, `maneuvering_skill`,
/// `coordination_skill`.
static LEADER_SKILLS: Lazy<Vec<&'static str>> = Lazy::new(|| {
    let mut v: Vec<&'static str> = LEADER_ROLES
        .iter()
        .flat_map(|s| s.skills.iter().copied())
        .collect();
    v.sort_unstable();
    v.dedup();
    v
});

/// The leader-role schema for `block_key`, case-insensitively, or `None` when
/// the block is not a leader role. Six candidates, so a scan beats a map.
pub fn leader_role(block_key: &str) -> Option<&'static LeaderRoleSchema> {
    LEADER_ROLES
        .iter()
        .find(|s| s.block.eq_ignore_ascii_case(block_key))
}

/// True when `key` names a leader skill stat at all (any role's).
pub fn is_leader_skill(key: &str) -> bool {
    LEADER_SKILLS.iter().any(|s| s.eq_ignore_ascii_case(key))
}

/// Leader-role blocks whose schema documents `skill`, sorted.
pub fn leader_roles_accepting(skill: &str) -> Vec<&'static str> {
    LEADER_ROLES
        .iter()
        .filter(|s| s.skills.iter().any(|x| x.eq_ignore_ascii_case(skill)))
        .map(|s| s.block)
        .collect()
}

/// Iterate the documented parameters of a definition block, if any.
#[allow(dead_code)]
pub fn definition_parameters(def_key: &str) -> Option<&'static HashMap<String, ParameterDef>> {
    lookup_definition(def_key).map(|d| &d.parameters)
}

/// True when `block_key` documents its DIRECT sub-blocks in `parameters`
/// (see [`HOI4Entity::param_container`] and [`BlockSchema::param_container`]).
/// Only such blocks anchor parameter resolution for the blocks nested inside
/// them. Spans entities and definitions.
pub fn is_param_container(block_key: &str) -> bool {
    lookup_entity(block_key).is_some_and(|e| e.param_container)
        || lookup_definition(block_key).is_some_and(|d| d.param_container)
}

/// File-category-aware parameter lookup for dual-shape keys.
///
/// Some keys live in BOTH tables with disjoint param sets: the invocation
/// effect (`country_event = { id days }` in an option body) and the
/// definition schema (`country_event = { title desc option }` at the top of
/// an event file). When `file_cats` (FileCategory variant names for the
/// current file) contains one of the definition's `file_types` AND this
/// occurrence declares the block (`top_level`: the top-level block of the
/// file), the DEFINITION table wins; a param it does not document falls
/// through to the entity tables (a definition file can still nest an
/// invocation, e.g. an option body firing `country_event = { id days }`).
/// Nested occurrences of a dual-shape key are invocations and resolve
/// entity-first. Otherwise identical to [`lookup_parameter`]. Single-shape
/// keys resolve the same either way, so callers that already know the file's
/// categories should always prefer this.
///
/// Semantic tokens and symbol_search deliberately stay on the
/// order-insensitive [`lookup_parameter`]: highlighting and anchor rewrites
/// only ask "does either table claim this key", which has no ordering.
pub fn lookup_parameter_in_file(
    block_key: &str,
    param: &str,
    file_cats: &[&str],
    top_level: bool,
) -> Option<&'static ParameterDef> {
    if top_level {
        if let Some(def) = lookup_definition(block_key) {
            if def
                .file_types
                .iter()
                .any(|ft| file_cats.iter().any(|c| c.eq_ignore_ascii_case(ft)))
                && let Some(p) = def
                    .parameters
                    .get(param)
                    .or_else(|| def.parameters.get(&param.to_ascii_lowercase()))
            {
                return Some(p);
            }
        }
    }
    lookup_parameter(block_key, param)
}

/// File-category-aware version of [`block_parameters`]: the definition map
/// wins for a top-level occurrence in a matching file (see
/// [`lookup_parameter_in_file`]), otherwise the entity-first unified map.
pub fn block_parameters_in_file(
    block_key: &str,
    file_cats: &[&str],
    top_level: bool,
) -> Option<&'static HashMap<String, ParameterDef>> {
    if top_level {
        if let Some(def) = lookup_definition(block_key) {
            if def
                .file_types
                .iter()
                .any(|ft| file_cats.iter().any(|c| c.eq_ignore_ascii_case(ft)))
            {
                return Some(&def.parameters);
            }
        }
    }
    block_parameters(block_key)
}

/// Documented parameter table resolved for the block enclosing a cursor,
/// together with the key/description that produced it.
///
/// Shared by completion and signature help so the chain walk (innermost first,
/// a transparent block without params stops the walk, a dual-shape key
/// resolves definition-first only at the top level) and the
/// instance/trait/equipment special cases cannot drift.
pub struct BlockParameterResolution<'a> {
    /// Key used in a signature label (`add_to_variable`), or the schema name
    /// for instance-scoped/trait/equipment bodies whose instance key is
    /// arbitrary.
    pub anchor: &'a str,
    pub parameters: &'static HashMap<String, ParameterDef>,
    pub description: &'static str,
    /// Equipment bodies are closed namespaces to completion.
    pub closed_namespace: bool,
}

fn parameter_owner_description(
    anchor: &str,
    parameters: &'static HashMap<String, ParameterDef>,
) -> &'static str {
    if let Some(definition) = lookup_definition(anchor) {
        if std::ptr::eq(&definition.parameters, parameters) {
            return &definition.description;
        }
    }
    if let Some(entity) = lookup_entity(anchor) {
        if std::ptr::eq(&entity.parameters, parameters) {
            return &entity.description;
        }
    }
    ""
}

/// Walk the enclosing block chain (innermost first) and return the documented
/// parameter table that applies, with the anchor key/description for display.
///
/// The chain stops at a transparent block without parameters so an outer
/// entity's table cannot leak into e.g. an `option` or `limit` body. When no
/// chain key resolves, the same special cases completion offers apply:
/// instance-scoped bodies, trait definitions, equipment definitions and
/// equipment-bonus groups.
/// Definition-schema owner for an instance-scoped / typed body, selected from
/// the enclosing block key chain + document file categories: instance-scoped
/// schemas → `instance_scoped_schema_name`, trait definition bodies →
/// `leader_trait`, equipment bodies → `equipment`, equipment bonus groups →
/// `equipment_bonus_group`.
///
/// Shared single source for hover's parameter owner lookup (the four-branch
/// cascade it used to re-derive) and any other consumer needing the body's
/// schema name without resolving parameters.
pub fn definition_owner_for_body(chain: &[String], file_cats: &[&str]) -> Option<&'static str> {
    if is_instance_scoped_body(chain, file_cats) {
        if let Some(name) = instance_scoped_schema_name(file_cats) {
            return Some(name);
        }
    }
    if is_trait_definition_body(chain, file_cats) {
        return Some("leader_trait");
    }
    if is_equipment_body(chain, file_cats) {
        return Some("equipment");
    }
    if is_equipment_bonus_group(chain, file_cats) {
        return Some("equipment_bonus_group");
    }
    None
}

/// ARCH-7 schema query for one enclosing block chain + document file
/// categories: the single API for "which parameter table applies here and what
/// does `identifier` mean in it".
///
/// Wraps [`resolve_block_parameters`] (chain walk, transparent stop, dual-shape
/// definitions, instance/trait/equipment special cases) plus the engine's
/// parameter lookup rules (exact identifier first, ASCII-lowercase fallback)
/// and schema-owner selection through [`definition_owner_for_body`].
/// Signature help, completion and hover parameter lookups consume this query
/// so the surfaces cannot disagree about parameter tables.
pub(crate) struct BlockSchemaQuery<'a> {
    chain: &'a [String],
    file_cats: &'a [&'a str],
}

impl<'a> BlockSchemaQuery<'a> {
    pub(crate) fn new(chain: &'a [String], file_cats: &'a [&'a str]) -> Self {
        Self { chain, file_cats }
    }

    /// Resolve the parameter table for the enclosing chain.
    pub(crate) fn resolve(&self) -> Option<BlockParameterResolution<'a>> {
        resolve_block_parameters(self.chain, self.file_cats)
    }

    /// Look up `identifier` in the resolved table: exact key first, then its
    /// ASCII-lowercase form. Returns `(anchor, parameter)`.
    ///
    /// Exercised by the unit test today; the surface consumers that want
    /// chain-resolved single-parameter lookup (vs owner-schema lookup) adopt
    /// it next.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn resolve_parameter(
        &self,
        identifier: &str,
    ) -> Option<(String, &'static ParameterDef)> {
        let resolved = self.resolve()?;
        parameter_in(resolved.parameters, identifier)
            .map(|parameter| (resolved.anchor.to_string(), parameter))
    }

    /// Schema owner for the current body (`definition_owner_for_body`).
    pub(crate) fn body_owner(&self) -> Option<&'static str> {
        definition_owner_for_body(self.chain, self.file_cats)
    }

    /// Look up `identifier` in a named definition schema: exact key first,
    /// then ASCII-lowercase fallback. For definition bodies whose owner comes
    /// from [`Self::body_owner`].
    pub(crate) fn schema_parameter(
        &self,
        schema: &'static str,
        identifier: &str,
    ) -> Option<&'static ParameterDef> {
        let definition = lookup_definition(schema)?;
        parameter_in(&definition.parameters, identifier)
    }
}

/// Exact-key-then-ASCII-lowercase parameter lookup shared by the query API.
pub(crate) fn parameter_in(
    parameters: &'static HashMap<String, ParameterDef>,
    identifier: &str,
) -> Option<&'static ParameterDef> {
    parameters
        .get(identifier)
        .or_else(|| parameters.get(&identifier.to_ascii_lowercase()))
}

pub fn resolve_block_parameters<'a>(
    chain: &'a [String],
    file_cats: &[&str],
) -> Option<BlockParameterResolution<'a>> {
    let mut resolved: Option<BlockParameterResolution<'a>> = None;
    for (i, key) in chain.iter().enumerate() {
        if let Some(parameters) = block_parameters_in_file(key, file_cats, i + 1 == chain.len()) {
            if !parameters.is_empty() {
                resolved = Some(BlockParameterResolution {
                    anchor: key.as_str(),
                    parameters,
                    description: parameter_owner_description(key, parameters),
                    closed_namespace: false,
                });
                break;
            }
        }
        if is_transparent_block(key) {
            break;
        }
    }

    if resolved.is_none() && is_instance_scoped_body(chain, file_cats) {
        if let Some(name) = instance_scoped_schema_name(file_cats) {
            resolved = definition_parameters(name).map(|parameters| BlockParameterResolution {
                anchor: name,
                parameters,
                description: parameter_owner_description(name, parameters),
                closed_namespace: false,
            });
        }
    }
    if resolved.is_none() && is_trait_definition_body(chain, file_cats) {
        resolved =
            definition_parameters("leader_trait").map(|parameters| BlockParameterResolution {
                anchor: "leader_trait",
                parameters,
                description: parameter_owner_description("leader_trait", parameters),
                closed_namespace: false,
            });
    }
    if is_equipment_body(chain, file_cats) {
        resolved = definition_parameters("equipment").map(|parameters| BlockParameterResolution {
            anchor: "equipment",
            parameters,
            description: parameter_owner_description("equipment", parameters),
            closed_namespace: true,
        });
    }
    if is_equipment_bonus_group(chain, file_cats) {
        resolved = definition_parameters("equipment_bonus_group").map(|parameters| {
            BlockParameterResolution {
                anchor: "equipment_bonus_group",
                parameters,
                description: parameter_owner_description("equipment_bonus_group", parameters),
                closed_namespace: true,
            }
        });
    }
    resolved
}

/// Resolve the instance-scoped schema for a document from its file categories.
///
/// A schema opts in with `instance_scoped: true`; its `file_types` name the
/// FileCategory values where its instances live. One schema per file family is
/// expected, so the first match is the answer.
pub fn instance_scoped_schema(file_cats: &[&str]) -> Option<&'static BlockSchema> {
    get_definitions().values().find(|d| {
        d.instance_scoped
            && d.file_types
                .iter()
                .any(|ft| file_cats.iter().any(|c| c.eq_ignore_ascii_case(ft)))
    })
}

/// The name of [`instance_scoped_schema`] for a document, when one matches.
pub fn instance_scoped_schema_name(file_cats: &[&str]) -> Option<&'static str> {
    instance_scoped_schema(file_cats).map(|d| d.name.as_str())
}

/// True when `chain` (enclosing block keys, innermost first) sits directly in
/// an instance body of the document's instance-scoped schema.
///
/// Shape rule, shared with the decision instances it generalises: the
/// innermost block names neither a documented schema nor a transparent
/// container. When the schema names an `instance_container`, the chain must
/// reach it (idea entries sit one level below their category, character
/// entries directly inside `characters`); without one, the original decision
/// shape applies: exactly two blocks, instance below an arbitrary category.
/// Deeper chains (inside `available`, `complete_effect`, ...) hold plain
/// triggers/effects and resolve normally.
pub fn is_instance_scoped_body(chain: &[String], file_cats: &[&str]) -> bool {
    let Some(schema) = instance_scoped_schema(file_cats) else {
        return false;
    };
    let Some(key) = chain.first() else {
        return false;
    };
    if is_transparent_block(key) || block_parameters(key).is_some() {
        return false;
    }
    match schema.instance_container.as_deref() {
        Some(container) => chain.iter().any(|k| k.eq_ignore_ascii_case(container)),
        None => chain.len() == 2,
    }
}

/// [`is_instance_scoped_body`] for callers that already hold the two keys.
///
/// The semantic-token walker sees `instance = { … }` inside its container as
/// `(key, parent_key)` and has no chain to build, so this avoids allocating two
/// `String`s per block it descends into. Returns the schema name to thread as
/// the parameter anchor for the instance's children.
pub fn is_instance_scoped_body_keys(
    key: &str,
    parent: &str,
    file_cats: &[&str],
) -> Option<&'static str> {
    let _ = parent;
    let schema = instance_scoped_schema(file_cats)?;
    if is_transparent_block(key) || block_parameters(key).is_some() {
        return None;
    }
    Some(schema.name.as_str())
}

/// True when the cursor sits directly inside a trait definition body.
///
/// Trait ids are arbitrary (`independence_activist`, `SPF_Colonial_administration`),
/// so — like decision instances — no block key routes to the `leader_trait`
/// schema: the `leader_traits` / `unit_leader_traits` container does. Without
/// this the body has no parameter table, which is why `sprite`,
/// `custom_modifier_tooltip` and `gui_row` came out uncoloured and missing from
/// completion.
pub fn is_trait_definition_body(chain: &[String], file_cats: &[&str]) -> bool {
    let keys: Vec<&str> = chain.iter().map(String::as_str).collect();
    trait_definition(&keys, file_cats)
}

/// [`is_trait_definition_body`] for callers that already hold the two keys.
pub fn is_trait_definition_body_keys(key: &str, parent: &str, file_cats: &[&str]) -> bool {
    trait_definition(&[key, parent], file_cats)
}

/// True when `key` opens an equipment definition body (`common/units/equipment`).
///
/// Equipment blocks are named after the equipment, so — like traits and
/// decisions — no block key routes to the `equipment` schema: the `equipments`
/// container does.
pub fn is_equipment_body(chain: &[String], _file_cats: &[&str]) -> bool {
    matches!(chain, [key, parent] if parent == "equipments" && !key.is_empty())
}

/// True when `key` opens the stat body of one equipment group inside an
/// `equipment_bonus` block.
///
/// ```hoi4
/// equipment_bonus = {
///     armor = {            # <- equipment group (archetype or unit type)
///         armor_value = 0.02   # <- equipment stat
///     }
/// }
/// ```
///
/// The group key is an archetype or a unit `type`, both of which are a
/// different namespace from the stats, so the schema is reached through
/// `equipment_bonus` rather than the key.
pub fn is_equipment_bonus_group(chain: &[String], _file_cats: &[&str]) -> bool {
    match chain {
        [key, parent, ..] if parent == "equipment_bonus" => !key.is_empty(),
        // Special projects reach the same shape one block deeper:
        // `add_equipment_bonus = { name = … bonus = { <group> = { <stat> } } }`
        [key, bonus, project, ..] if bonus == "bonus" && project == "add_equipment_bonus" => {
            !key.is_empty()
        }
        _ => false,
    }
}

/// True when the cursor sits directly in a block that takes equipment groups
/// as keys: `equipment_bonus = { … }` or the `bonus` block of
/// `add_equipment_bonus`.
pub fn is_equipment_bonus_container(chain: &[String]) -> bool {
    match chain {
        [first, ..] if first == "equipment_bonus" => true,
        [first, second, ..] if first == "bonus" && second == "add_equipment_bonus" => true,
        _ => false,
    }
}

/// [`is_equipment_bonus_container`] for callers that already hold the block
/// key and its parent key. `parent` is the key of the enclosing block (`None`
/// at file top level), which is what distinguishes the `bonus` block of
/// `add_equipment_bonus` from a bare `bonus` key elsewhere.
pub fn is_equipment_bonus_container_keys(key: &str, parent: Option<&str>) -> bool {
    key.eq_ignore_ascii_case("equipment_bonus")
        || (key.eq_ignore_ascii_case("bonus")
            && parent.is_some_and(|p| p.eq_ignore_ascii_case("add_equipment_bonus")))
}

/// [`is_equipment_body`] for callers that already hold the two keys.
pub fn is_equipment_body_keys(key: &str, parent: &str) -> bool {
    parent == "equipments" && !key.is_empty()
}

/// [`is_equipment_bonus_group`] for callers that already hold the two keys.
pub fn is_equipment_bonus_group_keys(key: &str, parent: &str) -> bool {
    parent == "equipment_bonus" && !key.is_empty()
}

fn trait_definition(chain: &[&str], file_cats: &[&str]) -> bool {
    if chain.len() != 2 {
        return false;
    }
    if !matches!(chain[1], "leader_traits" | "unit_leader_traits") {
        return false;
    }
    if chain[0].is_empty() || chain[0].starts_with('@') {
        return false;
    }
    file_cats
        .iter()
        .any(|c| *c == "CountryLeaderTraits" || *c == "UnitLeaderTraits")
}

/// Resolve a key against the immediate parent first, then a threaded
/// param-container anchor. Shared by semantic tokens, hover, and completion
/// so a folder's `ledger`/`doctrine` classify identically everywhere.
pub fn lookup_parameter_with_anchor<'a>(
    parent: Option<&'a str>,
    anchor: Option<&'a str>,
    key: &str,
) -> Option<(&'a str, &'static ParameterDef)> {
    if let Some(p) = parent {
        if let Some(def) = lookup_parameter(p, key) {
            return Some((p, def));
        }
    }
    let a = anchor?;
    let def = lookup_parameter(a, key)?;
    Some((a, def))
}

/// Check if a keyword is a transparent block type
pub fn is_transparent_block(key: &str) -> bool {
    DATA.transparent_block_types
        .iter()
        .any(|t| t.eq_ignore_ascii_case(key))
}

/// Get all built-in dynamic variables (383 entries from the official docs).
///
/// Keys are lowercase base names (e.g. `faction_members`). Use the
/// helpers below rather than hashing directly — they strip scope prefixes
/// (`ROOT.faction_members` → `faction_members`) and are case-insensitive.
#[allow(dead_code)]
pub fn get_dynamic_variables() -> &'static HashMap<String, DynamicVariable> {
    &DATA.dynamic_variables
}

/// Lookup a dynamic variable by name, stripping a scope prefix if present
/// (`ROOT.faction_members` → `faction_members`) and case-insensitively.
pub fn lookup_dynamic_variable(name: &str) -> Option<&'static DynamicVariable> {
    let base = name.rsplit('.').next().unwrap_or(name);
    // DB keys are lowercase; fast path exact then fallback lowercase
    if let Some(v) = DATA.dynamic_variables.get(base) {
        return Some(v);
    }
    DATA.dynamic_variables.get(&base.to_ascii_lowercase())
}

/// True when `name` names a built-in *array* dynamic variable
/// (e.g. `faction_members`, `allies`, `owned_states`, `countries`).
pub fn is_builtin_array(name: &str) -> bool {
    lookup_dynamic_variable(name).is_some_and(|v| v.is_array)
}

/// Element scope of the engine-provided dynamic arrays (`owned_states`,
/// `faction_members`, ...).
///
/// The official dynamic-variable docs describe each array but never state its
/// element type, so this table is curated from vanilla usage inside scope
/// loops (`for_each_scope_loop` / `any_of_scopes` bodies): `core_countries`
/// bodies run Country effects (`transfer_state`, `declare_war_on`), `core_states`
/// / `states` bodies run State triggers (`is_owned_by`, `is_core_of`), and
/// `faction_members` / `subjects` / `majors` bodies run Country triggers.
/// Arrays holding plain values (`researched_techs`, `technology`,
/// `ideology_groups`, `operations`) and the unverified ones are absent: an
/// `Unknown` element scope makes the loop body Polymorphic (unchecked) rather
/// than guessed.
pub fn builtin_array_element_scope(name: &str) -> Option<Scope> {
    let base = name.rsplit('.').next().unwrap_or(name);
    match base.to_ascii_lowercase().as_str() {
        "allies"
        | "core_countries"
        | "countries"
        | "enemies"
        | "enemies_of_allies"
        | "exiles"
        | "faction_members"
        | "majors"
        | "neighbors"
        | "occupied_countries"
        | "potential_and_current_enemies"
        | "subjects" => Some(Scope::Country),
        "controlled_states"
        | "core_states"
        | "owned_controlled_states"
        | "owned_states"
        | "states" => Some(Scope::State),
        "army_leaders" | "high_command" | "navy_leaders" | "operatives" | "political_advisor" => {
            Some(Scope::Character)
        }
        _ => None,
    }
}

/// True when `name` names any built-in dynamic variable (scalar or array).
/// Built-in scalars (e.g. `stability`) are always defined by the engine and
/// should not be flagged as undefined by `HOM9001` variable checks.
pub fn is_builtin_variable(name: &str) -> bool {
    lookup_dynamic_variable(name).is_some()
}

/// Strip a `var:` / `temp_var:` prefix from a script key or value, returning
/// the variable name that follows it. `temp_var:` is checked first (longer
/// prefix); a bare prefix with nothing after it is not a match.
///
/// Script keys are **not** guaranteed ASCII — `parser::is_identifier_char`
/// accepts non-ASCII alphanumerics, so `café_industry` (13 bytes / 11 chars)
/// and `описание` (16 bytes / 8 chars) are legal keys. The prefix test
/// therefore compares **bytes**, never `&str` slices: `key[..9]` panics
/// whenever the index lands inside a multi-byte char, and a byte-length guard
/// (`len() > 9`) does not prevent that — it is the *slicing* that panics, not
/// the length test. A byte comparison cannot panic, and when it matches, the
/// ASCII prefix guarantees the following index starts a char.
pub fn strip_var_prefix(key: &str) -> Option<&str> {
    let bytes = key.as_bytes();
    if bytes.len() > 9 && bytes[..9].eq_ignore_ascii_case(b"temp_var:") {
        Some(&key[9..])
    } else if bytes.len() > 4 && bytes[..4].eq_ignore_ascii_case(b"var:") {
        Some(&key[4..])
    } else {
        None
    }
}

/// UTF-8 BOM as raw bytes.
pub const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// True when `bytes` starts with EXACTLY ONE UTF-8 BOM — the only correct
/// form for HOI4 localization files (all 2073 vanilla files carry precisely
/// one). Zero BOMs means the game may not load the file's strings; two or
/// more put stray U+FEFF characters after the header position that corrupt
/// line 1. Must be checked on RAW bytes: once decoded to a String, a leading
/// BOM is stripped by parsers/editors and extra ones are zero-width, so the
/// problem is invisible in any text form.
pub fn has_exactly_one_bom(bytes: &[u8]) -> bool {
    bytes.starts_with(&UTF8_BOM) && !bytes[3..].starts_with(&UTF8_BOM)
}

/// Get the V2 data version
#[allow(dead_code)]
pub fn get_version() -> u32 {
    DATA.version
}

/// Legacy scope list — used for hover completion of scope keywords
pub fn get_scopes() -> Vec<&'static str> {
    vec![
        "ROOT",
        "PREV",
        "THIS",
        "FROM",
        "FROM.FROM",
        "FROM.FROM.FROM",
        "FROM.FROM.FROM.FROM",
        "GER",
        "ENG",
        "FRA",
        "ITA",
        "JAP",
        "SOV",
        "USA",
    ]
}

/// Legacy loc commands list
pub fn get_loc_commands() -> Vec<&'static str> {
    vec![
        "GetName",
        "GetNameDef",
        "GetNameDefCap",
        "GetAdjective",
        "GetAdjectiveCap",
        "GetTag",
        "GetRulingIdeology",
        "GetRulingIdeologyNoun",
        "GetPartyName",
        "GetPartySupport",
        "GetLeaderName",
        "GetLeaderNameDef",
        "GetPlayerName",
        "GetCapitalName",
        "GetLastElection",
        "GetRulingParty",
        "GetRulingPartyLong",
        "GetCommunistParty",
        "GetDemocraticParty",
        "GetFascistParty",
        "GetNeutralParty",
        "GetCommunistLeader",
        "GetDemocraticLeader",
        "GetFascistLeader",
        "GetNeutralLeader",
        "GetPowerBalanceName",
        "GetPowerBalanceModDesc",
        "GetRightSideName",
        "GetLeftSideName",
        "GetActiveSideName",
        "GetActiveRangeName",
        "GetActiveRangeModDesc",
        "GetActiveRangeRuleDesc",
        "GetActiveRangeActivationEffect",
        "GetActiveRangeDeactivationEffect",
        "GetChangeRateDesc",
        "GetBopTrendTextIcon",
        "GetSheHe",
        "GetSheHeCap",
        "GetHerHim",
        "GetHerHimCap",
        "GetHerHis",
        "GetHerHisCap",
        "GetHersHis",
        "GetHersHisCap",
        "GetHerselfHimself",
        "GetHerselfHimselfCap",
        "GetIdeology",
        "GetIdeologyGroup",
        "GetRank",
        "GetCodeName",
        "GetCallsign",
        "GetSurname",
        "GetFullName",
        "GetWing",
        "GetWingShort",
        "GetAceType",
        "GetMissionRegion",
        "GetTokenKey",
        "GetTokenLocalizedKey",
        "GetDateString",
        "GetDateStringShortMonth",
        "GetDateStringNoHour",
        "GetDateStringNoHourLong",
        "GetManpower",
        "GetFactionName",
        "GetAgency",
        "GetNameWithFlag",
        "GetFlag",
        "GetDate",
        "GetTime",
        "GetYear",
        "GetMonth",
        "GetDay",
        "GetID",
        "GetCapitalVictoryPointName",
        "GetOldName",
        "GetOldNameDef",
        "GetOldNameDefCap",
        "GetOldAdjective",
        "GetOldAdjectiveCap",
        "GetNonIdeologyName",
        "GetNonIdeologyNameDef",
        "GetNonIdeologyNameDefCap",
        "GetNonIdeologyAdjective",
        "GetNonIdeologyAdjectiveCap",
        "GetLeader",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_v2_json_loads() {
        assert!(!get_triggers().is_empty(), "Triggers should not be empty");
        assert!(!get_effects().is_empty(), "Effects should not be empty");
        assert!(!get_modifiers().is_empty(), "Modifiers should not be empty");
        assert!(get_version() >= 2, "Version should be 2 or higher");
    }

    #[test]
    fn test_strip_var_prefix_is_char_boundary_safe() {
        // Script keys are not guaranteed ASCII, and a byte-length guard does
        // NOT make a `&str` slice safe: every adversarial input below panicked
        // (`byte index N is not a char boundary`) before the prefix test was
        // switched to a byte comparison.
        assert_eq!(strip_var_prefix("var:x"), Some("x"));
        assert_eq!(strip_var_prefix("VAR:x"), Some("x"));
        assert_eq!(strip_var_prefix("temp_var:x"), Some("x"));
        assert_eq!(strip_var_prefix("TEMP_VAR:x"), Some("x"));
        // Scope-qualified names are returned verbatim.
        assert_eq!(
            strip_var_prefix("var:ETH.host_nation"),
            Some("ETH.host_nation")
        );

        // Adversarial: multi-byte chars straddling byte 4 and byte 9.
        assert_eq!(strip_var_prefix("aééé"), None);
        assert_eq!(strip_var_prefix("café_industry"), None);
        assert_eq!(strip_var_prefix("описание"), None);
        assert_eq!(strip_var_prefix("temp_varé"), None);

        // A non-ASCII name AFTER a real prefix still strips.
        assert_eq!(strip_var_prefix("var:описание"), Some("описание"));
        assert_eq!(strip_var_prefix("temp_var:café"), Some("café"));

        // Bare prefixes are not references, nor are lookalike words.
        assert_eq!(strip_var_prefix("var:"), None);
        assert_eq!(strip_var_prefix("temp_var:"), None);
        assert_eq!(strip_var_prefix("variable"), None);
        assert_eq!(strip_var_prefix(""), None);
    }

    #[test]
    fn test_allows_scope() {
        let usage = ScopeUsage {
            usage: vec![Scope::Country],
            usage_restriction: String::new(),
        };
        assert!(usage.allows(&Scope::Country));
        assert!(!usage.allows(&Scope::State));
    }

    #[test]
    fn test_contains_scope() {
        let usage = ScopeUsage {
            usage: vec![Scope::Country, Scope::State],
            usage_restriction: String::new(),
        };
        assert!(usage.contains(&Scope::Country));
        assert!(!usage.contains(&Scope::Unit));
    }

    #[test]
    fn test_v1_v2_deser() {
        // V1 format (list of scopes)
        let v1_json = r#"{"name": "test", "scopes": ["Country", "State"]}"#;
        let entity: HOI4Entity = serde_json::from_str(v1_json).unwrap();
        assert_eq!(entity.scopes.usage.len(), 2);
        assert!(entity.scopes.allows(&Scope::Country));
        assert!(!entity.scopes.allows(&Scope::Unit));

        // V2 format (struct with usage)
        let v2_json = r#"{"name": "test", "scopes": {"usage": ["Country", "Character"], "usage_restriction": "test"}}"#;
        let entity: HOI4Entity = serde_json::from_str(v2_json).unwrap();
        assert_eq!(entity.scopes.usage.len(), 2);
        assert!(entity.scopes.allows(&Scope::Country));
        assert_eq!(entity.scopes.usage_restriction, "test");
    }

    #[test]
    fn test_lookup_pushes_scope() {
        // any_country is a scope-pusher: push Country scope
        let result = lookup_pushes_scope("any_country");
        assert_eq!(
            result,
            Some(Scope::Country),
            "any_country should push Country scope"
        );

        // every_state pushes State scope
        let result = lookup_pushes_scope("every_state");
        assert_eq!(
            result,
            Some(Scope::State),
            "every_state should push State scope"
        );

        // every_country pushes Country scope (iteration target)
        let result = lookup_pushes_scope("every_country");
        assert_eq!(
            result,
            Some(Scope::Country),
            "every_country should push Country scope"
        );

        // Unknown entity has no pushes_scope
        let result = lookup_pushes_scope("nonexistent_trigger_xyz");
        assert!(result.is_none());

        // Case-insensitive: DB keys are lowercase, files may write any case
        // (mirrors lookup_chain_target). Uppercase must resolve identically.
        assert_eq!(
            lookup_pushes_scope("every_country"),
            lookup_pushes_scope("EVERY_COUNTRY"),
            "lookup_pushes_scope must be case-insensitive"
        );
        assert_eq!(lookup_pushes_scope("ALL_CORE_STATE"), Some(Scope::State));

        // Decision/mission appearance block pushes Country scope
        assert_eq!(
            lookup_pushes_scope("activation"),
            Some(Scope::Country),
            "activation should push Country scope"
        );
    }

    #[test]
    fn test_is_known_entity() {
        assert!(is_known_entity("has_government"));
        assert!(is_known_entity("add_ideas"));
        assert!(is_known_entity("activation"));
        assert!(!is_known_entity("definitely_not_a_real_trigger_xyz123"));
    }

    #[test]
    fn test_lookup_entity_and_parameters() {
        // Entity lookup is case-insensitive and covers all three families.
        assert!(lookup_entity("add_ideas").is_some());
        assert!(lookup_entity("ADD_IDEAS").is_some(), "case-insensitive");
        assert!(lookup_entity("has_government").is_some());
        assert!(lookup_entity("army_attack_factor").is_some(), "modifiers");
        assert!(lookup_entity("not_a_real_entity_xyz").is_none());

        // add_timed_idea documents idea/days/months/years (populated from the
        // wiki docs by server/scripts/parse_wiki_parameters.py).
        let entity = lookup_entity("add_timed_idea").expect("add_timed_idea in DB");
        let params = &entity.parameters;
        assert!(
            params.contains_key("idea") && params.contains_key("days"),
            "add_timed_idea should document idea + days, got: {:?}",
            params.keys().collect::<Vec<_>>()
        );

        // lookup_parameter: case-insensitive on both the entity and the param.
        let days = lookup_parameter("add_timed_idea", "days").expect("days param");
        assert!(
            !days.description.is_empty(),
            "days should have a description"
        );
        assert!(lookup_parameter("ADD_TIMED_IDEA", "DAYS").is_some());
        // Unknown param on a documented entity -> None.
        assert!(lookup_parameter("add_timed_idea", "bogus_key").is_none());
        // Unknown entity -> None.
        assert!(lookup_parameter("not_a_real_entity_xyz", "days").is_none());

        // block_parameters returns the map for documented blocks, an
        // (empty) map for undocumented entities — consumers check is_empty().
        // Returns None only for keys that are neither entity nor definition.
        assert!(block_parameters("add_timed_idea").is_some());
        assert!(
            block_parameters("add_timed_idea").is_some_and(|p| !p.is_empty()),
            "documented entity should have a non-empty parameters map"
        );
        assert!(
            block_parameters("add_political_power").is_some_and(|p| p.is_empty()),
            "undocumented entity keeps an empty parameters map"
        );
        assert!(
            block_parameters("not_a_real_entity_xyz").is_none(),
            "unknown keys resolve to neither table"
        );
    }

    #[test]
    fn test_add_manpower_documents_scope_dispatch() {
        // add_manpower means two different things depending on scope: Country
        // scope feeds the manpower pool, State scope adds population (the value
        // state history stores as `manpower`). Hover and completion render only
        // `description`, so it has to name both — the wiki-derived text used to
        // describe the state behaviour alone, which left the country-scope
        // meaning unstated.
        let entity = lookup_entity("add_manpower").expect("add_manpower in DB");
        assert!(entity.scopes.allows(&Scope::Country));
        assert!(entity.scopes.allows(&Scope::State));
        assert!(
            entity.description.contains("manpower pool"),
            "country behaviour missing from description: {}",
            entity.description
        );
        assert!(
            entity.description.contains("population"),
            "state behaviour missing from description: {}",
            entity.description
        );
    }

    #[test]
    fn test_definitions_are_not_entities() {
        // The architectural invariant: definition-block schemas (focuses,
        // technology folders, ...) must NEVER resolve through the
        // trigger/effect/modifier path, or they leak into scope-filtered
        // completion and HOM004 as invocable effects.
        for key in [
            "focus",
            "shared_focus",
            "joint_focus",
            "technology_folders",
            "technology_categories",
        ] {
            assert!(
                lookup_entity(key).is_none(),
                "{key} is a definition, not an invocable entity"
            );
            assert!(
                !is_known_entity(key),
                "{key} must not count as a known trigger/effect/modifier"
            );
            let def = lookup_definition(key)
                .unwrap_or_else(|| panic!("{key} must resolve as a definition"));
            assert_eq!(def.name, key);
        }
        for key in ["focus", "shared_focus", "joint_focus", "technology_folders"] {
            assert!(
                lookup_definition(key).is_some_and(|d| !d.parameters.is_empty()),
                "{key} must carry its documented sub-keys"
            );
        }
        // Case-insensitive like every other data lookup.
        assert!(lookup_definition("FOCUS").is_some());
        assert!(lookup_definition("Technology_Folders").is_some());
        assert!(lookup_definition("not_a_real_entity_xyz").is_none());
        // Param resolution spans both tables: definition sub-keys resolve
        // exactly like effect sub-keys.
        assert!(lookup_parameter("focus", "available_if_capitulated").is_some());
        assert!(lookup_parameter("technology_folders", "ledger").is_some());
        assert!(block_parameters("focus").is_some_and(|p| !p.is_empty()));
        assert!(definition_parameters("shared_focus").is_some_and(|p| !p.is_empty()));
        assert!(definition_parameters("add_timed_idea").is_none());
        // Param-container anchoring spans both tables too.
        assert!(is_param_container("focus"));
        assert!(is_param_container("technology_folders"));
        assert!(!is_param_container("technology_categories"));
        // Definition names still seed the static keyword set (highlighting
        // unchanged after the move out of EFFECTS) without being invocable.
        let kw = crate::backend::build_static_semantic_keywords();
        for key in [
            "focus",
            "shared_focus",
            "joint_focus",
            "technology_folders",
            "technology_categories",
        ] {
            assert!(kw.contains(key), "keyword set missing definition {key}");
        }
    }

    #[test]
    fn test_dual_shape_file_aware_ordering() {
        // country_event lives in BOTH tables: invocation effect (id/days)
        // and definition schema (title/desc/option). `id` is genuinely
        // shared; the two shapes are otherwise disjoint.
        let inv = block_parameters("not_events_file_sentinel").is_none();
        assert!(inv, "sanity: unknown keys resolve to neither table");
        let entity_params = block_parameters("country_event").expect("invocation in effects");
        let def_params = definition_parameters("country_event").expect("definition in definitions");
        assert!(entity_params.contains_key("id") && def_params.contains_key("id"));
        assert!(def_params.contains_key("title"));
        assert!(!entity_params.contains_key("title"));
        assert!(entity_params.contains_key("days"));
        assert!(!def_params.contains_key("days"));

        // In an Events file the top-level declaration resolves definition-side;
        // elsewhere (and for nested invocations inside event files) the entity
        // wins; a definition file can still nest an invocation (fall-through).
        // Definition-only params stay visible everywhere (additive).
        let events = ["Events"];
        let decisions = ["Decisions"];
        let title_events = lookup_parameter_in_file("country_event", "title", &events, true)
            .expect("title in Events");
        assert!(title_events.description.contains("header"));
        // Nested occurrence in the same file: entity-first, which falls through
        // to the unified tables — the definition doc still shows (additive).
        let title_nested = lookup_parameter_in_file("country_event", "title", &events, false)
            .expect("nested title falls through to unified lookup");
        assert!(title_nested.description.contains("header"));
        // `id` is genuinely shared: file context picks the description.
        let id_events =
            lookup_parameter_in_file("country_event", "id", &events, true).expect("id in Events");
        assert!(id_events.description.contains("prefix.number"));
        let id_other = lookup_parameter_in_file("country_event", "id", &decisions, false)
            .expect("id elsewhere");
        assert!(id_other.description.contains("event to fire"));
        assert!(lookup_parameter_in_file("country_event", "days", &decisions, false).is_some());
        assert!(lookup_parameter_in_file("country_event", "days", &events, false).is_some());
        assert!(
            block_parameters_in_file("country_event", &events, true)
                .is_some_and(|p| p.contains_key("option"))
        );
        assert!(
            block_parameters_in_file("country_event", &decisions, false)
                .is_some_and(|p| !p.contains_key("option"))
        );
        // Nested map lookup in the matching file: invocation form.
        assert!(
            block_parameters_in_file("country_event", &events, false)
                .is_some_and(|p| p.contains_key("days") && !p.contains_key("option"))
        );
        // Single-shape keys are unaffected by file context.
        assert!(lookup_parameter_in_file("add_timed_idea", "days", &events, false).is_some());
        assert!(lookup_parameter_in_file("focus", "available", &["Focuses"], false).is_some());
    }

    #[test]
    fn block_schema_query_resolves_parameters_with_case_fallback() {
        let chain = vec!["country_event".to_string()];
        let cats: &[&str] = &["Events"];
        let query = BlockSchemaQuery::new(&chain, cats);
        let (anchor, exact) = query
            .resolve_parameter("title")
            .expect("country_event title resolves");
        assert_eq!(anchor, "country_event");
        let (_, upper) = query.resolve_parameter("TITLE").expect("case fallback");
        assert_eq!(exact.description, upper.description);
        assert!(query.body_owner().is_none());
        assert!(BlockSchemaQuery::new(&[], &[]).resolve().is_none());
    }

    #[test]
    fn test_is_instance_scoped_body() {
        let decisions = ["Decisions"];
        let ideas = ["Ideas"];
        let characters = ["Characters"];
        let events = ["Events"];

        // Decision shape: instance directly below an arbitrary category.
        assert!(is_instance_scoped_body(
            &["TAG_my_decision".to_string(), "TAG_category".to_string()],
            &decisions
        ));
        // Idea shape: instance below its category, container further out.
        assert!(is_instance_scoped_body(
            &[
                "my_idea".to_string(),
                "political_advisor".to_string(),
                "ideas".to_string()
            ],
            &ideas
        ));
        // Character shape: instance directly inside `characters`.
        assert!(is_instance_scoped_body(
            &["GER_hitler".to_string(), "characters".to_string()],
            &characters
        ));
        // Wrong file: no schema, no anchor.
        assert!(!is_instance_scoped_body(
            &["TAG_my_decision".to_string(), "TAG_category".to_string()],
            &events
        ));
        // Too shallow for the decision shape.
        assert!(!is_instance_scoped_body(
            &["TAG_category".to_string()],
            &decisions
        ));
        // A container-scoped schema needs its container in the chain.
        assert!(!is_instance_scoped_body(
            &["my_idea".to_string(), "political_advisor".to_string()],
            &ideas
        ));
        // Deeper bodies and known schemas are not instances.
        assert!(!is_instance_scoped_body(
            &[
                "has_war".to_string(),
                "TAG_my_decision".to_string(),
                "TAG_category".to_string()
            ],
            &decisions
        ));
        assert!(!is_instance_scoped_body(
            &["available".to_string(), "TAG_my_decision".to_string()],
            &decisions
        ));
        assert!(!is_instance_scoped_body(
            &["option".to_string(), "TAG_my_decision".to_string()],
            &decisions
        ));
    }

    /// The `parameters` map is a PARTIAL picture of what a block accepts — the
    /// wiki documents scalar sub-keys but not the nested blocks or the
    /// arbitrary effects/triggers that make up a block's body. Consumers must
    /// therefore treat it as additive (highlight/rank these keys) and never as
    /// an allow-list (offer only these keys / flag anything else).
    ///
    /// These assertions encode that contract against real data so a future
    /// "just return the params" refactor fails loudly here.
    #[test]
    fn test_parameters_are_partial_not_exhaustive() {
        // country_event documents the invocation form (id/days/hours) but NOT
        // the definition form's keys, which are far more common in practice.
        let ce = block_parameters("country_event").expect("country_event documented");
        assert!(ce.contains_key("id"), "invocation form is documented");
        for definition_key in ["title", "desc", "picture", "option", "is_triggered_only"] {
            assert!(
                !ce.contains_key(definition_key),
                "`{definition_key}` is a real country_event key but is NOT in the \
                 parameters map — proof the map is partial and must stay additive"
            );
        }

        // `if` documents else/else_if/limit; its body holds arbitrary effects.
        let if_params = block_parameters("if").expect("if documented");
        assert!(if_params.contains_key("limit"));
        for effect in ["set_country_flag", "country_event", "add_political_power"] {
            assert!(
                !if_params.contains_key(effect),
                "`{effect}` is legal inside `if = {{}}` but undocumented"
            );
        }
    }

    /// Guards the generator's validity filter: a parameter must never be named
    /// after its own block (`is_puppet = {{ is_puppet = ... }}` is nonsense),
    /// and no type may be pure punctuation noise (`""`, `???`). Covers the
    /// `definitions` table too — a junk param is junk wherever it lives.
    #[test]
    fn test_no_malformed_parameters_in_data() {
        let mut problems: Vec<String> = Vec::new();
        for (family, map) in [
            ("triggers", &DATA.triggers),
            ("effects", &DATA.effects),
            ("modifiers", &DATA.modifiers),
        ] {
            for (key, entity) in map {
                for (pname, pdef) in &entity.parameters {
                    if pname == key {
                        problems.push(format!("{family}:{key}.{pname} is self-referential"));
                    }
                    if !pname
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    {
                        problems.push(format!("{family}:{key}.{pname} is not an identifier"));
                    }
                    let t = pdef.param_type.trim();
                    if !t.is_empty() && !t.chars().any(|c| c.is_ascii_alphanumeric()) {
                        problems.push(format!("{family}:{key}.{pname} has noise type {t:?}"));
                    }
                }
            }
        }
        for (key, def) in &DATA.definitions {
            for (pname, pdef) in &def.parameters {
                if pname == key {
                    problems.push(format!("definitions:{key}.{pname} is self-referential"));
                }
                if !pname
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                {
                    problems.push(format!("definitions:{key}.{pname} is not an identifier"));
                }
                let t = pdef.param_type.trim();
                if !t.is_empty() && !t.chars().any(|c| c.is_ascii_alphanumeric()) {
                    problems.push(format!("definitions:{key}.{pname} has noise type {t:?}"));
                }
            }
        }
        assert!(
            problems.is_empty(),
            "malformed parameters in hoi4_data.json (re-run \
             server/scripts/parse_wiki_parameters.py):\n{}",
            problems.join("\n")
        );
    }

    #[test]
    fn test_parameter_def_deser() {
        // Full shape written by the generator script.
        let json = r#"{
            "type": "int",
            "value_type": "number",
            "description": "The number of days to add the idea for.",
            "optional": false,
            "repeated": false
        }"#;
        let p: ParameterDef = serde_json::from_str(json).unwrap();
        assert_eq!(p.param_type, "int");
        assert_eq!(p.value_type, "number");
        assert!(!p.optional);
        assert!(!p.repeated);

        // Minimal shape (older entries / hand-written) — new fields default.
        let minimal: ParameterDef = serde_json::from_str(r#"{"type": "string"}"#).unwrap();
        assert_eq!(minimal.value_type, "");
        assert_eq!(minimal.description, "");
        assert!(!minimal.optional);
        assert!(!minimal.repeated);
    }

    #[test]
    fn test_get_version() {
        assert!(get_version() >= 2);
    }
}

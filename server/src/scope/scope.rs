use crate::data::interner::InternedStr;
use crate::data::layered_value::LayeredValue;
use crate::parser::ast;
use crate::scanner::achievement_scanner::Achievement;
use crate::scanner::character_scanner::Character;
use crate::scanner::unit_scanner::UnitType;
use crate::scanner::variable_scanner::{EventTarget, Variable};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    Global,
    Country,
    State,
    Unit,
    Character,
    MusicStation,
    MusicTrack,
    Achievement,
    Ribbon,
    Idea,
    /// The `hidden_ideas` category inside `ideas = { }`. Works like
    /// `country` as a category keyword, except ideas defined within it
    /// don't show up in the spirit container and don't need a `picture`.
    HiddenIdeaCategory,
    /// A focus tree or continuous focus palette container
    FocusTree,
    /// A national focus, shared focus, or joint focus definition
    NationalFocus,
    /// Strategic region (air zone / naval region)
    StrategicRegion,
    /// Combatant scope used by `common/combat_tactics.txt`: a tactic body and its
    /// `trigger` evaluate in a combined Country+Unit context (vanilla documents
    /// `trigger = { # combined scope for both country and combatant }`), so both
    /// country and unit triggers/effects are valid here. HOM004 accepts either.
    Combatant,
    /// Ace pilot modifier definitions (common/aces/*.txt)
    /// Represents the file-level scope for ace modifier definitions.
    Ace,
    /// File-level scope for `common/technology_tags/*.txt`. Top level holds
    /// only the `technology_categories` / `technology_folders` declaration
    /// blocks — country triggers/effects don't belong here, so this scope
    /// (unlike Global) filters them out of completion.
    TechnologyTags,
    /// File-level scope for `common/technologies/*.txt` (technologies AND
    /// doctrines). Children of `technologies = { ... }` are tech definitions;
    /// regular trigger/effect bodies only appear inside nested evaluation
    /// blocks like `ai_will_do`.
    Technologies,
    /// `technology_categories = { ... }` container (common/technology_tags/*.txt).
    /// Contents are bare category identifiers — no trigger/effect evaluation
    /// happens inside.
    TechnologyCategories,
    /// `technology_folders = { ... }` container (common/technology_tags/*.txt).
    /// Children are dynamically-named folder blocks (`available`/`ledger`/
    /// `doctrine`); the folder's `available` block is evaluated per-country,
    /// so the container is effectively country-scoped.
    TechnologyFolders,
    /// A modifier-application target block (e.g. `unit_modifiers = { }`), an
    /// idea `rule = { }` block, or any other flat bag of modifier keys.
    /// The engine reads these as a flat bag of modifiers and routes them
    /// per-key — not a trigger/effect evaluation scope. V2ScopeRule skips
    /// scope checks inside these blocks.
    ModifierBag,
    /// A trigger block inside a character definition (`allowed`, `available`,
    /// `visible` under `common/characters/` or `generate_character`). The engine
    /// evaluates these with the character as THIS, yet vanilla freely mixes
    /// country triggers (`original_tag`, `has_completed_focus`) with character
    /// triggers (`has_character_flag`, `is_country_leader`) in the same block,
    /// so neither scope describes it. `V2ScopeRule` skips scope checks here —
    /// a false negative is cheaper than flagging valid vanilla content.
    CharacterCondition,
    /// A block whose runtime scope is decided where it is *used*, not where it
    /// is written. `ROOT` inside a dynamic modifier's `enable` /
    /// `remove_trigger` is the scope the modifier was added to: Country for a
    /// modifier added to a country, State for one added to a state (vanilla
    /// `common/dynamic_modifiers/bba_dynamic_modifiers.txt`: "ROOT refers to the
    /// state on which the modifier is added"). No single scope describes it, so
    /// `V2ScopeRule` skips scope checks here.
    Polymorphic,
    /// Structural container for `common/on_actions/*.txt` (`on_actions = { }`). Its children are individual `on_*` blocks, each with its own runtime
    /// scope (Country / State / Character / Unit / Global).
    OnActions,
    /// The `on_state_control_changed` hook. Behaves as Country for THIS and
    /// ROOT (the new controller), but its `FROM.FROM` is the changed STATE:
    /// vanilla comments state the convention at the head of these bodies
    /// ("ROOT is new controller, FROM is old controller, FROM.FROM is state
    /// ID") and every FROM.FROM body runs state triggers and effects.
    OnStateControlChanged,
    /// File-level scope for `common/scripted_effects/*.txt`. Top level holds
    /// `my_effect = { ... }` definitions whose bodies are evaluated in the
    /// caller's scope. This scope skips HOM004 validation at the top level
    /// (like `ModifierBag`) because scripted effects are polymorphic — the
    /// engine runs them in whatever scope they're called from (Country/State/
    /// Character). Explicit iterators (`every_state`, `every_country`, etc.)
    /// still push their respective scopes correctly from here.
    ScriptedEffect,
    /// File-level scope for `common/scripted_triggers/*.txt`. Same semantics
    /// as `ScriptedEffect` — top-level trigger definitions inherit the caller's
    /// scope at use-site.
    ScriptedTrigger,
    /// File-level scope for `common/scripted_localisation/*.txt`.
    ///
    /// A `defined_text = { name/text = { trigger = { ... } localization_key = } }`
    /// body is evaluated in whatever scope the displayed string is used in —
    /// the same polymorphism as `ScriptedEffect`, only for localisation. No
    /// single runtime scope describes it, so HOM004 is skipped at the
    /// structural level while explicit iterators still push their own scopes.
    ScriptedLocalisation,
    Unknown,
}

impl Scope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Scope::Global => "Global",
            Scope::Country => "Country",
            Scope::State => "State",
            Scope::Unit => "Unit",
            Scope::Character => "Character",
            Scope::MusicStation => "Music Station",
            Scope::MusicTrack => "Music Track",
            Scope::Achievement => "Achievement",
            Scope::Ribbon => "Ribbon",
            Scope::Idea => "Idea",
            Scope::HiddenIdeaCategory => "Hidden Idea Category",
            Scope::FocusTree => "Focus Tree",
            Scope::NationalFocus => "National Focus",
            Scope::StrategicRegion => "Strategic Region",
            Scope::Combatant => "Combatant",
            Scope::Ace => "Ace",
            Scope::TechnologyTags => "Technology Tags",
            Scope::Technologies => "Technologies",
            Scope::TechnologyCategories => "Technology Categories",
            Scope::TechnologyFolders => "Technology Folders",
            Scope::ModifierBag => "Modifier Bag",
            Scope::CharacterCondition => "Character Condition",
            Scope::Polymorphic => "Polymorphic",
            Scope::OnActions => "On Actions",
            Scope::OnStateControlChanged => "State Control Changed",
            Scope::ScriptedEffect => "Scripted Effect",
            Scope::ScriptedTrigger => "Scripted Trigger",
            Scope::ScriptedLocalisation => "Scripted Localisation",
            Scope::Unknown => "Unknown",
        }
    }

    /// Return the scope variant used for behavioral filtering (completions,
    /// validation). Focus-related scopes are semantically country-scoped,
    /// so they map to `Country` for filtering purposes.
    pub fn effective_scope(&self) -> Scope {
        match self {
            Scope::FocusTree | Scope::NationalFocus | Scope::Technologies => Scope::Country,
            Scope::Combatant => Scope::Country,
            Scope::OnActions => Scope::Global,
            Scope::OnStateControlChanged => Scope::Country,
            Scope::ScriptedEffect | Scope::ScriptedTrigger | Scope::ScriptedLocalisation => {
                Scope::Country
            }
            // Character condition blocks are character-context trigger blocks;
            // `Character` gives the most useful completion filtering (character
            // triggers dominate them).
            Scope::CharacterCondition => Scope::Character,
            Scope::Polymorphic => Scope::Country,
            Scope::Unknown => Scope::Global,
            other => *other,
        }
    }

    /// Pick the innermost runtime scope from the stack for completion filtering.
    ///
    /// The stack is ordered outermost → innermost, so the LAST concrete scope
    /// is where the cursor actually runs. Ranking by tier instead let an outer
    /// State beat a Country pushed on top of it (an `any_other_country`
    /// iterator inside a state block), which filtered trigger/effect
    /// completions the wrong way. Transparent/bag entries are skipped; an
    /// empty or fully transparent stack falls back to Global.
    pub fn pick_inferred_scope(scopes: &[Scope]) -> Scope {
        scopes
            .iter()
            .rev()
            .copied()
            .find(|scope| !matches!(scope, Scope::ModifierBag | Scope::Unknown))
            .unwrap_or(Scope::Global)
    }

    /// The runtime scope a definition-body scope evaluates against.
    ///
    /// Entity-definition scopes exist so the editor can tell an idea body from
    /// a country body, but the engine evaluates them on a country: a `ROOT`
    /// pointer inside `common/ideas` or a focus tree means the country, not the
    /// definition container. Used by [`ScopeStack::resolve_pointer`] so `ROOT`
    /// does not resolve to `Idea`/`Focus Tree`.
    pub fn runtime_root_scope(&self) -> Scope {
        match self {
            Scope::Idea
            | Scope::HiddenIdeaCategory
            | Scope::NationalFocus
            | Scope::FocusTree
            | Scope::Technologies
            | Scope::ScriptedLocalisation => Scope::Country,
            Scope::OnStateControlChanged => Scope::Country,
            other => *other,
        }
    }

    /// True for scopes that only ever sit at the bottom of a stack: the file's
    /// initial marker, not a scope its content runs in.
    ///
    /// [`ScopeStack::resolve_pointer`] skips one of these at index 0 so `ROOT`
    /// lands on the first *runtime* scope the content executes in. `OnActions`
    /// is the case that matters: the file starts at `OnActions`, each `on_*`
    /// hook pushes its own runtime scope, and `root = { ... }` inside the hook
    /// must resolve to the hook's scope — not to the marker, whose effective
    /// scope is Global (vanilla `07_nsb_on_actions.txt` does exactly this in
    /// 763 places).
    ///
    /// Deliberately narrow: scopes that carry a meaningful runtime root of
    /// their own (`Idea`, `NationalFocus`, `Technologies` → Country; `Ace` →
    /// the ace) are NOT markers, so `ROOT` keeps resolving through them.
    pub fn is_file_level_marker(&self) -> bool {
        matches!(
            self,
            Scope::Global
                | Scope::Unknown
                | Scope::OnActions
                | Scope::ModifierBag
                | Scope::CharacterCondition
                | Scope::TechnologyTags
                | Scope::TechnologyCategories
                | Scope::TechnologyFolders
        )
    }

    /// Map an `on_*` action name to its runtime scope.
    ///
    /// Data collected from wiki + vanilla `common/on_actions/*.txt` + `_documentation.md`:
    /// - `on_startup` is explicitly `none` (Global) — no country context.
    /// - State-default: border wars and naval invasions (THIS = invaded state).
    /// - Unit: `on_add_history` (ROOT = unit).
    /// - Character: unit-leader and operative actions (ROOT/THIS = character/operative).
    /// - Everything else is Country-scoped (ROOT = country, FROM = other country).
    ///
    ///   Unknown `on_*` fall back to Country; prefix `on_daily_`, `on_weekly_`,
    ///   `on_monthly_` are dynamic country-specific variants (Country).
    pub fn on_action_scope(key: &str) -> Option<Scope> {
        let lower = key.to_ascii_lowercase();
        // Dynamic per-country pulses
        if lower.starts_with("on_daily_")
            || lower.starts_with("on_weekly_")
            || lower.starts_with("on_monthly_")
        {
            return Some(Scope::Country);
        }
        match lower.as_str() {
            // Global — explicitly "none"
            "on_startup" => Some(Scope::Global),
            // State-default
            "on_border_war_lost" => Some(Scope::State),
            "on_naval_invasion" => Some(Scope::State),
            "on_paradrop" => Some(Scope::State),
            "on_units_paradropped_in_state" => Some(Scope::State),
            // Unit
            "on_add_history" => Some(Scope::Unit),
            // Character — unit leaders / operatives
            "on_unit_leader_created"
            | "on_army_leader_daily"
            | "on_army_leader_won_combat"
            | "on_army_leader_lost_combat"
            | "on_unit_leader_level_up"
            | "on_army_leader_promoted"
            | "on_unit_leader_promote_from_ranks_veteran"
            | "on_unit_leader_promote_from_ranks_green"
            | "on_deployed_leader_defeated"
            // Operative — THIS is the operative (Character)
            | "on_operative_created"
            | "on_operative_death"
            | "on_operative_recruited"
            | "on_operative_captured"
            | "on_operative_on_mission_spotted"
            | "on_operative_detected_during_operation"
            | "on_operation_completed" => Some(Scope::Character),
            // The one hook whose FROM.FROM is the changed state — see
            // `Scope::OnStateControlChanged`.
            "on_state_control_changed" => Some(Scope::OnStateControlChanged),
            // Country fallback for every other known on_action
            s if s.starts_with("on_") => Some(Scope::Country),
            _ => None,
        }
    }

    pub fn from_str(s: &str) -> Self {
        let s_lower = s.to_ascii_lowercase();
        match s_lower.as_str() {
            "music_station" => Scope::MusicStation,
            "music" => Scope::MusicTrack,
            "state" => Scope::State,
            "strategic_region" => Scope::StrategicRegion,
            "ideas" => Scope::Idea,
            "hidden_ideas" => Scope::HiddenIdeaCategory,
            // Focus-specific scopes — structural containers for focus definitions.
            // Mapped before Country so focus keywords aren't swallowed by the
            // Country wildcard match.
            "focus_tree" | "continuous_focus_palette" => Scope::FocusTree,
            "focus" | "shared_focus" | "joint_focus" => Scope::NationalFocus,
            "on_actions" => Scope::OnActions,
            // Technology tag containers — same reasoning as focus scopes:
            // structural, matched before the Country wildcard list.
            "technology_categories" => Scope::TechnologyCategories,
            "technology_folders" => Scope::TechnologyFolders,
            // Scripted effect/trigger containers — matched before Country
            // wildcard so they're recognized as structural scopes.
            "scripted_effect" | "scripted_effects" => Scope::ScriptedEffect,
            "scripted_trigger" | "scripted_triggers" => Scope::ScriptedTrigger,
            // Character definitions. `characters` is the file-level container in
            // `common/characters/*.txt`; `generate_character` is the effect-block
            // form used by `history/general/*.txt`. Both bodies are evaluated
            // with ROOT/THIS = the character — role blocks (`advisor`,
            // `corps_commander`, `country_leader`, ...) inherit this scope and
            // must NOT be listed here: `country_leader = { ... }` also appears
            // inside effects and decisions, where it is not a character body.
            "characters" | "generate_character" => Scope::Character,
            "country"
            | "ger"
            | "eng"
            | "fra"
            | "ita"
            | "jap"
            | "sov"
            | "usa"
            | "completion_reward"
            | "completion_reward_joint_originator"
            | "completion_reward_joint_member"
            | "select_effect"
            | "bypass_effect"
            | "cancel_effect"
            | "ai_will_do"
            | "available"
            | "activation"
            | "available_if_capitulated"
            | "bypass"
            | "bypass_if_unavailable"
            | "allow_branch"
            | "will_lead_to_war_with"
            | "historical_ai"
            | "joint_trigger"
            | "supports_ai_strategy"
            | "cancel_if_invalid"
            | "continue_if_invalid"
            | "allowed"
            | "allowed_to_remove"
            | "allowed_civil_war"
            | "cancel"
            | "do_effect"
            | "enable"
            | "daily_cost"
            | "on_start"
            | "immediate"
            | "option"
            | "after"
            | "country_event"
            | "news_event"
            | "on_action"
            | "modifier"
            | "trigger"
            | "limit"
            | "chance"
            | "any_country"
            | "every_country"
            | "random_country"
            | "any_neighbor_country"
            | "any_allied_country"
            | "any_war_adversary"
            | "any_war_ally"
            | "any_guaranteed_country"
            | "possible"
            | "happened" => Scope::Country,
            "any_state"
            | "every_state"
            | "random_state"
            | "all_state"
            | "any_neighbor_state"
            | "any_home_state"
            | "any_owned_state"
            | "all_owned_state"
            | "any_controlled_state"
            | "all_controlled_state"
            | "any_core_state"
            | "all_core_state" => Scope::State,
            "unit" | "any_unit" | "every_unit" | "random_unit" => Scope::Unit,
            "character"
            | "any_character"
            | "every_character"
            | "random_character"
            | "any_unit_leader"
            | "any_army_leader"
            | "any_navy_leader"
            | "any_operative_leader"
            | "all_operative_leader"
            | "every_operative_leader"
            | "random_operative_leader" => Scope::Character,
            _ => {
                // Any syntactically valid 3-char tag is a Country scope.
                // Reserved tags (NOT/AND/TAG/…) are *also* valid tags — the
                // engine loads them, they just break map modes etc., so we
                // treat them as Country and warn separately (HOM4005).
                if crate::scanner::country_scanner::is_valid_tag(s) {
                    Scope::Country
                } else {
                    Scope::Unknown
                }
            }
        }
    }
}

/// A node on the scope stack with transparency metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeNode {
    pub scope_type: Scope,
    pub is_transparent: bool,
}

impl ScopeNode {
    pub fn new(scope_type: Scope) -> Self {
        Self {
            scope_type,
            is_transparent: false,
        }
    }
}

/// Resolve a key to its semantic scope, with achievement/ribbon overrides.
/// Use this instead of `Scope::from_str` directly when achievements data is available.
/// This ensures the achievement-override logic lives in one place.
pub fn resolve_key_scope(
    key: &str,
    achievements: Option<&DashMap<InternedStr, LayeredValue<Achievement>>>,
) -> Scope {
    if let Some(achievements) = achievements {
        if let Some(achievement) = achievements.get(key) {
            if achievement.is_ribbon {
                return Scope::Ribbon;
            } else {
                return Scope::Achievement;
            }
        }
    }
    Scope::from_str(key)
}

/// External context for unified scope resolution via [`ScopeStack::resolve_entry_scope`].
///
/// Pass whatever data is available at the call site. Maps that aren't available
/// are `None` — the corresponding lookups are simply skipped.
#[derive(Clone, Copy)]
pub struct ScopeCtx<'a> {
    pub uri: &'a str,
    /// Optional scanner maps so callers that lack them (hover/symbol paths)
    /// don't have to allocate empty DashMaps just to satisfy a non-Optional
    /// span. `None` simply means "no data for this lookup".
    pub event_targets: Option<&'a DashMap<InternedStr, Vec<EventTarget>>>,
    pub characters: Option<&'a DashMap<InternedStr, LayeredValue<Character>>>,
    pub achievements: Option<&'a DashMap<InternedStr, LayeredValue<Achievement>>>,
    /// Tracked variables (`set_variable` etc. via `variable_scanner`) with
    /// statically inferred value scopes. Powers `var:name = { }` /
    /// `temp_var:name = { }` scope blocks. `None` simply means "no data for
    /// this lookup" (unknown vars keep resolving `Unknown`, as before).
    pub variables: Option<&'a DashMap<InternedStr, Vec<Variable>>>,
    /// Sub-unit definitions from `common/units/*.txt`. A technology body keys
    /// blocks by these ids (`motorized = { hardness = 1.0 }`), and the entries
    /// inside are unit stats. `None` simply means "no data for this lookup".
    pub unit_types: Option<&'a DashMap<InternedStr, LayeredValue<UnitType>>>,
    /// Tracked array definitions with their inferred element scope. A
    /// scope-changing array loop (`for_each_scope_loop`, `random_scope_in_array`,
    /// `any_of_scopes`, `all_of_scopes`) pushes the element scope of its
    /// `array = <name>` argument. `None` means no data: the loop body falls to
    /// `Polymorphic` (HOM004 skipped) instead of the caller's scope.
    pub arrays: Option<&'a DashMap<InternedStr, Vec<crate::scanner::variable_scanner::Array>>>,
    /// True when the keys of the block being resolved are `random_list` /
    /// `random_events` weights. A numeric weight is not a state id.
    pub in_random_list: bool,
    /// True inside a decision that carries `state_target`, where `FROM` is the
    /// target state rather than the country.
    pub state_targeted: bool,
    /// Key of the enclosing block — the assignment whose body contains the key
    /// being resolved. `None` at file top level. Lets a rule distinguish a
    /// generic block key whose meaning depends on its parent: `bonus` under
    /// `add_equipment_bonus` is an equipment-modifier container, a bare
    /// `bonus` elsewhere is not.
    pub parent_key: Option<&'a str>,
}

impl<'a> ScopeCtx<'a> {
    /// Build a ctx from a file's scanned maps. The two context flags start
    /// false, which is correct at file root; walkers that descend blocks call
    /// [`child_flags`] and pass the result through [`with_flags`].
    pub fn new(
        uri: &'a str,
        event_targets: Option<&'a DashMap<InternedStr, Vec<EventTarget>>>,
        characters: Option<&'a DashMap<InternedStr, LayeredValue<Character>>>,
        achievements: Option<&'a DashMap<InternedStr, LayeredValue<Achievement>>>,
        variables: Option<&'a DashMap<InternedStr, Vec<Variable>>>,
    ) -> Self {
        ScopeCtx {
            uri,
            event_targets,
            characters,
            achievements,
            variables,
            unit_types: None,
            arrays: None,
            in_random_list: false,
            state_targeted: false,
            parent_key: None,
        }
    }

    /// Attach the sub-unit registry. Callers that resolve blocks inside
    /// `common/technologies/*.txt` pass it so a technology's per-sub-unit
    /// blocks validate in Unit scope; callers that cannot (tests, loc paths)
    /// leave it `None` and the rule simply does not fire.
    #[must_use]
    pub fn with_unit_types(
        mut self,
        unit_types: Option<&'a DashMap<InternedStr, LayeredValue<UnitType>>>,
    ) -> Self {
        self.unit_types = unit_types;
        self
    }

    /// Attach the array registry (with inferred element scopes) so scope-
    /// changing array loops push their element scope.
    #[must_use]
    pub fn with_arrays(
        mut self,
        arrays: Option<&'a DashMap<InternedStr, Vec<crate::scanner::variable_scanner::Array>>>,
    ) -> Self {
        self.arrays = arrays;
        self
    }

    /// Whether `key` names a sub-unit from `common/units/*.txt`.
    fn is_sub_unit(&self, key: &str) -> bool {
        self.unit_types.is_some_and(|m| m.contains_key(key))
    }

    #[must_use]
    pub fn with_flags(self, in_random_list: bool, state_targeted: bool) -> Self {
        ScopeCtx {
            in_random_list,
            state_targeted,
            ..self
        }
    }

    /// Attach the enclosing block key for entries INSIDE that block (see
    /// [`ScopeCtx::parent_key`]).
    #[must_use]
    pub fn with_parent_key(mut self, key: &'a str) -> Self {
        self.parent_key = Some(key);
        self
    }
}

/// Context flags for the entries INSIDE a block whose key is `key`.
///
/// `random_list` and `random_events` both use numeric weights as keys, which
/// must not resolve as state ids. `state_target` marks a decision whose `FROM`
/// is the target state; vanilla writes it as `yes`, a state iterator or a
/// continent name, so any value other than `no` counts.
///
/// The random flag describes this block only (mirroring the validation walker,
/// which resets it per block), while the state-target flag inherits down the
/// tree.
pub fn child_flags(
    key: &str,
    entries: &[ast::Entry],
    source: &str,
    parent_state_targeted: bool,
) -> (bool, bool) {
    (
        is_weight_block_key(key),
        parent_state_targeted || block_targets_state(entries, source),
    )
}

/// `random_list` and `random_events` keys hold weights, not state ids.
pub fn is_weight_block_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("random_list") || key.eq_ignore_ascii_case("random_events")
}

/// Whether a block declares `state_target`.
///
/// The value is not always a boolean. Vanilla writes `state_target = yes`
/// (209 sites), a state iterator (`any_controlled_state` 34, `any_owned_state`
/// 20) and continent names (`europe`, `asia`, `africa`, …). Every form means
/// the decision targets a state, so `FROM` inside its body is that state.
/// Recognising only the boolean left the other forms resolving `FROM` to
/// Country.
pub fn block_targets_state(entries: &[ast::Entry], source: &str) -> bool {
    entries.iter().any(|entry| match entry {
        ast::Entry::Assignment(ass) => {
            ass.key_text(source).eq_ignore_ascii_case("state_target")
                && !matches!(&ass.value.value, ast::Value::Boolean(false))
        }
        _ => false,
    })
}

/// Effects/triggers whose body runs once per array element with THIS set to
/// that element ("changes scope to current element in each iteration" /
/// "runs a loop on an array and check a trigger for each scope in it").
const ARRAY_SCOPE_LOOP_KEYS: [&str; 4] = [
    "for_each_scope_loop",
    "random_scope_in_array",
    "any_of_scopes",
    "all_of_scopes",
];

/// True when `key` names a scope-changing array loop.
pub fn is_array_scope_loop_key(key: &str) -> bool {
    ARRAY_SCOPE_LOOP_KEYS
        .iter()
        .any(|k| key.eq_ignore_ascii_case(k))
}

/// The `array = <name>` argument of a scope-changing array loop body.
fn array_argument<'a>(entries: &'a [ast::Entry], source: &'a str) -> Option<&'a str> {
    entries.iter().find_map(|entry| match entry {
        ast::Entry::Assignment(ass) if ass.key_text(source).eq_ignore_ascii_case("array") => {
            ass.value.value.as_str(source)
        }
        _ => None,
    })
}

/// Detect the initial scope for a script file based on its path — the SAME
/// single source of truth used by the validation walker, hover, and completion
/// so they never diverge on file-type scope inference.
/// File-scope rule: first matching row in [`FILE_SCOPE_RULES`] picks the
/// initial `Scope` for a document. A row matches when the URI contains any
/// `dirs` entry or ends with any `suffixes` entry.
pub(crate) struct FileScopeRule {
    pub dirs: &'static [&'static str],
    pub suffixes: &'static [&'static str],
    pub scope: Scope,
}

impl FileScopeRule {
    fn matches(&self, uri: &str) -> bool {
        self.dirs.iter().any(|d| uri.contains(d)) || self.suffixes.iter().any(|s| uri.ends_with(s))
    }
}

/// Ordered file-scope rules for [`initial_scope_for_uri`] (first match wins;
/// fallback `Scope::Global`). One row per engine directory family — adding a
/// file family adds a row here instead of editing a 100-line if-chain.
pub(crate) const FILE_SCOPE_RULES: &[FileScopeRule] = &[
    // Abilities evaluate in character scope.
    FileScopeRule {
        dirs: &["/common/abilities/"],
        suffixes: &[],
        scope: Scope::Character,
    },
    // Character definitions start in Country scope: ROOT is the country, THIS
    // the character; the `characters` wrapper pushes Character.
    FileScopeRule {
        dirs: &["/common/characters/"],
        suffixes: &[],
        scope: Scope::Country,
    },
    // History files: `capital`, `oob`, `set_technology`, ... at top level.
    FileScopeRule {
        dirs: &["/history/countries/", "/common/decisions/"],
        suffixes: &[],
        scope: Scope::Country,
    },
    // Combat tactics evaluate in a combined Country+Unit context.
    FileScopeRule {
        dirs: &["/common/combat_tactics/"],
        suffixes: &["/common/combat_tactics.txt"],
        scope: Scope::Combatant,
    },
    // Data-only cosmetic/profile assets — modifier/property bags.
    FileScopeRule {
        dirs: &["/common/profile_pictures/", "/common/profile_backgrounds/"],
        suffixes: &[],
        scope: Scope::ModifierBag,
    },
    FileScopeRule {
        dirs: &["/common/aces/"],
        suffixes: &[],
        scope: Scope::Ace,
    },
    // Unit type definitions: `sub_units = { ... }`; no top-level trigger eval.
    FileScopeRule {
        dirs: &["/common/units/"],
        suffixes: &[],
        scope: Scope::Global,
    },
    // Technology tag declarations only.
    FileScopeRule {
        dirs: &["/common/technology_tags/"],
        suffixes: &[],
        scope: Scope::TechnologyTags,
    },
    // Technology/doctrine definitions.
    FileScopeRule {
        dirs: &["/common/technologies/"],
        suffixes: &[],
        scope: Scope::Technologies,
    },
    // AI definition families mapped to Country (no scanners yet).
    FileScopeRule {
        dirs: &[
            "/common/ai_faction_theaters/",
            "/common/ai_focuses/",
            "/common/ai_navy/taskforce/",
            "/common/ai_equipment/",
            "/common/ai_strategy/",
            "/common/ai_strategy_plans/",
            "/common/ai_templates/",
        ],
        suffixes: &[],
        scope: Scope::Country,
    },
    // `on_actions = { on_* = { ... } }` only.
    FileScopeRule {
        dirs: &["/common/on_actions/"],
        suffixes: &[],
        scope: Scope::OnActions,
    },
    // Polymorphic scripted effects/triggers (structural scopes).
    FileScopeRule {
        dirs: &["/common/scripted_effects/"],
        suffixes: &[],
        scope: Scope::ScriptedEffect,
    },
    FileScopeRule {
        dirs: &["/common/scripted_triggers/"],
        suffixes: &[],
        scope: Scope::ScriptedTrigger,
    },
    FileScopeRule {
        dirs: &["/history/units/"],
        suffixes: &[],
        scope: Scope::Country,
    },
    FileScopeRule {
        dirs: &["/common/scripted_localisation/"],
        suffixes: &[],
        scope: Scope::ScriptedLocalisation,
    },
    // Country-evaluated definition families (eligible blocks carry the scope).
    FileScopeRule {
        dirs: &[
            "/common/autonomous_states/",
            "/common/bop/",
            "/common/factions/",
            "/common/doctrines/",
            "/common/military_industrial_organization/",
            "/common/special_projects/",
            "/common/raids/",
            "/common/operations/",
            "/common/intelligence_agencies/",
            "/common/technology_sharing/",
            "/common/collections/",
            "/common/focus_inlay_windows/",
            "/common/operation_phases/",
            "/common/wargoals/",
            "/common/resistance_activity/",
        ],
        suffixes: &[],
        scope: Scope::Country,
    },
];

pub fn initial_scope_for_uri(uri: &str) -> Scope {
    FILE_SCOPE_RULES
        .iter()
        .find(|rule| rule.matches(uri))
        .map_or(Scope::Global, |rule| rule.scope)
}

pub struct ScopeStack {
    nodes: Vec<ScopeNode>,
}

impl ScopeStack {
    pub fn new(initial: Scope) -> Self {
        Self {
            nodes: vec![ScopeNode::new(initial)],
        }
    }

    #[allow(dead_code)]
    pub fn push(&mut self, scope: Scope) {
        self.nodes.push(ScopeNode::new(scope));
    }

    /// Push a scope with explicit transparency flag.
    pub fn push_with(&mut self, scope: Scope, is_transparent: bool) {
        self.nodes.push(ScopeNode {
            scope_type: scope,
            is_transparent,
        });
    }

    pub fn pop(&mut self) -> Option<Scope> {
        self.nodes.pop().map(|n| n.scope_type)
    }

    pub fn current(&self) -> Scope {
        self.nodes.last().map_or(Scope::Global, |n| n.scope_type)
    }

    /// Get the current node for transparency checking
    #[allow(dead_code)]
    pub fn current_node(&self) -> Option<&ScopeNode> {
        self.nodes.last()
    }

    /// Returns scopes as a Vec<Scope> for backward compatibility.
    pub fn stack(&self) -> Vec<Scope> {
        self.nodes.iter().map(|n| n.scope_type).collect()
    }

    /// Iterate over Scope values (not ScopeNode).
    #[allow(dead_code)]
    pub fn iter(&self) -> impl Iterator<Item = &Scope> {
        self.nodes.iter().map(|n| &n.scope_type)
    }

    /// Get all scopes as a slice of nodes
    #[allow(dead_code)]
    pub fn nodes(&self) -> &[ScopeNode] {
        &self.nodes
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The N-th scope above the one the content currently runs in.
    ///
    /// The node that *provides* the current scope is the topmost non-transparent
    /// one; transparent frames above it (`limit`, `trigger`, `if`, `AND` /
    /// `OR` / `NOT`) do not shift PREV. Walking one node back from the top
    /// instead made `every_state = { limit = { PREV = { ... } } }` resolve PREV
    /// to the state being iterated rather than the country that called
    /// `every_state`, which is what the engine evaluates. The file-level marker
    /// is not a scope script can run in, so the search stops below it.
    fn prev_nth(&self, depth: usize) -> Option<Scope> {
        let provider = self.nodes.iter().rposition(|n| !n.is_transparent)?;
        let mut count = 0;
        for (idx, node) in self.nodes[..provider].iter().enumerate().rev() {
            if node.is_transparent {
                continue;
            }
            if idx == 0 && node.scope_type.is_file_level_marker() {
                break;
            }
            count += 1;
            if count == depth {
                return Some(node.scope_type);
            }
        }
        // Nothing below the provider: the current scope was entered straight
        // from the file, so PREV is the scope the file's content runs in (the
        // country for an event or a decision), not the bare marker.
        (depth == 1).then(|| self.nodes[provider].scope_type.runtime_root_scope())
    }

    /// Resolve ROOT/THIS/PREV pointers, using transparency-aware semantics.
    /// - ROOT: First non-transparent scope in the stack
    /// - THIS: Current (top) scope
    /// - PREV: Previous non-transparent scope before the current one
    pub fn resolve_pointer(&self, pointer: &str) -> Scope {
        match pointer.to_ascii_uppercase().as_str() {
            // ROOT = the runtime scope the definition body is evaluated against.
            // The bottom node is the file's initial marker, which is `Global`
            // for definition files (`ideas`, `events`, `common/characters`, ...)
            // — it is not a scope the content runs in, so it is skipped. Entity
            // definition scopes then map to the country they evaluate on
            // (`Idea`, `Focus Tree`, `Technologies`), so `ROOT = { ... }` inside
            // an idea checks country triggers, as vanilla expects.
            "ROOT" => self
                .nodes
                .iter()
                .enumerate()
                .find(|(idx, n)| {
                    !n.is_transparent && !(*idx == 0 && n.scope_type.is_file_level_marker())
                })
                .map_or(Scope::Global, |(_, n)| n.scope_type.runtime_root_scope()),
            "THIS" => self.current(),
            "PREV" => self.prev_nth(1).unwrap_or(Scope::Global),
            _ => Scope::Unknown,
        }
    }

    /// Resolve a dot-notation scope chain like `ROOT.owner.capital.controller`.
    ///
    /// Walk the chain using V2 chain target data:
    /// 1. Split on `.`
    /// 2. First segment: resolve via pointer or from_str
    /// 3. Subsequent segments: look up chain_target(current, segment) in V2 data
    /// 4. Returns `(final_scope, is_known)`
    #[allow(dead_code)]
    pub fn resolve_chain(&self, key: &str) -> (Scope, bool) {
        let parts: Vec<&str> = key.split('.').collect();
        if parts.is_empty() {
            return (Scope::Unknown, false);
        }

        // Resolve the first segment
        let first = parts[0];
        let (mut current, mut known) = match first.to_ascii_uppercase().as_str() {
            "ROOT" => (self.resolve_pointer("ROOT"), true),
            "THIS" => (self.resolve_pointer("THIS"), true),
            "PREV" => (self.resolve_pointer("PREV"), true),
            "FROM" => (Scope::Country, true),
            _ => {
                let s = Scope::from_str(first);
                let known = s != Scope::Unknown;
                (s, known)
            }
        };

        // Walk subsequent segments via chain targets
        for segment in &parts[1..] {
            if let Some(target) = crate::data::hoi4_data::lookup_chain_target(&current, segment) {
                current = target.scope;
            } else {
                // Unknown link — try from_str as fallback
                let s = Scope::from_str(segment);
                if s != Scope::Unknown {
                    current = s;
                } else if segment.len() == 3
                    && segment.is_ascii()
                    && segment.as_bytes()[0].is_ascii_alphabetic()
                    && segment.as_bytes()[0].is_ascii_uppercase()
                {
                    // Country tag
                    current = Scope::Country;
                } else {
                    known = false;
                    break;
                }
            }
        }

        (current, known)
    }

    /// Resolve a meta-scope reference dynamically based on the current
    /// scope stack context.
    ///
    /// HOI4 defines several meta-scopes that refer to contextual scopes
    /// rather than named ones:
    ///
    /// | Keyword | Resolves to |
    /// |---------|------------|
    /// | `THIS`  | Current scope (top of stack) |
    /// | `ROOT`  | First non-transparent scope pushed (the entry point of the block) |
    /// | `PREV`  | Previous non-transparent scope (one level up) |
    /// | `PREVPREV` | Two non-transparent scopes up |
    /// | `FROM`  | Event/action source scope — typically `Country` |
    /// | `FROM.FROM` | Chained FROM — typically `Country` |
    ///
    /// Returns `None` when the key is not a meta-scope, so callers can
    /// fall back to [`Scope::from_str`] or [`resolve_key_scope`].
    pub fn resolve_meta_scope(&self, key: &str) -> Option<Scope> {
        let upper = key.to_ascii_uppercase();
        match upper.as_str() {
            // THIS = current scope (top of stack).
            // Always succeeds because the stack is never empty
            // (it always has at least Global).
            "THIS" => Some(self.current()),

            // ROOT = the first non-transparent scope pushed after Global.
            // In HOI4 this is usually Country (events, focuses, decisions),
            // but can be State (state events) or Character (character events).
            "ROOT" => Some(self.resolve_pointer("ROOT")),

            // PREV = previous non-transparent scope (one above current).
            // PREVPREV, PREVPREVPREV, etc. = N non-transparent scopes up.
            // We handle any string made of consecutive "PREV" parts.
            "PREV" | "PREVPREV" | "PREVPREVPREV" | "PREVPREVPREVPREV" => {
                let depth = upper.matches("PREV").count();
                Some(self.prev_nth(depth).unwrap_or(Scope::Unknown))
            }

            // FROM = source scope in events / targeted effects.
            // Cannot be determined statically without tracking which
            // event/effect fired this block. Default to Country since
            // most senders are countries.
            "FROM" => Some(Scope::Country),

            // In `on_state_control_changed` FROM.FROM is the changed state
            // (vanilla comments: "ROOT is new controller, FROM is old
            // controller, FROM.FROM is state ID"); elsewhere chained FROM
            // defaults to Country below.
            "FROM.FROM"
                if self
                    .nodes
                    .iter()
                    .any(|n| n.scope_type == Scope::OnStateControlChanged) =>
            {
                Some(Scope::State)
            }

            // Chained FROM references: FROM.FROM, FROM.FROM.FROM.
            // Also default to Country.
            _ if upper.starts_with("FROM.") => {
                let count = upper.matches("FROM").count();
                if count > 3 || count == 0 {
                    Some(Scope::Unknown)
                } else {
                    Some(Scope::Country)
                }
            }

            _ => None,
        }
    }

    /// Resolve a block-valued assignment key with its body entries available.
    ///
    /// Scope-changing array loops (`for_each_scope_loop`, `random_scope_in_array`,
    /// `any_of_scopes`, `all_of_scopes`) run their body once per array element
    /// with THIS set to that element. Their pushed scope is the array's element
    /// scope: read from the body's `array = <name>` argument and resolved
    /// through the array registry (`ctx.arrays`) or the builtin array table.
    /// When the element scope cannot be resolved the body goes `Polymorphic`
    /// (V2ScopeRule skips it) instead of inheriting the caller's scope, because
    /// validating a state-array loop at Country reports every state-scoped
    /// trigger and effect inside it.
    pub fn resolve_block_entry_scope(
        &self,
        key: &str,
        entries: &[ast::Entry],
        source: &str,
        ctx: &ScopeCtx,
    ) -> (Scope, bool) {
        if is_array_scope_loop_key(key) {
            let element = array_argument(entries, source)
                .map(|name| self.array_element_scope(name, ctx))
                .unwrap_or(Scope::Unknown);
            return if element == Scope::Unknown {
                (Scope::Polymorphic, false)
            } else {
                (element, false)
            };
        }
        self.resolve_entry_scope(key, ctx)
    }

    /// Element scope of an array named by a scope loop's `array =` argument.
    ///
    /// Definition names are stored as written by `add_to_array`, while loops
    /// address them through scope prefixes (`ROOT.arr`, `TAG.arr`,
    /// `global.arr`, `PREV.arr`): try the whole name, then the tail after the
    /// last dot. Definitions that disagree on the element scope are treated as
    /// Unknown (ambiguous). Builtin engine arrays resolve from the static
    /// table when no definition exists.
    fn array_element_scope(&self, name: &str, ctx: &ScopeCtx) -> Scope {
        let tail = name.rsplit_once('.').map(|(_, t)| t);
        let mut candidates: Vec<&str> = vec![name];
        if let Some(tail) = tail {
            if !tail.is_empty() && !tail.eq_ignore_ascii_case(name) {
                candidates.push(tail);
            }
        }
        if let Some(arrays) = ctx.arrays {
            for candidate in &candidates {
                let lower = candidate.to_ascii_lowercase();
                let defs = arrays
                    .get(*candidate)
                    .or_else(|| arrays.get(lower.as_str()));
                if let Some(defs) = defs {
                    let mut known: Option<Scope> = None;
                    let mut conflict = false;
                    for d in defs.value() {
                        if d.element_scope == Scope::Unknown {
                            continue;
                        }
                        match known {
                            None => known = Some(d.element_scope),
                            Some(prev) if prev != d.element_scope => conflict = true,
                            _ => {}
                        }
                    }
                    if conflict {
                        return Scope::Unknown;
                    }
                    if let Some(s) = known {
                        return s;
                    }
                }
            }
        }
        for candidate in &candidates {
            if let Some(s) = crate::data::hoi4_data::builtin_array_element_scope(candidate) {
                return s;
            }
        }
        Scope::Unknown
    }

    /// Unified scope resolution for any block key.
    ///
    /// Returns `(scope, is_transparent)` — the scope to push and whether
    /// it should be transparent (passes THIS/ROOT/PREV through).
    ///
    /// Resolution order:
    /// 1. Transparent block (AND, OR, NOT, limit, if) → inherit current scope
    /// 2. V2 pushes_scope → explicit scope from trigger/effect data
    /// 3. Event target → scope saved by `save_event_target`
    ///    3b. `var:` / `temp_var:` scope block → inferred variable value scope
    /// 4. Chain target from current scope (e.g. State → owner → Country)
    /// 5. Ace file `effect` block → Country scope (ace modifiers are Country-scoped)
    /// 6. Modifier application blocks (`modifier`, `modifiers`, `*_modifier(s)`,
    ///    `research_bonus`, `equipment_bonus`) → ModifierBag
    /// 7. Legacy fallback:
    ///    a. Meta-scope (THIS/ROOT/PREV/FROM)
    ///    b. Achievement-aware resolution via `resolve_key_scope`
    ///    c. Character token lookup
    ///    d. Numeric state IDs (outside `random_list`)
    ///    e. State-targeted FROM override
    ///
    /// NOTE: Idea promotion (Unknown keys at depth 2-3 inside Idea scope)
    /// is NOT handled here — callers that need it (the validation walker)
    /// apply it after this call using `is_idea_structure_key` from the
    /// rules module.
    ///
    /// Scope-changing array loops need their block body to read the `array =`
    /// argument; callers that have it use [`Self::resolve_block_entry_scope`].
    pub fn resolve_entry_scope(&self, key: &str, ctx: &ScopeCtx) -> (Scope, bool) {
        // `limit` blocks whose THIS is a Country even though the effect is
        // State-scoped. Must run before the transparent-block check: `limit`
        // is transparent.
        if key.eq_ignore_ascii_case("limit") {
            // `teleport_armies`'s `limit` is checked for the owner of the
            // armies (a country), not in the State scope that calls the
            // effect; PREV inside it is the calling state. Official docs:
            // "trigger will be checked for owner of armies and will only
            // teleport if true ... the owner of the army and prev is the scope
            // that calls teleport_armies".
            if ctx
                .parent_key
                .is_some_and(|p| p.eq_ignore_ascii_case("teleport_armies"))
            {
                return (Scope::Country, false);
            }
            // `set_state_province_controller`'s `limit` is checked for the old
            // controller of each province (a country), not in the State scope
            // that calls the effect. Official docs: "will be checked old
            // controller of each province. will only update controller if
            // true"; the documented example uses country triggers (`tag`,
            // `is_in_faction_with`).
            if ctx
                .parent_key
                .is_some_and(|p| p.eq_ignore_ascii_case("set_state_province_controller"))
            {
                return (Scope::Country, false);
            }
        }

        // 1. Transparent block (AND, OR, NOT, limit, if)
        if crate::data::hoi4_data::is_transparent_block(key)
            || matches!(key.to_ascii_uppercase().as_str(), "AND" | "OR" | "NOT")
        {
            return (self.current(), true);
        }

        // 1a. Character definition blocks. Inside a character body the engine
        // evaluates `allowed` / `available` / `visible` with the character as
        // THIS, but vanilla mixes country triggers (`original_tag`,
        // `has_completed_focus`) with character triggers (`has_character_flag`,
        // `is_country_leader`) in the same block — including `visible`, which
        // the V2 data otherwise pushes to Country as a technology-folder block.
        // Neither scope is right, so validation is skipped for the subtree.
        if self.current() == Scope::Character {
            let lower = key.to_ascii_lowercase();
            if matches!(lower.as_str(), "allowed" | "available" | "visible") {
                // `common/abilities/*.txt` is the one place where `allowed` is a
                // pure Character trigger block (`OWNER = { ... }` inside it
                // resolves as Character) — keep validating it there.
                if ctx.uri.contains("/common/abilities/") {
                    return (Scope::Character, false);
                }
                return (Scope::CharacterCondition, true);
            }
            // `on_add` / `on_remove` on an advisor or leader body run with THIS =
            // the character (vanilla sets character flags there); `ROOT` inside
            // them resolves to the owning country.
            if matches!(lower.as_str(), "on_add" | "on_remove") {
                return (Scope::Character, false);
            }
        }

        // 1b. Leader-trait condition blocks. A trait's `allowed` / `available` /
        // `visible` inside `leader_traits` or `unit_leader_traits` is a gate on
        // the leader who would receive the trait, not on a country: vanilla
        // writes `has_trait` there (`substance_addict` gates on
        // `substance_abuser`), which only exists in Character and Unit scope.
        // As with a character body, country and character triggers mix in these
        // blocks, so neither scope is right and validation is skipped.
        if matches!(
            key.to_ascii_lowercase().as_str(),
            "allowed" | "available" | "visible"
        ) && (ctx.uri.contains("/common/country_leader/")
            || ctx.uri.contains("/common/unit_leader/"))
        {
            return (Scope::CharacterCondition, true);
        }

        // 1a'. Hook blocks evaluated on the owning country everywhere else —
        // idea and decision `on_add` / `on_remove` apply to the country.
        if matches!(key.to_ascii_lowercase().as_str(), "on_add" | "on_remove") {
            return (Scope::Country, false);
        }

        // 1b. On-actions: `on_actions` wrapper and per-action `on_*` blocks
        // (only in common/on_actions/*.txt). This runs before V2/chain lookups
        // so each on_action gets its documented runtime scope (Country / State /
        // Character / Unit / Global) instead of falling back to Global/Unknown.
        //
        // Guard: only direct children of the `on_actions` container push an
        // on_action scope. Without this, any nested `on_` key (e.g. inside an
        // effect block) would be mis-scoped.
        if ctx.uri.contains("/common/on_actions/") {
            if key.eq_ignore_ascii_case("on_actions") {
                // File's initial scope already IS `OnActions` (see
                // `initial_scope_for_uri`). The literal `on_actions = { }`
                // wrapper would otherwise push a duplicate `OnActions` on top
                // of it (`On Actions > On Actions`). Make it a no-op so the
                // stack stays `On Actions > <on_*>` instead of
                // `Global > On Actions > <on_*>` / `On Actions > On Actions`.
                if self.current() == Scope::OnActions {
                    return (Scope::Unknown, false);
                }
                return (Scope::OnActions, false);
            }
            if self.current() == Scope::OnActions {
                if let Some(s) = Scope::on_action_scope(key) {
                    return (s, false);
                }
            }
        }

        let lk = key.to_ascii_lowercase();

        // 1c. Event definition blocks (`events/*.txt`). The file's initial
        // scope stays Global — correct, because `namespace = ...` and
        // `add_namespace = ...` are file-level declarations. Each event
        // definition then runs in its own scope: country events on a country,
        // state events on a state, leader events on the leader. Without this
        // the whole body (`trigger`, `immediate`, `option`) validated at Global
        // and every country trigger inside it was a false positive.
        //
        // Gated on `/events/` AND file-root depth: the same keys are ALSO
        // invocation effects inside event bodies (`option = { country_event =
        // { id = ... } }`, `character_block = { unit_leader_event = ... }`).
        // Pushing the definition scope for an invocation overwrote its parent
        // scope, so a `unit_leader_event = { id = ... }` inside a character
        // token block was checked at Country while the block's Character
        // scope sat directly underneath it on the stack. A definition sits at
        // depth 1 (the file marker); invocations are always nested deeper.
        if ctx.uri.contains("/events/") && self.len() == 1 {
            match lk.as_str() {
                "country_event" | "news_event" => return (Scope::Country, false),
                "state_event" => return (Scope::State, false),
                // Leader/operative events are SHOWN to the leader's owner:
                // vanilla puts country effects (`activate_mission`,
                // `puppet`, `add_political_power`) straight in their options,
                // with the leader as FROM. The body is country scope.
                "unit_leader_event" | "operative_leader_event" => return (Scope::Country, false),
                _ => {}
            }
        }

        // 1d. Modifier-container / data definition blocks whose bodies are flat
        // bags of properties or modifiers, not trigger/effect evaluation scopes.
        // `leader_traits`, dynamic/static modifiers, terrain categories, state
        // categories, building definitions, intelligence agency upgrades and
        // character-generation data all hold keys that collide with triggers
        // (e.g. `hardness`, `naval_mine_hit_chance`, `local_building_slots`,
        // `attack_skill_level`, `civilian_factory_use`). Treating their top-level
        // definition blocks as ModifierBag skips HOM004 while nested evaluation
        // blocks with their own structural scope are still pushed by later arms.
        if lk == "leader_traits" || lk == "unit_leader_traits" {
            return (Scope::ModifierBag, true);
        }
        if self.current() == Scope::Global
            && (ctx.uri.contains("/common/dynamic_modifiers/")
                || ctx.uri.contains("/common/modifiers/")
                || ctx.uri.contains("/common/terrain/")
                || ctx.uri.contains("/common/state_category/")
                || ctx.uri.contains("/common/buildings/")
                || ctx.uri.contains("/common/intelligence_agency_upgrades/")
                || ctx.uri.contains("/common/generation/")
                || ctx.uri.contains("/common/country_leader/")
                || ctx.uri.contains("/common/unit_leader/")
                || ctx.uri.contains("/common/opinion_modifiers/"))
        {
            return (Scope::ModifierBag, true);
        }

        // 1c'. Technology definitions run in Country scope. The file marker is
        // `Technologies`, whose runtime root is Country, so the body already
        // validated as Country; pushing the scope makes `current()` honest and
        // lets a per-block rule tell a technology definition from a block
        // inside one. Several technology ids are also sub-unit ids
        // (`camelry`, `elephantry`), so without the distinction a rule keyed on
        // the sub-unit registry cannot tell `camelry = { research_cost = 1 }`
        // from `camelry = { hardness = 1.0 }`.
        if self.current() == Scope::Technologies && !key.eq_ignore_ascii_case("technologies") {
            return (Scope::Country, false);
        }

        // 1e. Technology sub-unit blocks. A technology keys a block by the
        // sub-unit it improves (`motorized = { hardness = 1.0 }`, vanilla
        // `common/technologies/infantry.txt:2347`) and the entries inside are
        // unit stats. The tech body itself is Country, so without this the
        // stats validate in Country scope and `hardness` (Unit-only) is
        // reported. Keyed on the sub-unit registry rather than a hardcoded
        // list, so sub-units a mod defines work the same way.
        if matches!(self.current(), Scope::Technologies | Scope::Country)
            && ctx.uri.contains("/common/technologies/")
            && ctx.is_sub_unit(key)
        {
            return (Scope::Unit, false);
        }

        // 1f. Dynamic modifier conditions are polymorphic. `enable` and
        // `remove_trigger` inside `common/dynamic_modifiers/*.txt` run in the
        // scope the modifier was added to, and the definition does not say which
        // that is: vanilla writes bare country triggers in one file
        // (`has_civil_war = yes`, `is_subject = yes`) and bare state triggers in
        // another (`compliance > 60`, `is_core_of = controller`,
        // SEA_dynamic_modifiers.txt:1316), with the file's own comment "ROOT
        // refers to the state on which the modifier is added" marking the
        // state-attached case. Where `add_dynamic_modifier` ran decides it, so
        // both the block and ROOT inside it resolve to Polymorphic and go
        // unchecked rather than being guessed.
        if ctx.uri.contains("/common/dynamic_modifiers/") {
            if key.eq_ignore_ascii_case("enable")
                || key.eq_ignore_ascii_case("remove_trigger")
                || key.eq_ignore_ascii_case("ROOT")
            {
                return (Scope::Polymorphic, false);
            }
        }

        // 1d'. `complete_tooltip` is display-only: its entries are effect names the
        // engine renders into the focus tooltip, never executed. Validating them
        // as script flagged state-scoped effects listed for display, e.g.
        // `add_extra_state_shared_building_slots` in vanilla
        // `common/national_focus/generic.txt:639`. Cost of the bag: scope is no
        // longer checked inside the 409 tooltip blocks vanilla ships, which is
        // the correct trade — a tooltip entry has no scope to be wrong in.
        //
        // Leader-role bodies (`add_corps_commander_role = { character = X skill = 1 }`)
        // are NOT bagged here. They are parameter bags too, but the parameter
        // table already models them, and bagging the whole body would stop
        // validating the nested blocks inside it (`country_leader = { ideology
        // traits }`, `advisor = { slot idea }`). Declaring the role's parameters
        // in `hoi4_data.json` silences the stat keys while leaving the body a
        // normal Country block.
        if lk == "complete_tooltip" {
            return (Scope::ModifierBag, true);
        }

        // 1e. Structural blocks whose body scope the engine defines but the
        // data tables do not push.
        match lk.as_str() {
            // Unit-leader trait gate: `unit_trigger = { division_has_majority_template = ... }`
            // is a division trigger block, so `owner = { ... }` inside it chains
            // to Country the normal way.
            "unit_trigger" => return (Scope::Unit, false),
            // A trait's XP-gain gate is a DIVISION trigger block: vanilla
            // gates it on `temperature`, `has_combat_modifier`,
            // `is_fighting_in_terrain`, `fastest_unit`. (The `gain_xp = 10`
            // effect is a scalar and never reaches this arm.)
            "gain_xp" if ctx.uri.contains("/common/unit_leader/") => return (Scope::Unit, false),
            // Special-project scientist blocks evaluate on the scientist.
            "scientist_effects" | "scientist_trigger" => return (Scope::Character, false),
            // Operation target selection runs on the candidate state.
            "selection_target_state" => return (Scope::State, false),
            // Balance-of-power activation hooks run for the country holding it.
            "on_activate" | "on_deactivate" => return (Scope::Country, false),
            _ => {}
        }

        // 1f. Raid outcome blocks. `success = { base = 0.75 experience = {
        // weight = 0.25 } resistance = { ... } }` is a probability/weight bag,
        // not a trigger body — its entries are weights per outcome axis. The
        // effect blocks nested inside it do evaluate, on the victim/raider
        // country respectively.
        if ctx.uri.contains("/common/raids/") {
            match lk.as_str() {
                "success" | "failure" => return (Scope::ModifierBag, true),
                "victim_effects" | "raider_effects" => return (Scope::Country, false),
                _ => {}
            }
        }

        // 1f'. Resistance activities (`common/resistance_activity/`): the
        // activity is evaluated per state, so `available`, `weight`, `effect`
        // and `state_modifier` run in State scope (vanilla checks
        // `non_damaged_building_level` in `available`, applies state damage in
        // `effect`).
        if ctx.uri.contains("/common/resistance_activity/") {
            match lk.as_str() {
                "available" | "weight" | "effect" | "state_modifier" => {
                    return (Scope::State, false);
                }
                _ => {}
            }
        }

        // 1f''. Special projects: `facility_state_effects` runs in the state
        // hosting the facility (vanilla does `set_building_level` there), while
        // `country_effects` / `enable_equipment_modules` run on the owning
        // country.
        if ctx.uri.contains("/common/special_projects/") {
            match lk.as_str() {
                "facility_state_effects" => return (Scope::State, false),
                "country_effects" | "enable_equipment_modules" => return (Scope::Country, false),
                _ => {}
            }
        }

        // 1g. Collection definitions (`common/collections/`). `limit` and
        // `operators` run once per ELEMENT of the collection, and the element
        // scope is decided by the collection's `input` (`game:all_states` →
        // State, `game:all_countries` → Country, `game:all_controlled_states`
        // → State, …). That is not statically resolvable from the block alone,
        // so no scope is claimed here rather than guessing Country and
        // flagging every state trigger.
        if ctx.uri.contains("/common/collections/")
            && matches!(lk.as_str(), "limit" | "operators" | "input")
        {
            return (Scope::ModifierBag, true);
        }

        // 1h. Combat tactics (`common/combat_tactics.txt`). The file starts in
        // Combatant scope (combined Country+Unit). Tactic definition bodies and
        // their `trigger`/`active` evaluation stay in that combined scope so
        // both country and unit conditions are valid; modifier/stat leaves like
        // `attacker`, `defender`, `base` are numeric/property bags and are not
        // scope-checked as triggers when used as assignments, but as blocks they
        // can hold modifier math — treat `base` as a modifier bag.
        if ctx.uri.contains("/common/combat_tactics") {
            if lk == "base" {
                return (Scope::ModifierBag, true);
            }
            if lk == "phases" {
                return (Scope::ModifierBag, true);
            }
        }

        // 1i. Unit and equipment definitions (`common/units/`). Stat/property
        // bodies: `equipments` children are equipment archetypes/variants, and
        // `sub_units` children are unit type definitions — both are flat bags of
        // stats/modifiers, not trigger bodies. Treat their definition blocks as
        // ModifierBag. The `sub_units` / `equipments` wrappers themselves are
        // transparent containers (inherit file scope).
        if ctx.uri.contains("/common/units/") {
            if matches!(lk.as_str(), "equipments" | "sub_units") {
                return (self.current(), true);
            }
            // Equipment definitions live under `equipments = { <def> = { ... } }`.
            // Sub-unit definitions live under `sub_units = { <def> = { ... } }`.
            // At those positions the current scope is the file's Global (wrapper
            // was transparent); treat definition bodies as property bags.
            if self.current() == Scope::Global {
                return (Scope::ModifierBag, true);
            }
        }

        // 1j. State-targeted decisions: `target_trigger` / `target_root_trigger`
        // evaluate their conditions against the target state, while the rest of
        // the decision body (`available`, `visible`, `complete_effect`, etc.)
        // evaluates on the country. Only when the enclosing decision declares
        // `state_target` (ctx.state_targeted).
        if ctx.uri.contains("/common/decisions/") && ctx.state_targeted {
            match lk.as_str() {
                // `highlight_state_targets` holds state ids; the trigger blocks around
                // it are NOT state-scoped. Vanilla writes `target_trigger` with ROOT =
                // the acting country and FROM = the candidate state, so country
                // triggers (`owns_state = FROM`, `has_completed_focus`,
                // `original_tag`) are legal there and pushing State makes them lie.
                // Same for `target_root_trigger`, which runs on the country outright.
                "highlight_state_targets" => return (Scope::State, false),
                "targeted_modifier" => return (Scope::ModifierBag, true),
                _ => {}
            }
        }

        // 1k. AI strategy / focus / plan data: `states` is a numeric state-id
        // list; `research`, `ai_national_focuses`, `ideas`, `traits` and
        // `equipment_variant` blocks are property/weight bags (e.g. `armor` in
        // `research = { armor = 25.0 }` is a tech-category weight, not the
        // Unit-scope trigger). `area` in ai_strategy entries names a strategic
        // area, colliding with the State-scope trigger of the same name — do
        // not push a scope for it.
        if ctx.uri.contains("/common/ai_strategy/")
            || ctx.uri.contains("/common/ai_strategy_plans/")
            || ctx.uri.contains("/common/ai_focuses/")
        {
            match lk.as_str() {
                "states" => return (self.current(), true),
                "research"
                | "ai_national_focuses"
                | "ideas"
                | "traits"
                | "equipment_variant"
                | "allowed" => {
                    // 'allowed' here is a simple condition bag in some plan files,
                    // but keeping it as transparent/current is fine; treat heavy
                    // property bags as ModifierBag to silence trigger-name collisions.
                }
                _ => {}
            }
            if matches!(
                lk.as_str(),
                "research" | "ai_national_focuses" | "ideas" | "traits" | "equipment_variant"
            ) {
                return (Scope::ModifierBag, true);
            }
        }

        // 2. V2: Known trigger/effect with explicit scope push
        if let Some(pushed) = crate::data::hoi4_data::lookup_pushes_scope(key) {
            return (pushed, false);
        }

        // 3. V2: Saved event target
        if let Some(event_targets) = ctx.event_targets {
            let lower_key = key.to_ascii_lowercase();
            let result = event_targets
                .get(&*lower_key)
                .or_else(|| event_targets.get(key));
            if let Some(scope) = result
                .and_then(|targets| targets.value().first().map(|t| t.scope))
                .filter(|s| *s != Scope::Unknown)
            {
                return (scope, false);
            }
        }

        // 3b. `var:` / `temp_var:` scope block → inferred variable value scope.
        //
        // The engine runs `var:my_var = { ... }` in whatever scope object the
        // variable currently holds. Statically we only know what the scanner
        // inferred from `set_variable` RHS values (TAG-anchored → Country;
        // anything else → Unknown). A known non-Unknown scope is pushed;
        // unknown vars fall through to the legacy path below (→ Unknown),
        // preserving the old safe behaviour (HOM004 skips Unknown scopes).
        //
        // The remainder after the prefix is the variable name as tracked by
        // the scanner, including scope-qualified forms (`var:ETH.host_nation`
        // ↔ `set_variable = { ETH.host_nation = ROOT }`). `temp_var:` is
        // checked first. Keys may be non-ASCII, so the prefix is matched on
        // bytes — see `strip_var_prefix`.
        let var_name = crate::data::hoi4_data::strip_var_prefix(key);
        if let Some(var_name) = var_name {
            // Case-insensitive prefix, case-preserving name: `VAR:X` and
            // `var:X` address the same variable. The scanner stores raw-case
            // keys, so try the raw name first, then its lowercase form (which
            // matches when the definition was written lowercase).
            if !var_name.is_empty() {
                if let Some(variables) = ctx.variables {
                    let scope = variables
                        .get(var_name)
                        .or_else(|| variables.get(&*var_name.to_ascii_lowercase()))
                        .and_then(|defs| {
                            defs.value().iter().find_map(|d| {
                                if d.scope != Scope::Unknown {
                                    Some(d.scope)
                                } else {
                                    None
                                }
                            })
                        });
                    if let Some(s) = scope {
                        return (s, false);
                    }
                }
            }
        }

        // 4. Chain target from current scope (e.g. State -> owner -> Country)
        if let Some(chain_target) =
            crate::data::hoi4_data::lookup_chain_target(&self.current(), key)
        {
            return (chain_target.scope, false);
        }

        // 5. Ace file: `effect` block contains Country-scope modifiers
        if key == "effect" && ctx.uri.contains("/common/aces/") {
            return (Scope::Country, false);
        }

        // 5b. Strategic region weather blocks are property bags: temperature,
        // no_phenomenon, rain_light, ... are not triggers/effects and must not
        // be checked against the enclosing Strategic Region scope.
        let lower_key = key.to_ascii_lowercase();
        if (lower_key == "weather" || lower_key == "period")
            && ctx.uri.contains("/map/strategicregions/")
        {
            return (Scope::ModifierBag, true);
        }

        // 6. Modifier application blocks → ModifierBag (validation skipped).
        // Covers the plural/plural-suffixed forms (`modifiers`, `unit_modifiers`),
        // the singular containers used by ideas and characters — `modifier`,
        // `targeted_modifier`, `research_bonus` — the idea `rule` block and the
        // ideology `rules` block, whose entries are declarative permissions
        // (`can_guarantee_other_ideologies`) rather than scoped triggers.
        // `rules` is narrowed to ideology files (`is_ideology_uri`) so any
        // unrelated `rules` block elsewhere keeps ordinary scope checking.
        // Their entries are modifier keys and equipment/research categories, not
        // triggers: validating `armor = 0.15` as a trigger against the enclosing
        // Idea scope is a category error (modifiers have no runtime scope).
        //
        // The equipment-bonus containers are the same job. `equipment_bonus`
        // (ideas) is identified by its key; its special-project and focus
        // twin wraps the identical body one block deeper —
        // `add_equipment_bonus = { name = … bonus = { <group> = { <stat> } } }`
        // — and is identified through its parent, because `bonus` alone is a
        // generic key. Both are keyed by equipment groups (archetypes plus
        // mod-defined unit types, an open namespace) whose bodies hold
        // equipment stats, so `armor` and `hardness` collide with Unit-scope
        // trigger names at BOTH levels and must not be checked here.
        if lower_key == "modifiers"
            || lower_key == "modifier"
            || lower_key.ends_with("_modifiers")
            || lower_key.ends_with("_modifier")
            || lower_key == "research_bonus"
            || crate::data::hoi4_data::is_equipment_bonus_container_keys(key, ctx.parent_key)
            || lower_key == "rule"
            || (lower_key == "rules" && crate::data::ideology_schema::is_ideology_uri(ctx.uri))
        {
            return (Scope::ModifierBag, true);
        }

        // 7. Legacy fallback
        let mut s = self
            .resolve_meta_scope(key)
            .unwrap_or_else(|| resolve_key_scope(key, ctx.achievements));

        // 7a'. Peace conference actions evaluate FROM.FROM.FROM as the target
        // state (FROM=negotiator, FROM.FROM=loser, FROM.FROM.FROM=state).
        if ctx.uri.contains("/common/peace_conference/")
            && key.eq_ignore_ascii_case("FROM.FROM.FROM")
        {
            s = Scope::State;
        }

        // 7a''. Operation outcome blocks run with ROOT = origin country,
        // FROM = target country and FROM.FROM = the selected state when the
        // operation declares a `selection_target` (common/operations/_documentation.md,
        // and cwtools' `replace_scope` for outcome_potential/outcome_execute/
        // outcome_extra_execute). Without this, `FROM.FROM = { ... }` resolves
        // to Country and State-only effects report HOM004 — 11 hits in vanilla
        // 00_operations.txt. Every vanilla FROM.FROM use sits in an operation
        // that declares `selection_target`.
        if ctx.uri.contains("/common/operations/") && key.eq_ignore_ascii_case("FROM.FROM") {
            s = Scope::State;
        }

        // 7c. Known character tokens -> Character scope
        //
        // Not inside a trait definition file, and not inside a property bag. A
        // trait id and a character id live in separate engine namespaces and may
        // legally be the same string (`SPF_Colonial_administration` is both a
        // character and a country-leader trait in Hearts of Minecraft). Resolving
        // the trait key through the character index pushed Character onto the
        // trait body, so every country modifier inside it was reported as
        // out-of-scope. `common/country_leader` and `common/unit_leader` hold
        // only trait definitions — a bare token there is never a character
        // reference — and inside a ModifierBag a bare name is a property, not a
        // scope.
        let in_trait_file =
            ctx.uri.contains("/common/country_leader/") || ctx.uri.contains("/common/unit_leader/");
        if s == Scope::Unknown && !in_trait_file && self.current() != Scope::ModifierBag {
            if let Some(characters) = ctx.characters {
                if characters.contains_key(key) {
                    s = Scope::Character;
                }
            }
        }

        // 7d. Numeric keys (state IDs) -> State scope (outside random_list)
        if s == Scope::Unknown
            && !ctx.in_random_list
            && !key.is_empty()
            && key.as_bytes().iter().all(|b| b.is_ascii_digit())
        {
            // Data-only definition files and unit/equipment definition trees:
            // numeric entries are IDs/slots/levels, not state scopes.
            if ctx.uri.contains("/common/profile_pictures/")
                || ctx.uri.contains("/common/profile_backgrounds/")
                || ctx.uri.contains("/common/units/")
            {
                s = Scope::ModifierBag;
            } else {
                s = Scope::State;
            }
        }

        // 7e. State-targeted decisions: FROM -> State
        if s == Scope::Country && ctx.state_targeted && key.eq_ignore_ascii_case("FROM") {
            s = Scope::State;
        }

        (s, false)
    }
}

#[cfg(test)]
mod tests {
    use super::Scope;

    #[test]
    fn test_pick_inferred_scope_uses_innermost() {
        // The stack is ordered outermost -> innermost; the last concrete scope
        // is the one the cursor runs in.
        assert_eq!(
            Scope::pick_inferred_scope(&[Scope::Country, Scope::State, Scope::Character]),
            Scope::Character
        );
        assert_eq!(
            Scope::pick_inferred_scope(&[Scope::Country, Scope::State]),
            Scope::State
        );
        // An outer scope must not win by tier rank when a less-narrow scope is
        // pushed on top of it (any_other_country inside a state block).
        assert_eq!(
            Scope::pick_inferred_scope(&[Scope::State, Scope::Country]),
            Scope::Country
        );
        // Transparent scopes are skipped.
        assert_eq!(
            Scope::pick_inferred_scope(&[Scope::Country, Scope::ModifierBag, Scope::Unknown]),
            Scope::Country
        );
        // Empty or fully transparent stacks fall back to Global.
        assert_eq!(Scope::pick_inferred_scope(&[]), Scope::Global);
        assert_eq!(
            Scope::pick_inferred_scope(&[Scope::ModifierBag, Scope::Unknown]),
            Scope::Global
        );
    }
    #[test]
    fn file_scope_rule_table_parity() {
        use super::{FILE_SCOPE_RULES, Scope, initial_scope_for_uri};
        let expected: &[(&[&str], &[&str], Scope)] = &[
            (&["/common/abilities/"], &[], Scope::Character),
            (&["/common/characters/"], &[], Scope::Country),
            (
                &["/history/countries/", "/common/decisions/"],
                &[],
                Scope::Country,
            ),
            (
                &["/common/combat_tactics/"],
                &["/common/combat_tactics.txt"],
                Scope::Combatant,
            ),
            (
                &["/common/profile_pictures/", "/common/profile_backgrounds/"],
                &[],
                Scope::ModifierBag,
            ),
            (&["/common/aces/"], &[], Scope::Ace),
            (&["/common/units/"], &[], Scope::Global),
            (&["/common/technology_tags/"], &[], Scope::TechnologyTags),
            (&["/common/technologies/"], &[], Scope::Technologies),
            (
                &[
                    "/common/ai_faction_theaters/",
                    "/common/ai_focuses/",
                    "/common/ai_navy/taskforce/",
                    "/common/ai_equipment/",
                    "/common/ai_strategy/",
                    "/common/ai_strategy_plans/",
                    "/common/ai_templates/",
                ],
                &[],
                Scope::Country,
            ),
            (&["/common/on_actions/"], &[], Scope::OnActions),
            (&["/common/scripted_effects/"], &[], Scope::ScriptedEffect),
            (&["/common/scripted_triggers/"], &[], Scope::ScriptedTrigger),
            (&["/history/units/"], &[], Scope::Country),
            (
                &["/common/scripted_localisation/"],
                &[],
                Scope::ScriptedLocalisation,
            ),
            (
                &[
                    "/common/autonomous_states/",
                    "/common/bop/",
                    "/common/factions/",
                    "/common/doctrines/",
                    "/common/military_industrial_organization/",
                    "/common/special_projects/",
                    "/common/raids/",
                    "/common/operations/",
                    "/common/intelligence_agencies/",
                    "/common/technology_sharing/",
                    "/common/collections/",
                    "/common/focus_inlay_windows/",
                    "/common/operation_phases/",
                    "/common/wargoals/",
                    "/common/resistance_activity/",
                ],
                &[],
                Scope::Country,
            ),
        ];
        assert_eq!(FILE_SCOPE_RULES.len(), expected.len());
        for (i, (dirs, suffixes, scope)) in expected.iter().enumerate() {
            assert_eq!(FILE_SCOPE_RULES[i].dirs, *dirs, "row {i} dirs");
            assert_eq!(FILE_SCOPE_RULES[i].suffixes, *suffixes, "row {i} suffixes");
            assert_eq!(FILE_SCOPE_RULES[i].scope, *scope, "row {i} scope");
        }
        for (dirs, suffixes, scope) in expected {
            for dir in dirs.iter() {
                assert_eq!(
                    initial_scope_for_uri(&format!("/mod{dir}00_probe.txt")),
                    *scope,
                    "{dir}"
                );
            }
            for suffix in suffixes.iter() {
                assert_eq!(
                    initial_scope_for_uri(&format!("/mod{suffix}")),
                    *scope,
                    "{suffix}"
                );
            }
        }
        assert_eq!(
            initial_scope_for_uri("file:///mod/common/units/equipment/00_equipment.txt"),
            Scope::Global
        );
        assert_eq!(
            initial_scope_for_uri("file:///mod/common/ideas/00_ideas.txt"),
            Scope::Global
        );
        assert_eq!(
            initial_scope_for_uri("file:///mod/events/00_events.txt"),
            Scope::Global
        );
    }
}

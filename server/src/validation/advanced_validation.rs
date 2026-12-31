use crate::parser::ast;

/// Diagnostic codes for advanced validation
pub const PARSE_ERROR: &str = "HOM001";
pub const UNKNOWN_SPRITE: &str = "HOM002a";
pub const UNKNOWN_COUNTRY_TAG: &str = "HOM002b";
pub const UNKNOWN_TRAIT: &str = "HOM002c";
pub const UNKNOWN_IDEOLOGY: &str = "HOM002d";
pub const UNKNOWN_ABILITY: &str = "HOM002e";
pub const UNKNOWN_SOUND_EFFECT: &str = "HOM002f";
pub const UNKNOWN_PROVINCE_ID: &str = "HOM002g";
#[allow(dead_code)]
pub const UNKNOWN_EFFECT: &str = "HOM003";
pub const SCOPE_MISMATCH: &str = "HOM004";
pub const MISSING_LOCALIZATION: &str = "HOM005";

pub const BUILDING_LEVEL_EXCEEDS_MAX: &str = "HOM1002";
pub const CHARACTER_SKILL_EXCEEDS_MAX: &str = "HOM1004";
/// A leader-role block was given a stat that belongs to a DIFFERENT role
/// (`planning_skill` on a naval commander). The engine reads role stats
/// positionally against that role's own schema, so a foreign stat is dropped
/// in silence and the leader arrives with the default. Lives in the
/// character/leader family next to [`CHARACTER_SKILL_EXCEEDS_MAX`].
pub const WRONG_LEADER_ROLE_SKILL: &str = "HOM1005";
pub const CHARACTER_SUBSKILL_EXCEEDS_PRACTICAL: &str = "HOM1006";
pub const CHARACTER_NEGATIVE_SKILL: &str = "HOM1007";
pub const VICTORY_POINT_PROVINCE_NOT_IN_STATE: &str = "HOM2001";
// ── Map/state cross-validation (HOM2002–HOM2009) ──
// Text-side port of the ANKA map editor's integrity checks that need no
// bitmap access (ideas clean-roomed, no code copied — ANKA ships no LICENSE
// file). All WARNING: none of these has yet been pinned against error.log,
// and the LSP's standing rule is false negatives over false positives.
/// Sea province listed in a state's `provinces`. Lakes are legal members
/// (118 in vanilla, e.g. IJsselmeer in Friesland) — only `sea` fires.
pub const SEA_PROVINCE_IN_STATE: &str = "HOM2002";
/// One province claimed by two `history/states` files (engine assigns it to
/// one; the other state's content silently breaks).
pub const PROVINCE_IN_TWO_STATES: &str = "HOM2003";
/// Same province listed twice in one state's `victory_points`.
pub const DUPLICATE_VICTORY_POINT: &str = "HOM2004";
/// Province-keyed building (`1234 = { naval_base = 1 }`) on a province that
/// is not a member of the state being validated.
pub const PROVINCE_BUILDING_OUTSIDE_STATE: &str = "HOM2005";
/// One province claimed by two `map/strategicregions` files.
pub const PROVINCE_IN_TWO_STRATEGIC_REGIONS: &str = "HOM2006";
/// `only_costal`-gated building (vanilla spelling, `only_coastal` accepted
/// too) placed on a non-coastal province.
pub const COASTAL_BUILDING_ON_INLAND: &str = "HOM2007";
/// State with an empty `provinces` list (usually a merge leftover).
pub const EMPTY_STATE: &str = "HOM2008";
/// State member province with no row in `map/definition.csv`.
pub const STATE_UNKNOWN_PROVINCE: &str = "HOM2009";
pub const ACHIEVEMENT_MISSING_LOCALIZATION: &str = "HOM3001";
pub const ABILITY_MISSING_LOCALIZATION: &str = "HOM3002";
pub const ABILITY_MISSING_REQUIRED_FIELD: &str = "HOM3003";
pub const ABILITY_MISSING_AI_LOGIC: &str = "HOM3004";
pub const UNKNOWN_UNIT_TYPE: &str = "HOM3005";
pub const UNIT_TYPE_CASE_MISMATCH: &str = "HOM3007";
pub const UNKNOWN_DIVISION_TEMPLATE: &str = "HOM3006";
pub const MISSING_EVENT_NAMESPACE: &str = "HOM3008";
pub const NON_INTEGER_EVENT_ID: &str = "HOM3009";
pub const EVENT_ID_TOO_LARGE: &str = "HOM3010";
pub const DUPLICATE_EVENT_ID: &str = "HOM3011";
pub const DUPLICATE_EVENT_NAMESPACE: &str = "HOM3012";

// ── Event option & structure validation (HOM3013–HOM3020) ──
pub const EVENT_MISSING_OPTION_NAME: &str = "HOM3013";
#[allow(dead_code)]
pub const TRIGGERED_ONLY_WITH_MTTH: &str = "HOM3014";
#[allow(dead_code)]
pub const NEWS_MAJOR_FIRE_ONCE: &str = "HOM3015";
pub const EVENT_MISSING_TITLE: &str = "HOM3016";
pub const EVENT_OPTION_MISSING_AI_CHANCE: &str = "HOM3017";
pub const EVENT_MISSING_TITLE_LOC: &str = "HOM3018";
pub const EVENT_MISSING_DESC_LOC: &str = "HOM3019";
pub const EVENT_PICTURE_SPRITE_NOT_FOUND: &str = "HOM3020";
pub const EVENTS_SUBDIRECTORY_FILE: &str = "HOM3021";
pub const BROKEN_EVENT_REFERENCE: &str = "HOM3022";
/// `ruling_party` inside `set_politics` names a sub-ideology or an unknown
/// token — the engine only accepts ideology groups there (democratic,
/// communism, fascism, neutrality, plus modded groups). WARNING, not ERROR:
/// engine-side severity is pending an empirical probe-mod verdict.
pub const INVALID_RULING_PARTY: &str = "HOM3023";

// ── Ideology definition validation (HOM3024–HOM3027) ──
/// Unknown key inside an ideology's `rules = { ... }` block.
pub const UNKNOWN_IDEOLOGY_RULE: &str = "HOM3024";
/// Unknown modifier key inside `modifiers = { }`, `faction_modifiers = { }`,
/// or a nested modifier block (`hidden_modifier = { ... }`).
pub const UNKNOWN_IDEOLOGY_MODIFIER: &str = "HOM3025";
/// Unknown key inside a sub-ideology block under `types = { ... }`.
pub const UNKNOWN_SUB_IDEOLOGY_KEY: &str = "HOM3026";
/// Non-boolean ideology rule value or non-numeric modifier value.
pub const INVALID_IDEOLOGY_VALUE: &str = "HOM3027";

// ── Intelligence operation validation (HOM3028–HOM3032) ──
/// Unknown key directly inside an operation definition or an operation phase entry.
pub const UNKNOWN_OPERATION_KEY: &str = "HOM3028";
/// Operation block missing one of the required keys (`days`, `operatives`, `network_strength`, `phases`).
pub const OPERATION_MISSING_REQUIRED_FIELD: &str = "HOM3029";
/// Wrong value shape, type or range for an operation key.
pub const INVALID_OPERATION_VALUE: &str = "HOM3030";
/// Phase id in an operation's `phases` block names no `common/operation_phases` definition.
pub const UNKNOWN_OPERATION_PHASE: &str = "HOM3031";
/// Token name in `awarded_tokens` / `required_tokens` names no `common/operation_tokens` definition.
pub const UNKNOWN_OPERATION_TOKEN: &str = "HOM3032";

// ── Modifier usage validation (HOM3033) ──
/// Modifier the engine rejects in a country modifier block. The 1.20.2.1
/// engine logs "Incorrect usage of `supply_factor` modifier (use
/// `supply_consumption_factor` instead)" during a full country-modifier
/// recalculation when the country modifier aggregate holds `supply_factor`
/// (modifier id 0x236). The check is on the aggregate, not the source, so
/// idea, decision, country leader trait and ideology modifier blocks are
/// flagged; state modifier pools never pass through the check.
pub const INCORRECT_MODIFIER_USAGE: &str = "HOM3033";

pub const PORTRAIT_UNKNOWN_GFX: &str = "HOM4001";
pub const UNKNOWN_COUNTRY_METADATA_GFX: &str = "HOM4002";
pub const IDEA_PICTURE_NOT_FOUND: &str = "HOM4003";
pub const IDEA_CASE_MISMATCH: &str = "HOM4004";
/// Country tag uses a reserved engine keyword (NOT/AND/TAG/OOB/LOG/NUM/RED).
/// Per wiki the engine still loads the tag but custom map modes break
/// (RED always 0), so severity is WARNING not ERROR. Appears at the
/// definition site in `common/country_tags`/`common/countries`/`history/countries`.
pub const RESERVED_COUNTRY_TAG: &str = "HOM4005";
/// Texture file referenced by a .gfx/.gui texturefile = does not exist.
pub const TEXTURE_FILE_NOT_FOUND: &str = "HOM4006";
// ── Country tag count heuristics (HOM4007–HOM4008) ──
// (Previously hardcoded to "HOM5001"/"HOM5002", which collide with
// UNKNOWN_STATE_CATEGORY / UNKNOWN_RESOURCE in rules/state_definitions.rs.)
/// No dynamic country tags defined — civil wars have no dynamic-tag pool.
pub const NO_DYNAMIC_COUNTRY_TAGS: &str = "HOM4007";
/// Few dynamic country tags relative to static tags.
pub const FEW_DYNAMIC_COUNTRY_TAGS: &str = "HOM4008";
pub const UNKNOWN_STATE_CATEGORY: &str = "HOM5001";
pub const UNKNOWN_RESOURCE: &str = "HOM5002";
pub const UNKNOWN_BUILDING: &str = "HOM5003";
pub const UNKNOWN_NAVAL_TERRAIN: &str = "HOM5004";
pub const UNKNOWN_PROVINCE_TERRAIN: &str = "HOM5005";

// ── Decision validation codes (HOM5006–HOM5009) ──
pub const UNDECLARED_DECISION_CATEGORY: &str = "HOM5006";
pub const CATEGORY_KEY_IN_DECISION: &str = "HOM5007";
pub const DECISION_MISSING_COMPLETE_EFFECT: &str = "HOM5008";
pub const DECISION_DUAL_COST: &str = "HOM5009";

// ── Focus validation (HOM5010–…) ──
/// Unknown focus search filter (`search_filters = { FOCUS_FILTER_TYPO }`).
/// The engine never errors on these — the filter silently fails to render in
/// the focus-tree search menu — so severity is WARNING. A non-base filter is
/// valid when a `GFX_<name>` sprite exists (that is how mods define filters).
pub const UNKNOWN_FOCUS_SEARCH_FILTER: &str = "HOM5010";
/// Focus `cost` (weeks) above the engine maximum (`131762457.66935`).
/// Beyond this the value integer-overflows. ERROR: the focus duration wraps
/// instead of extending. Empirically verified (user probe mod).
pub const FOCUS_COST_EXCEEDS_MAX: &str = "HOM5011";

// ── State definition names (HOM5020) ──
// HOM5012–HOM5019 are reserved for game-rule validation (see
// docs/superpowers/specs/2026-09-18-game-rules-design.md), so this one takes
// the next free number.
/// A state-definition name (state category, resource, building) differs in
/// case from its definition. The engine is case-insensitive for identifiers
/// (verified in-game: `HoM_coal = 1` in a state's resources block reads as
/// `hom_coal`), so the name still resolves — this is a HINT, not an unknown
/// WARNING. `data` carries the canonical spelling for the quick fix.
pub const STATE_DEFINITION_CASE_MISMATCH: &str = "HOM5020";

// ── Syntax validation (HOM6000–HOM6004) ──
/// Block implicitly closed at end-of-file (Clausewitz engine accepts this)
pub const IMPLICIT_EOF_CLOSE: &str = "HOM6000";

/// Extra closing brace `}` that doesn't match any open block — the engine
/// silently discards it, but it's worth flagging as INFO for cleanliness.
pub const STRAY_BRACE: &str = "HOM6001";

/// Section sign `§` in an unquoted script value — the engine either silently
/// corrupts the value to 0 or errors out depending on position. Check the
/// actual file content and consider replacing or quoting it.
/// Added because this was encountered in v1.18.3 `ship_hull_carrier.txt:708`.
pub const SECTION_SIGN_IN_VALUE: &str = "HOM6002";

/// Double assignment on one line (`key = value = value`) — a modder slip the
/// engine does NOT recover from (Clausewitz throws "Unexpected token: =").
/// We recover the AST (last value wins) so the file doesn't cascade, but still
/// surface a specific, descriptive ERROR so the modder knows to fix it.
pub const DOUBLE_ASSIGNMENT: &str = "HOM6003";

/// Leading-dot number (`.5`) — the engine REJECTS these (empirically:
/// `Malformed token: .5`). The parser keeps `.5` as a String (no cascade) but
/// surfaces a specific ERROR telling the modder to write `0.5`.
pub const MALFORMED_LEADING_DOT_NUMBER: &str = "HOM6004";

/// Localization file whose on-disk bytes do not start with EXACTLY ONE UTF-8
/// BOM — either none (the game may fail to load the file's strings) or two or
/// more (LLM-generated files routinely double/triple it; stray U+FEFFs corrupt
/// the language header). ERROR (not a warning): the failure is silent, the
/// cause invisible in editors (VS Code strips/hides BOM bytes), new modders
/// hit it constantly, and the fix is simply re-saving with encoding
/// "UTF-8 with BOM".
pub const LOC_BOM_ISSUE: &str = "HOM6005";

/// File name inside a checksummed directory (`common/`, `events/`,
/// `history/`, `map/` — the scope of the game's shipped `checksum_manifest.txt`)
/// that contains non-ASCII characters. The multiplayer checksum hashes file
/// names, and Windows and Linux encode non-ASCII names differently, so the
/// same mod yields different checksums per OS and cross-platform multiplayer
/// refuses to start (empirically verified in Hearts of Minecraft #154:
/// renaming files alone changed the checksum array). WARNING: the game loads
/// the files fine and single-player is unaffected — the breakage is MP-only.
pub const NON_ASCII_CHECKSUM_FILENAME: &str = "HOM6006";

/// An `on_actions` hook body that is not wrapped in `effect = { }` (or
/// `random_events = { }`). The engine rejects the bare effect with
/// `Unexpected token: <key>` and drops the WHOLE file, so no hook in it fires
/// while the game still loads. Measured on vanilla 1.20.2, 2026-12-14: an `if`
/// written directly under `on_daily` produced exactly that error.
pub const ON_ACTION_HOOK_NOT_WRAPPED: &str = "HOM6007";

/// `descriptor.mod` / launcher `.mod`: a key that is not one of the descriptor
/// keys the launcher reads (name, version, tags, picture, supported_version,
/// path, dependencies, replace_path, remote_file_id, archive, user_dir).
pub const DESCRIPTOR_UNKNOWN_KEY: &str = "HOM7001";

/// A mod descriptor missing `name` or `supported_version` (the launcher `.mod`
/// also needs `path` or `archive`).
pub const DESCRIPTOR_MISSING_REQUIRED_KEY: &str = "HOM7002";

/// `supported_version` that does not match `\d+\.\d+(\.\d+)*(\.\*)?`.
pub const INVALID_SUPPORTED_VERSION: &str = "HOM7003";

/// The same `replace_path` folder listed more than once in one descriptor
/// after normalising slashes.
pub const DUPLICATE_REPLACE_PATH: &str = "HOM7004";

/// A scalar descriptor key written twice in one file; the launcher reads one.
pub const DUPLICATE_DESCRIPTOR_KEY: &str = "HOM7005";

/// `replace_path` with an empty value or backslash separators.
pub const REPLACE_PATH_BAD_FORMAT: &str = "HOM7006";

/// A launcher `.mod` `path` should be a plain forward-slash path: the
/// launcher resolves it relative to the mod folder, and backslashes or
/// non-ASCII characters break on some platforms.
pub const DESCRIPTOR_PATH_BAD_FORMAT: &str = "HOM7007";

#[derive(Debug, Clone)]
/// Kept for public API compatibility; no longer directly constructed by validation rules.
#[allow(dead_code)]
pub struct ValidationDiagnostic {
    pub range: ast::Range,
    pub severity: ast::DiagnosticSeverity,
    pub message: String,
    pub code: String,
    #[allow(dead_code)]
    pub fix_suggestion: Option<String>,
    pub related_information: Vec<ast::DiagnosticRelatedInformation>,
    pub tags: Vec<ast::DiagnosticTag>,
}

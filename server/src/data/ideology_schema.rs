//! Static schema for `common/ideologies/*.txt` definition blocks.
//!
//! The engine accepts a closed set of boolean `rules` (documented in
//! `hoi4-wiki/scripting/ideology-modding.md` and identical in vanilla and
//! Hearts of Minecraft), a `types` block of named sub-ideologies, and
//! `modifiers` / `faction_modifiers` blocks whose entries come from the shared
//! modifier table. `hoi4_data.json`'s `definitions.ideology` documents the
//! group body; this module carries the validation allow-lists for the closed
//! child blocks (the data table is documentation, not a validation allow-list).

/// Boolean rule keys accepted inside an ideology's `rules = { ... }` block.
/// Descriptions are shown in completion documentation.
pub(crate) const IDEOLOGY_RULES: &[(&str, &str)] = &[
    (
        "can_create_collaboration_government",
        "Can create a collaboration government.",
    ),
    (
        "can_declare_war_on_same_ideology",
        "Can declare war on a country with the same ideology.",
    ),
    (
        "can_force_government",
        "Can change the defeated country's ideology in a peace deal (required).",
    ),
    (
        "can_send_volunteers",
        "Can send volunteer divisions to countries at war (required).",
    ),
    (
        "can_puppet",
        "Can puppet a country in a peace deal (required).",
    ),
    (
        "can_lower_tension",
        "Can lower world tension in a peace deal.",
    ),
    (
        "can_only_justify_war_on_threat_country",
        "Can only justify a wargoal on a country that generated world tension.",
    ),
    (
        "can_guarantee_other_ideologies",
        "Can guarantee countries with another ideology.",
    ),
];

/// Keys accepted inside a sub-ideology block under `types = { ... }`.
pub(crate) const SUB_IDEOLOGY_KEYS: &[(&str, &str)] = &[
    (
        "color",
        "Sub-ideology colour override as an RGB block; defaults to the ideology's colour.",
    ),
    (
        "can_be_randomly_selected",
        "Whether random leader generation may pick this sub-ideology.",
    ),
];

/// True for block-valued modifier containers inside an ideology's `modifiers`
/// block. `hidden_modifier = { ... }` is the vanilla form; any `*_modifier`
/// block is treated as a nested modifier bag so mod-defined wrappers do not
/// false-positive as unknown modifier names.
pub(crate) fn is_modifier_container_key(key: &str) -> bool {
    key.to_ascii_lowercase().ends_with("_modifier")
}

pub(crate) fn is_ideology_rule(key: &str) -> bool {
    IDEOLOGY_RULES
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case(key))
}

/// Description of a known ideology rule, matched case-insensitively.
pub(crate) fn ideology_rule_description(key: &str) -> Option<&'static str> {
    IDEOLOGY_RULES
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, d)| *d)
}

pub(crate) fn is_sub_ideology_key(key: &str) -> bool {
    SUB_IDEOLOGY_KEYS
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case(key))
}

/// True when a document URI points under `common/ideologies/`, accepting
/// either slash style and any letter case. Shared by the validation visitor,
/// the `rules` modifier-bag scope arm and completion so the three cannot
/// disagree about which files are ideology definitions.
pub(crate) fn is_ideology_uri(uri: &str) -> bool {
    uri.replace('\\', "/")
        .to_ascii_lowercase()
        .contains("/common/ideologies/")
}

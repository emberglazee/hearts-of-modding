use crate::data::interner::InternedStr;
use crate::data::scanner_data::ScannerData;
use crate::parser::ast;
use crate::parser::defines_parser;
use crate::parser::loc_parser;
use crate::parser::parser;
use crate::scanner::ability_scanner;
use crate::scanner::achievement_scanner;
use crate::scanner::adjacency_scanner;
use crate::scanner::ai_area_scanner;
use crate::scanner::ai_strategy_plan_scanner;
use crate::scanner::bop_scanner;
use crate::scanner::building_scanner;
use crate::scanner::character_scanner;
use crate::scanner::continent_scanner;
use crate::scanner::country_scanner;
use crate::scanner::event_namespace_scanner;
use crate::scanner::event_scanner;
use crate::scanner::focus_scanner;
use crate::scanner::idea_scanner;
use crate::scanner::ideology_scanner;
use crate::scanner::modifier_scanner;
use crate::scanner::music_scanner;
use crate::scanner::oob_scanner;
use crate::scanner::operation_phase_scanner;
use crate::scanner::operation_scanner;
use crate::scanner::operation_token_scanner;
use crate::scanner::portrait_scanner;
use crate::scanner::province_scanner;
use crate::scanner::resource_scanner;
use crate::scanner::scripted_loc_scanner;
use crate::scanner::scripted_scanner;
use crate::scanner::sound_scanner;
use crate::scanner::sprite_scanner;
use crate::scanner::state_category_scanner;
use crate::scanner::state_scanner;
use crate::scanner::strategic_region_scanner;
use crate::scanner::tag_alias_scanner;
use crate::scanner::technology_scanner;
use crate::scanner::technology_tags_scanner;
use crate::scanner::terrain_scanner;
use crate::scanner::trait_scanner;
use crate::scanner::unit_scanner;
use crate::scanner::variable_scanner;
use crate::standard_scanners;
use once_cell::sync::Lazy;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Determine whether a stored scanner path matches a target absolute path.
/// Stored paths may be relative (`./events/x.txt`) or absolute.
///
/// Both sides are compared in forward-slash form: the full scan stores raw
/// `PathBuf` strings (backslashes on Windows) while incremental updates derive
/// paths from `Uri::to_file_path()` (FORWARD slashes on Windows). Without the
/// normalization, `retain_path!`/`remove_path!` could never match a re-scanned
/// file's own layers on Windows — every edit stacked a duplicate layer and
/// saved loc files re-flagged every key as duplicated.
pub(crate) fn path_matches(stored: &str, target: &str) -> bool {
    let stored = stored.replace('\\', "/");
    let target = target.replace('\\', "/");
    if stored == target {
        return true;
    }
    let normalized = stored.strip_prefix("./").unwrap_or(&stored);
    normalized == target || target.ends_with(normalized)
}

/// Reverse file-index key for a path: forward slashes on every platform, so
/// full-scan stored paths (backslashes on Windows) and incremental
/// `to_file_path()` paths (forward slashes on Windows) share one index entry.
/// All `*_file_index` keys must go through this (or [`normalize_path_str`]).
pub(crate) fn index_key(s: &str) -> InternedStr {
    InternedStr::from(normalize_path_str(s))
}

/// Forward-slash-normalized copy of a path (see [`index_key`]).
pub(crate) fn normalize_path_str(s: &str) -> String {
    s.replace('\\', "/")
}

/// Priority-ordered workspace roots (lowest priority first — game path, then
/// dependency mods, then the workspace root), used by `retain_path!` to
/// re-insert a re-scanned file's layer at its CORRECT priority position.
///
/// Without this, every re-scan pushed the layer onto the top of the
/// `LayeredValue` stack (highest priority), so editing a LOWER-priority
/// sub-mod file mid-session promoted it above the higher-priority layers it
/// should sit under — changing which entity `resolve()` returns until the
/// next full scan. Roots never change mid-session (set once at scan
/// orchestration), so a plain static is safe.
static SCAN_ROOTS: Lazy<Mutex<Vec<PathBuf>>> = Lazy::new(|| Mutex::new(Vec::new()));

/// Record the priority-ordered scan roots (lowest priority first). Called at
/// scan orchestration with the same canonicalized roots the overlay walks.
pub(crate) fn set_scan_roots(roots: Vec<PathBuf>) {
    *SCAN_ROOTS.lock().unwrap() = roots;
}

/// Index of the root containing `path` in a priority-ordered roots list, or
/// `None` when no root contains it.
fn root_priority(roots: &[PathBuf], path: &str) -> Option<usize> {
    let matched = crate::utils::map_config::matching_root(roots, path)?;
    roots.iter().position(|r| r == matched)
}

/// Compute the insertion index for a re-scanned layer of `path` among
/// `layers` (priority order, index 0 = lowest). The new layer goes after
/// every existing layer whose root has LOWER priority than `path`'s root;
/// layers whose root is unknown are treated as lower priority (the new
/// matched layer lands above them). Falls back to `layers.len()` — the
/// legacy top-push, highest-priority slot — when `path`'s own root cannot
/// be determined.
fn layer_insert_index<F, T>(roots: &[PathBuf], layers: &[T], path_of: F, path: &str) -> usize
where
    F: Fn(&T) -> &str,
{
    let Some(path_root_idx) = root_priority(roots, path) else {
        return layers.len();
    };
    layers
        .iter()
        .filter(|layer| root_priority(roots, path_of(layer)).is_none_or(|i| i < path_root_idx))
        .count()
}

/// O(K) replacement for DashMap::retain + insert pattern using a reverse
/// file-path index. Removes old entries by looking up which keys were
/// defined in the changed file, then inserts new entries and updates the index.
///
/// Falls back to O(N) retain when the index has no entry for the path
/// (e.g., first incremental update before `rebuild_all_file_indices` runs,
/// or newly created files that weren't in the initial scan).
///
/// Two forms:
/// - 4-arg: values implement `HasPath` (uses `v.path()` for fallback retain)
/// - 5-arg: custom path accessor closure `|v| -> &str` for tuple types
macro_rules! retain_path {
    // 4-arg: values implement HasPath
    ($map:expr, $index:expr, $path:expr, $new_entries:expr $(,)?) => {{
        let p: &str = $path;
        // Remove old entries from THIS path only (preserve other layers)
        if let Some((_, old_keys)) = $index.remove(&index_key(p)) {
            for key in &old_keys {
                let p_inner: &str = p;
                let empty = match $map.get_mut(key) {
                    Some(mut value) => {
                        value
                            .layers_mut()
                            .retain(|v| !path_matches(v.path(), p_inner));
                        value.layers().is_empty()
                    }
                    None => false,
                };
                if empty {
                    $map.remove(key);
                }
            }
        } else {
            let p_owned = p.to_owned();
            $map.retain(|_, lv| {
                lv.layers_mut()
                    .retain(|v| !path_matches(v.path(), &p_owned));
                !lv.layers().is_empty()
            });
        }
        // Insert new entries — at the priority position matching each file's
        // root (not always the top: re-scanning a LOWER-priority sub-mod file
        // must not promote it above the higher-priority layers it sits under).
        let mut file_keys = Vec::with_capacity($new_entries.len());
        for (key, value) in $new_entries {
            let ik: InternedStr = std::sync::Arc::from(key.as_ref());
            match $map.get_mut(&ik) {
                Some(mut existing) => {
                    let idx = layer_insert_index(
                        &SCAN_ROOTS.lock().unwrap(),
                        existing.layers(),
                        |v: &_| v.path(),
                        p,
                    );
                    existing.layers_mut().insert(idx, value);
                }
                None => {
                    $map.insert(
                        ik.clone(),
                        crate::data::layered_value::LayeredValue::new(value),
                    );
                }
            }
            file_keys.push(ik);
        }
        $index.insert(index_key(p), file_keys);
    }};
    // 5-arg: custom path accessor for tuple types (rarely used)
    ($map:expr, $index:expr, $path:expr, $new_entries:expr, $path_fn:expr $(,)?) => {{
        let p: &str = $path;
        // Remove old entries from THIS path only (preserve other layers)
        if let Some((_, old_keys)) = $index.remove(&index_key(p)) {
            for key in &old_keys {
                let p_inner: &str = p;
                let empty = match $map.get_mut(key) {
                    Some(mut value) => {
                        value
                            .layers_mut()
                            .retain(|v| !path_matches($path_fn(v), p_inner));
                        value.layers().is_empty()
                    }
                    None => false,
                };
                if empty {
                    $map.remove(key);
                }
            }
        } else {
            let p_owned = p.to_owned();
            $map.retain(|_, lv| {
                lv.layers_mut()
                    .retain(|v| !path_matches($path_fn(v), &p_owned));
                !lv.layers().is_empty()
            });
        }
        // Insert new entries — priority-aware, same as the 4-arg form.
        let mut file_keys = Vec::with_capacity($new_entries.len());
        for (key, value) in $new_entries {
            let ik: InternedStr = std::sync::Arc::from(key.as_ref());
            match $map.get_mut(&ik) {
                Some(mut existing) => {
                    let idx = layer_insert_index(
                        &SCAN_ROOTS.lock().unwrap(),
                        existing.layers(),
                        $path_fn,
                        p,
                    );
                    existing.layers_mut().insert(idx, value);
                }
                None => {
                    $map.insert(
                        ik.clone(),
                        crate::data::layered_value::LayeredValue::new(value),
                    );
                }
            }
            file_keys.push(ik);
        }
        $index.insert(index_key(p), file_keys);
    }};
}

/// O(K) removal-only variant of `retain_path!` — removes a path's entries
/// from a DashMap by consulting the companion reverse file-path index,
/// falling back to O(N) `retain` when the index has no entry.
macro_rules! remove_path {
    ($map:expr, $index:expr, $path:expr) => {{
        let p: &str = $path;
        // Remove only layers matching this path — keep other layers alive
        if let Some((_, old_keys)) = $index.remove(&index_key(p)) {
            for key in old_keys {
                if let ::dashmap::Entry::Occupied(mut entry) = $map.entry(key) {
                    let p_inner: &str = p;
                    entry
                        .get_mut()
                        .layers_mut()
                        .retain(|v| !path_matches(v.path(), p_inner));
                    if entry.get().layers().is_empty() {
                        entry.remove();
                    }
                }
            }
        } else {
            let p_owned = p.to_owned();
            $map.retain(|_, lv| {
                lv.layers_mut()
                    .retain(|v| !path_matches(v.path(), &p_owned));
                !lv.layers().is_empty()
            });
        }
    }};
}

pub(crate) trait HasPath {
    fn path(&self) -> &str;
}

macro_rules! impl_has_path {
    ($ty:ty) => {
        impl HasPath for $ty {
            fn path(&self) -> &str {
                &self.path
            }
        }
    };
}

impl_has_path!(loc_parser::LocEntry);
impl_has_path!(event_scanner::Event);
impl_has_path!(scripted_scanner::ScriptedEntity);
impl_has_path!(scripted_loc_scanner::ScriptedLoc);
impl_has_path!(modifier_scanner::Modifier);
impl_has_path!(ideology_scanner::Ideology);
impl_has_path!(trait_scanner::Trait);
impl_has_path!(variable_scanner::Variable);
impl_has_path!(variable_scanner::Array);
impl_has_path!(variable_scanner::EventTarget);
impl_has_path!(strategic_region_scanner::StrategicRegion);
impl_has_path!(state_scanner::State);
impl_has_path!(province_scanner::Province);
impl_has_path!(country_scanner::CountryTag);
impl_has_path!(oob_scanner::OobDivisionTemplate);
impl_has_path!(oob_scanner::OobFleet);
impl_has_path!(event_namespace_scanner::EventNamespace);
impl_has_path!(music_scanner::MusicAsset);
impl_has_path!(music_scanner::MusicStation);
impl_has_path!(music_scanner::Song);
impl_has_path!(sound_scanner::Sound);
impl_has_path!(sound_scanner::SoundEffect);
impl_has_path!(sound_scanner::Falloff);
impl_has_path!(sound_scanner::SoundCategory);
impl_has_path!(continent_scanner::Continent);
impl_has_path!(tag_alias_scanner::TagAlias);
impl_has_path!(adjacency_scanner::AdjacencyRule);
impl_has_path!(technology_tags_scanner::TechnologyTag);

// Standard scanners (generated from the descriptor table)
macro_rules! gen_has_path {
    ($(($module:ident, $ty:ident, $kind:ident, $field:ident, $dirs:expr, $exts:expr, $scan:ident, $msg:literal)),* $(,)?) => {
        $( impl_has_path!(crate::scanner::$module::$ty); )*
    };
}
standard_scanners!(gen_has_path);

/// True when `path` holds line-data rather than HOI4 script.
///
/// Line-data files are `;`- or whitespace-delimited tables (`*.csv`, the
/// `map/*.txt` tables the engine reads as rows), NOT script. This matters for
/// more than tidiness: `parse_script` is O(n²) on them, because every row fails
/// `parse_entry` and each failure runs `find_resync_point`, which scans the
/// entire remaining file for braces — measured >200 s on a 10 MB
/// `map/unitstacks.txt` (264k rows). Every LSP entry point that might parse a
/// file must gate on this first.
///
/// `definitions_file` is the `map/default.map` `definitions` filename for the
/// file's root (default `definition.csv`); an empty value is ignored rather
/// than matching every path (`str::ends_with("")` is always true).
///
/// `map/adjacency_rules.txt` is deliberately NOT here: despite the name it is
/// script (`adjacency_rule = { name = "SUEZ_CANAL" ... }` — 76 braces, zero
/// semicolons in vanilla), and the full scan parses it with `parse_script`.
/// Listing it as line-data is what kept it out of the incremental path.
pub(crate) fn is_line_data_path(path: &str, definitions_file: &str) -> bool {
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    if norm.ends_with(".csv") {
        return true;
    }
    if norm.ends_with("/map/supply_nodes.txt")
        || norm.ends_with("/map/railways.txt")
        || norm.ends_with("/map/buildings.txt")
        || norm.ends_with("/map/unitstacks.txt")
        || norm.ends_with("/map/weatherpositions.txt")
    {
        return true;
    }
    let defs = definitions_file.to_ascii_lowercase();
    !defs.is_empty() && norm.ends_with(&defs)
}

/// Determines which scanner categories apply to a given file path.
///
/// `definitions_file` is the `map/default.map` `definitions` filename
/// (default `definition.csv`) for the file's workspace root — the ONLY csv
/// that parses as provinces. It must be threaded in (not hardcoded) because
/// other map csvs (adjacencies) have numeric first columns that would parse
/// as junk provinces. Mirrors `is_line_data_uri`'s `ends_with` check.
pub(crate) fn classify_file(path: &str, definitions_file: &str) -> Vec<FileCategory> {
    let lower = path.to_ascii_lowercase().replace('\\', "/");

    let mut cats = Vec::new();

    if lower.ends_with(".yml") && lower.contains("localisation") {
        cats.push(FileCategory::Localization);
    }

    if lower.ends_with(".txt") {
        // Skip gfx/fonts/ .txt files — they're font credits, not HOI4 script.
        if lower.contains("/gfx/fonts/") || lower.ends_with("/gfx/fonts") {
            return cats;
        }

        // Order matters: more specific paths should match before "any .txt" fallbacks
        if lower.contains("/events/") {
            cats.push(FileCategory::Events);
        }
        if lower.contains("/common/scripted_triggers/") {
            cats.push(FileCategory::ScriptedTriggers);
        }
        if lower.contains("/common/scripted_effects/") {
            cats.push(FileCategory::ScriptedEffects);
        }
        if lower.contains("/common/scripted_localisation/") {
            cats.push(FileCategory::ScriptedLocalisation);
        }
        if lower.contains("/common/achievements/") {
            cats.push(FileCategory::Achievements);
        }
        if lower.contains("/common/modifiers/")
            || lower.contains("/common/dynamic_modifiers/")
            || lower.contains("/common/modifier_definitions/")
        {
            cats.push(FileCategory::Modifiers);
        }
        if lower.contains("/common/ideologies/") {
            cats.push(FileCategory::Ideologies);
        }
        if lower.contains("/common/unit_leader/") {
            cats.push(FileCategory::UnitLeaderTraits);
        }
        if lower.contains("/common/country_leader/") {
            cats.push(FileCategory::CountryLeaderTraits);
        }
        if lower.contains("/common/traits/") {
            cats.push(FileCategory::Traits);
        }
        if lower.contains("/common/scientist_traits/") {
            cats.push(FileCategory::Traits);
        }
        if lower.contains("/common/ideas/") {
            cats.push(FileCategory::Ideas);
        }
        if lower.contains("/common/characters/") {
            cats.push(FileCategory::Characters);
        }
        if lower.contains("/common/buildings/") {
            cats.push(FileCategory::Buildings);
        }
        // Prefixes MUST match the full scan in orchestrator.rs, or the file is
        // scanned at startup and then never updated again (the bug this fixes).
        // scan_resources -> "common/resources", scan_state_categories ->
        // "common/state_category", scan_tag_aliases ->
        // "common/country_tag_aliases", scan_continents -> map/continent.txt.
        if lower.contains("/common/resources/") {
            cats.push(FileCategory::Resources);
        }
        if lower.contains("/common/state_category/") {
            cats.push(FileCategory::StateCategories);
        }
        if lower.contains("/common/country_tag_aliases/") {
            cats.push(FileCategory::TagAliases);
        }
        if lower.contains("/common/abilities/") {
            cats.push(FileCategory::Abilities);
        }
        if lower.contains("/common/ai_strategy_plans/") {
            cats.push(FileCategory::AiStrategyPlans);
        }
        if lower.contains("/common/ai_areas/") {
            cats.push(FileCategory::AiAreas);
        }
        if lower.contains("/common/defines/") {
            cats.push(FileCategory::Defines);
        }
        if lower.contains("/common/country_tags/")
            || lower.contains("/common/countries/")
            || lower.contains("/history/countries/")
        {
            cats.push(FileCategory::Countries);
        }

        // Interface .gfx sprites
        if lower.contains("/interface/") {
            cats.push(FileCategory::Sprites);
        }

        // Portraits
        if lower.contains("/portraits/") {
            cats.push(FileCategory::Portraits);
        }

        // Continents live in the single file map/continent.txt (the full scan
        // filters `winning_files_in("map")` down to that filename).
        if lower.ends_with("/map/continent.txt") {
            cats.push(FileCategory::Continents);
        }

        // Strategic regions — engine path is map/strategicregions (no underscore).
        // NB: the full scan (orchestrator.rs) and scanner (strategic_region_scanner.rs)
        // read `map/strategicregions`, so incremental classification MUST match that
        // same path or edits/renames/deletes never refresh the region index.
        if lower.contains("/map/strategicregions/") {
            cats.push(FileCategory::StrategicRegions);
        }

        // States — engine path is history/states (one file per state).
        // Previously unwired: scanner_data.states was startup-only and rotted
        // on every edit, which the Tier-0 map cross-checks (HOM2003) need live.
        if lower.contains("/history/states/") {
            cats.push(FileCategory::States);
        }

        // Balance of power
        if lower.contains("/common/bop/") {
            cats.push(FileCategory::BalanceOfPower);
        }

        // Decision definitions
        if lower.contains("/common/decisions/") && !lower.contains("/common/decisions/categories/")
        {
            cats.push(FileCategory::Decisions);
        }

        // Decision category declarations (common/decisions/categories/*.txt).
        // Distinct from decision bodies — they declare category names that the
        // decisions rule checks (HOM5006). Previously these fell through to only
        // Variables, so category edits never refreshed and HOM5006 went stale.
        if lower.contains("/common/decisions/categories/") {
            cats.push(FileCategory::DecisionCategories);
        }

        // Unit type definitions (common/units/*.txt)
        if lower.contains("/common/units/") {
            cats.push(FileCategory::Units);
        }

        // Equipment archetypes and variants (common/units/equipment/**/*.txt).
        // The directory sits inside common/units, so these files carry both
        // categories; the equipment extractor ignores sub_units and vice versa.
        if lower.contains("/common/units/equipment/") {
            cats.push(FileCategory::Equipments);
        }

        // Technology definitions (common/technologies/*.txt)
        if lower.contains("/common/technologies/") {
            cats.push(FileCategory::Technologies);
        }

        // Technology tags — categories + folders (common/technology_tags/*.txt)
        if lower.contains("/common/technology_tags/") {
            cats.push(FileCategory::TechnologyTags);
        }

        // Intelligence operations — operation bodies and the phase/token
        // definition families their validation resolves against. Prefixes
        // mirror orchestrator.rs scan_operations / scan_operation_phases /
        // scan_operation_tokens.
        if lower.contains("/common/operations/") {
            cats.push(FileCategory::Operations);
        }
        if lower.contains("/common/operation_phases/") {
            cats.push(FileCategory::OperationPhases);
        }
        if lower.contains("/common/operation_tokens/") {
            cats.push(FileCategory::OperationTokens);
        }

        // OOB (order of battle)
        if lower.contains("/history/units/") {
            cats.push(FileCategory::Oob);
        }

        // Terrain definitions
        if lower.contains("/common/terrain/") {
            cats.push(FileCategory::Terrains);
        }

        // Focus definitions — BOTH engine dirs: common/national_focus (regular
        // + shared focuses) and common/continuous_focus (continuous focus
        // palettes, 1.15+). Must match the full scan's prefixes in
        // orchestrator.rs::scan_focuses or edits/renames/deletes never refresh.
        if lower.contains("/common/national_focus/") || lower.contains("/common/continuous_focus/")
        {
            cats.push(FileCategory::Focuses);
        }

        // Music song/txt files
        if lower.contains("/music/") {
            cats.push(FileCategory::MusicAssets);
        }

        cats.push(FileCategory::Variables);
    }

    // Province definitions — the map csv named by `map/default.map`.
    // Line-data: handled by `update_provinces_csv`, never `parse_script`.
    // Lives OUTSIDE the `.txt` gate above by design — csvs never enter it.
    // The configured name gates this (not `*.csv`): other map csvs like
    // adjacencies have numeric first columns that would parse as junk
    // provinces. Mirrors `is_line_data_uri`'s ends_with check (same
    // looseness: any directory, suffix match).
    if lower.ends_with(&definitions_file.to_ascii_lowercase()) {
        cats.push(FileCategory::Provinces);
    }

    if lower.ends_with(".asset") {
        if lower.contains("/music/") {
            cats.push(FileCategory::MusicAssets);
        }
        if lower.contains("/sound/") {
            cats.push(FileCategory::Sounds);
        }
    }

    if lower.ends_with(".lua") && lower.contains("/common/defines/") {
        cats.push(FileCategory::Defines);
    }

    if lower.ends_with(".gfx") && lower.contains("/interface/") {
        cats.push(FileCategory::Sprites);
    }

    cats
}

/// Given a changed file path, return path prefixes of documents that should
/// be re-validated because their validation rules consume data populated
/// from the changed file's category.
///
/// For example, when a file in `common/units/` changes, the unit types
/// DashMap is updated, and OOB files in `history/units/` need re-validation
/// because their regiment checks reference unit types.
///
/// Returns `["/"]` for changes that affect **all** open documents (defines,
/// localisation). The caller treats `"/"` as a wildcard.
///
/// `definitions_file` names the `map/default.map` definitions csv (default
/// `definition.csv`); only that csv feeds `ctx.provinces`.
pub(crate) fn dependency_affected_prefixes(
    path: &str,
    definitions_file: &str,
) -> Vec<&'static str> {
    let lower = path.to_ascii_lowercase().replace('\\', "/");

    let mut affected: Vec<&str> = Vec::new();

    // ── Specialists: changes to these directories only affect specific categories ──
    if lower.contains("/common/units/") {
        // Unit type definitions consumed by OOB regiment validation
        affected.push("/history/units/");
    }
    if lower.contains("/interface/") {
        // Sprite/GFX definitions consumed by idea sprite, event picture, portrait
        // (portrait pools live at top-level portraits/, not gfx/portraits)
        affected.push("/common/ideas/");
        affected.push("/events/");
        affected.push("/portraits/");
    }
    if lower.contains("/events/") {
        // Event definitions and namespaces consumed by cross-event references
        affected.push("/events/");
    }
    if lower.contains("/common/scripted_triggers/")
        || lower.contains("/common/scripted_effects/")
        || lower.contains("/common/scripted_localisation/")
    {
        // Scripted entities referenced by events and decisions
        affected.push("/events/");
        affected.push("/common/decisions/");
    }
    if lower.contains("/common/decisions/") {
        affected.push("/common/decisions/");
    }
    if lower.contains("/common/national_focus/") || lower.contains("/common/continuous_focus/") {
        // Focus definitions consumed by focus-tree validation (both engine dirs)
        affected.push("/common/national_focus/");
        affected.push("/common/continuous_focus/");
    }
    if lower.contains("/common/ideas/") {
        // Ideas reference other ideas (categories, picture sprites)
        affected.push("/common/ideas/");
    }
    if lower.contains("/common/characters/") {
        affected.push("/common/characters/");
    }
    if lower.contains("/history/units/") {
        // OOB templates reference other templates
        affected.push("/history/units/");
    }
    if lower.contains("/common/ideologies/") {
        affected.push("/common/ideologies/");
    }
    if lower.contains("/common/country_tags/")
        || lower.contains("/common/countries/")
        || lower.contains("/history/countries/")
    {
        affected.push("/common/country_tags/");
        affected.push("/common/countries/");
        affected.push("/history/countries/");
    }
    if lower.contains("/common/abilities/") {
        affected.push("/common/abilities/");
    }
    // Registries consumed by rules in OTHER directories — an edit here must
    // re-validate those documents, or their diagnostics stay stale until the
    // file is touched.
    if lower.contains("/common/country_tag_aliases/") {
        // country_tags.rs resolves aliases when checking tags
        affected.push("/common/country_tags/");
    }
    if lower.contains("/common/resources/") || lower.contains("/common/state_category/") {
        // state_definitions.rs validates `resources` and `state_category`
        affected.push("/history/states/");
    }
    if lower.contains("/history/states/") {
        // Tier-0 map cross-checks (HOM2003 province-in-two-states) read
        // sibling state files — a state edit must revalidate the rest.
        affected.push("/history/states/");
    }
    if lower.ends_with(&definitions_file.to_ascii_lowercase()) {
        // state_definitions.rs (HOM2002/HOM2009) and provinces.rs read
        // ctx.provinces — a definitions-csv edit must revalidate state docs.
        // /map/ docs (supply/railways/unitstacks/adjacencies validators)
        // are covered by the generic /map/ arm below.
        affected.push("/history/states/");
    }
    if lower.contains("/map/strategicregions/") {
        // HOM2006 province-in-two-regions reads sibling region files.
        affected.push("/map/strategicregions/");
    }
    if lower.contains("/common/technology_tags/") {
        // Tech definitions consume the declared categories/folders — an edit
        // to a tags file must re-validate consuming tech docs. Mirrors
        // scan_technology_tags -> "common/technology_tags".
        affected.push("/common/technologies/");
    }
    if lower.contains("/common/operation_phases/") || lower.contains("/common/operation_tokens/") {
        // Operation definitions reference phase and token ids — a change to
        // either registry must re-validate open operation documents.
        affected.push("/common/operations/");
    }
    if lower.contains("/common/technologies/") {
        // Techs reference sibling techs cross-file (leads_to_tech, xor,
        // dependencies) via tech_dep_graph. Mirrors
        // scan_technologies -> "common/technologies".
        affected.push("/common/technologies/");
    }
    if lower.ends_with("/map/continent.txt") {
        // ai_areas.rs validates continent names
        affected.push("/common/ai_areas/");
    }
    if lower.contains("/common/ai_areas/") {
        affected.push("/common/ai_areas/");
    }
    if lower.contains("/common/ai_strategy_plans/") {
        affected.push("/common/ai_strategy_plans/");
    }
    if lower.contains("/common/bop/") {
        affected.push("/common/bop/");
    }
    if lower.contains("/common/terrain/") {
        affected.push("/common/terrain/");
        affected.push("/map/");
    }
    if lower.contains("/map/") {
        affected.push("/map/");
    }

    // ── Generalists: changes that ripple everywhere ──
    if lower.contains("/common/defines/") {
        affected.push("/"); // wildcard — affects all documents
    }
    if lower.contains("localisation/") && lower.ends_with(".yml") {
        affected.push("/"); // wildcard — loc keys used everywhere
    }

    affected
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileCategory {
    Localization,
    Events,
    ScriptedTriggers,
    ScriptedEffects,
    ScriptedLocalisation,
    Achievements,
    Modifiers,
    Ideologies,
    UnitLeaderTraits,
    CountryLeaderTraits,
    Traits,
    Ideas,
    Characters,
    Buildings,
    Resources,
    StateCategories,
    Continents,
    TagAliases,
    Abilities,
    AiStrategyPlans,
    AiAreas,
    Defines,
    Countries,
    Variables,
    MusicAssets,
    Sounds,
    Portraits,
    Sprites,
    StrategicRegions,
    States,
    Provinces,
    Terrains,
    BalanceOfPower,
    Oob,
    Units,
    Equipments,
    Focuses,
    Decisions,
    DecisionCategories,
    Technologies,
    TechnologyTags,
    Operations,
    OperationPhases,
    OperationTokens,
}

impl FileCategory {
    /// Variant name as stored in `BlockSchema.file_types` (`hoi4_data.json`
    /// `definitions`). Completion matches these case-insensitively against a
    /// file's categories so definition names are offered only where the
    /// engine accepts the block.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            FileCategory::Localization => "Localization",
            FileCategory::Events => "Events",
            FileCategory::ScriptedTriggers => "ScriptedTriggers",
            FileCategory::ScriptedEffects => "ScriptedEffects",
            FileCategory::ScriptedLocalisation => "ScriptedLocalisation",
            FileCategory::Achievements => "Achievements",
            FileCategory::Modifiers => "Modifiers",
            FileCategory::Ideologies => "Ideologies",
            FileCategory::UnitLeaderTraits => "UnitLeaderTraits",
            FileCategory::CountryLeaderTraits => "CountryLeaderTraits",
            FileCategory::Traits => "Traits",
            FileCategory::Ideas => "Ideas",
            FileCategory::Characters => "Characters",
            FileCategory::Buildings => "Buildings",
            FileCategory::Resources => "Resources",
            FileCategory::StateCategories => "StateCategories",
            FileCategory::Continents => "Continents",
            FileCategory::TagAliases => "TagAliases",
            FileCategory::Abilities => "Abilities",
            FileCategory::AiStrategyPlans => "AiStrategyPlans",
            FileCategory::AiAreas => "AiAreas",
            FileCategory::Defines => "Defines",
            FileCategory::Countries => "Countries",
            FileCategory::Variables => "Variables",
            FileCategory::MusicAssets => "MusicAssets",
            FileCategory::Sounds => "Sounds",
            FileCategory::Portraits => "Portraits",
            FileCategory::Sprites => "Sprites",
            FileCategory::StrategicRegions => "StrategicRegions",
            FileCategory::States => "States",
            FileCategory::Provinces => "Provinces",
            FileCategory::Terrains => "Terrains",
            FileCategory::BalanceOfPower => "BalanceOfPower",
            FileCategory::Oob => "Oob",
            FileCategory::Units => "Units",
            FileCategory::Equipments => "Equipments",
            FileCategory::Focuses => "Focuses",
            FileCategory::Decisions => "Decisions",
            FileCategory::DecisionCategories => "DecisionCategories",
            FileCategory::Technologies => "Technologies",
            FileCategory::TechnologyTags => "TechnologyTags",
            FileCategory::Operations => "Operations",
            FileCategory::OperationPhases => "OperationPhases",
            FileCategory::OperationTokens => "OperationTokens",
        }
    }
}

/// Update `ScannerData` with fresh entities extracted from a single saved file.
/// Parses raw content, then delegates to AST-based update helpers.
///
/// `definitions_file` names the `map/default.map` definitions csv for the
/// file's root (default `definition.csv`); only that csv parses as provinces.
pub fn update_scanner_data_for_file(
    scanner_data: &ScannerData,
    path_str: &str,
    content: &str,
    definitions_file: &str,
) {
    // Gate the script parse on the file's SHAPE, not on the caller: line-data
    // tables are O(n²) to parse (see `is_line_data_path`) and nothing
    // downstream consumes their AST. `did_save` and
    // `did_change_watched_files` used to call this unconditionally, so saving
    // `map/unitstacks.txt` ran a >200 s parse on the event loop.
    let line_data = is_line_data_path(path_str, definitions_file);

    let categories = classify_file(path_str, definitions_file);

    for category in categories {
        match category {
            FileCategory::Localization => update_localization(scanner_data, path_str, content),
            FileCategory::Defines => update_defines(scanner_data, content),
            FileCategory::Countries => update_country_tags(scanner_data, path_str, content),
            FileCategory::Provinces => update_provinces_csv(scanner_data, path_str, content),
            // Line-data tables carry no script entities — skip the parse. Their
            // own line-based refresh paths handle them (provinces csv above,
            // and the map tables refresh on a full scan).
            _ if line_data => {}
            _ => {
                let (script, _parse_errors) = parser::parse_script(content);
                update_from_ast(scanner_data, path_str, &script, category);
            }
        }
    }
}

/// Update `ScannerData` from an already-parsed AST (used by `did_change` live updates).
/// Skips categories that need raw text (localization, defines, country tags,
/// and the line-data provinces csv, which refreshes from content instead).
/// Returns true when at least one category was dispatched to the AST-based
/// updaters — i.e. scanner data may have changed and derived caches (semantic
/// token entity names, completion catalogue) need invalidating. Line/raw-text
/// categories return false: they are refreshed by `update_scanner_data_for_file`.
pub fn update_scanner_data_from_ast(
    scanner_data: &ScannerData,
    path_str: &str,
    script: &ast::Script,
    definitions_file: &str,
) -> bool {
    let categories = classify_file(path_str, definitions_file);

    let mut updated = false;
    for category in categories {
        match category {
            FileCategory::Localization
            | FileCategory::Defines
            | FileCategory::Countries
            | FileCategory::Provinces => {
                // These need raw text parsing — skip in live AST-based update
                // (provinces refresh from content on did_change/did_save).
            }
            _ => {
                update_from_ast(scanner_data, path_str, script, category);
                updated = true;
            }
        }
    }
    updated
}

/// Dispatch a single category to the appropriate AST-based helper.
fn update_from_ast(
    scanner_data: &ScannerData,
    path_str: &str,
    script: &ast::Script,
    category: FileCategory,
) {
    match category {
        FileCategory::Events => update_events(scanner_data, path_str, script),
        FileCategory::ScriptedTriggers => {
            update_scripted(scanner_data, "triggers", path_str, script)
        }
        FileCategory::ScriptedEffects => update_scripted(scanner_data, "effects", path_str, script),
        FileCategory::ScriptedLocalisation => update_scripted_locs(scanner_data, path_str, script),
        FileCategory::Achievements => update_achievements(scanner_data, path_str, script),
        FileCategory::Modifiers => update_modifiers(scanner_data, path_str, script),
        FileCategory::Ideologies => update_ideologies(scanner_data, path_str, script),
        FileCategory::UnitLeaderTraits => {
            update_traits(scanner_data, "Unit Leader Trait", path_str, script)
        }
        FileCategory::CountryLeaderTraits => {
            update_traits(scanner_data, "Country Leader Trait", path_str, script)
        }
        FileCategory::Traits => update_traits(scanner_data, "Trait", path_str, script),
        FileCategory::Ideas => update_ideas(scanner_data, path_str, script),
        FileCategory::Characters => update_characters(scanner_data, path_str, script),
        FileCategory::Buildings => update_buildings(scanner_data, path_str, script),
        FileCategory::Resources => update_resources(scanner_data, path_str, script),
        FileCategory::StateCategories => update_state_categories(scanner_data, path_str, script),
        FileCategory::Continents => update_continents(scanner_data, path_str, script),
        FileCategory::TagAliases => update_tag_aliases(scanner_data, path_str, script),
        FileCategory::Abilities => update_abilities(scanner_data, path_str, script),
        FileCategory::AiStrategyPlans => update_ai_strategy_plans(scanner_data, path_str, script),
        FileCategory::AiAreas => update_ai_areas(scanner_data, path_str, script),
        FileCategory::Variables => update_variables(scanner_data, path_str, script),
        FileCategory::MusicAssets => update_music_asset(scanner_data, path_str, script),
        FileCategory::Sounds => update_sounds(scanner_data, path_str, script),
        FileCategory::Portraits => update_portraits(scanner_data, path_str, script),
        FileCategory::Sprites => update_sprites(scanner_data, path_str, script),
        FileCategory::StrategicRegions => update_strategic_regions(scanner_data, path_str, script),
        FileCategory::States => update_states(scanner_data, path_str, script),
        FileCategory::Provinces => {
            // Line-data csv: no AST exists; refreshed from raw content by
            // `update_provinces_csv`. Reaching here means a caller bug.
        }
        FileCategory::Terrains => update_terrains(scanner_data, path_str, script),
        FileCategory::BalanceOfPower => update_balance_of_powers(scanner_data, path_str, script),
        FileCategory::Oob => update_oobs(scanner_data, path_str, script),
        FileCategory::Units => update_units(scanner_data, path_str, script),
        FileCategory::Equipments => update_equipments(scanner_data, path_str, script),
        FileCategory::Focuses => update_focuses(scanner_data, path_str, script),
        FileCategory::Decisions => update_decisions(scanner_data, path_str, script),
        FileCategory::DecisionCategories => {
            update_decision_categories(scanner_data, path_str, script)
        }
        FileCategory::Technologies => update_technologies(scanner_data, path_str, script),
        FileCategory::TechnologyTags => update_technology_tags(scanner_data, path_str, script),
        FileCategory::Operations => update_operations(scanner_data, path_str, script),
        FileCategory::OperationPhases => update_operation_phases(scanner_data, path_str, script),
        FileCategory::OperationTokens => update_operation_tokens(scanner_data, path_str, script),
        FileCategory::Localization | FileCategory::Defines | FileCategory::Countries => {
            // Handled directly in update_scanner_data_for_file, unreachable here
        }
    }
}

// ── Per-category update helpers ──
//
// Each helper now uses retain_path! macro for O(K) removal via reverse index.

fn update_localization(scanner_data: &ScannerData, path_str: &str, content: &str) {
    let (parsed, _, _) = loc_parser::parse_loc_file(content, path_str);

    // O(K) removal via reverse index instead of O(N) retain
    retain_path!(
        scanner_data.localization,
        scanner_data.localization_file_index,
        path_str,
        parsed
    );

    // Keep the BOM-issue set in sync with the on-disk file. The workspace
    // scan seeds it from raw bytes; a save is the moment the disk state can
    // change, so re-probe here. Exactly ONE BOM must be present (zero or
    // 2+ are both flagged). The editor buffer cannot answer this (VS Code
    // strips a leading BOM out of the text it syncs), hence the disk read.
    let ik = index_key(path_str);
    if std::fs::read(path_str)
        .map(|bytes| !crate::data::hoi4_data::has_exactly_one_bom(&bytes))
        .unwrap_or(false)
    {
        scanner_data.bom_issue_loc_files.insert(ik);
    } else {
        scanner_data.bom_issue_loc_files.remove(&ik);
    }

    // Rebuild duplicated_loc_keys from scratch — check ALL layers
    let mut seen: HashSet<(InternedStr, InternedStr)> = HashSet::new();
    let mut dups: HashSet<(InternedStr, InternedStr)> = HashSet::new();
    for entry in scanner_data.localization.iter() {
        for layer in entry.value().layers() {
            let pair = (layer.path.clone(), layer.key.clone());
            if seen.contains(&pair) {
                dups.insert(pair);
            } else {
                seen.insert(pair);
            }
        }
    }
    scanner_data.duplicated_loc_keys.clear();
    for dup in dups {
        scanner_data.duplicated_loc_keys.insert(dup);
    }
}

fn update_events(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    // Step 1: Collect old event IDs for this file BEFORE retain_path! clears the index.
    // These are needed to clear stale outgoing edges from the dependency graph.
    let old_event_ids: Vec<String> = scanner_data
        .events_file_index
        .get(&index_key(path_str))
        .map(|keys| keys.value().iter().map(|k| k.to_string()).collect())
        .unwrap_or_default();

    // Step 2: Parse new event definitions AND trigger relationships from the fresh AST.
    let mut new_entries = HashMap::new();
    event_scanner::find_event_definitions(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );
    event_scanner::find_triggers_in_script(&script.entries, &script.source, &mut new_entries);

    // Step 3: Collect edges BEFORE retain_path! consumes new_entries.
    let mut new_edges: Vec<(String, String)> = Vec::new();
    for (caller, event) in &new_entries {
        for callee in &event.triggered_events {
            if callee != caller {
                new_edges.push((caller.clone(), callee.clone()));
            }
        }
    }

    // Step 4: Update the events DashMap — inserts new entries, removes stale ones.
    retain_path!(
        scanner_data.events,
        scanner_data.events_file_index,
        path_str,
        new_entries
    );

    // Step 5: Update the event dependency graph.
    // Remove old outgoing edges for events that were in this file (even if they
    // were also in the new_entries — their outgoing edges may have changed).
    scanner_data.event_dep_graph.remove_callers(&old_event_ids);
    // Add new outgoing edges from freshly parsed trigger relationships.
    for (caller, callee) in &new_edges {
        scanner_data.event_dep_graph.add_edge(caller, callee);
    }

    // Step 5: Update namespace declarations from the same file
    let mut namespace_entries = HashMap::new();
    event_namespace_scanner::find_namespaces_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut namespace_entries,
    );

    retain_path!(
        scanner_data.event_namespaces,
        scanner_data.event_namespaces_file_index,
        path_str,
        namespace_entries
    );
}

fn update_scripted(scanner_data: &ScannerData, kind: &str, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    for entry_ast in script.entries.iter() {
        if let ast::Entry::Assignment(ass) = entry_ast {
            let name = ass.key_text(&script.source).to_string();
            // Precompute the AI-invisibility proof (HOM3017 support): only
            // meaningful for triggers, but harmless to compute for effects.
            let guarantees_ai_invisible = match (&ass.value.value, kind) {
                (ast::Value::Block(body), "triggers") => {
                    scripted_scanner::body_guarantees_ai_invisible(body, &script.source)
                }
                _ => false,
            };
            new_entries.insert(
                name.clone(),
                scripted_scanner::ScriptedEntity {
                    name,
                    path: path_str.into(),
                    range: ass.key_range.clone(),
                    guarantees_ai_invisible,
                },
            );
        }
    }

    match kind {
        "triggers" => {
            retain_path!(
                scanner_data.scripted_triggers,
                scanner_data.scripted_triggers_file_index,
                path_str,
                new_entries
            );
        }
        "effects" => {
            retain_path!(
                scanner_data.scripted_effects,
                scanner_data.scripted_effects_file_index,
                path_str,
                new_entries
            );
        }
        _ => {}
    }
}

fn update_scripted_locs(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    scripted_loc_scanner::find_scripted_locs_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.scripted_locs,
        scanner_data.scripted_locs_file_index,
        path_str,
        new_entries
    );
}

fn update_achievements(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    achievement_scanner::find_achievements_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.achievements,
        scanner_data.achievements_file_index,
        path_str,
        new_entries
    );
}

fn update_modifiers(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    for entry_ast in script.entries.iter() {
        if let ast::Entry::Assignment(ass) = entry_ast {
            let name = ass.key_text(&script.source).to_string();
            new_entries.insert(
                name.clone(),
                modifier_scanner::Modifier {
                    name,
                    path: path_str.into(),
                    range: ass.key_range.clone(),
                },
            );
        }
    }

    retain_path!(
        scanner_data.custom_modifiers,
        scanner_data.custom_modifiers_file_index,
        path_str,
        new_entries
    );
}

/// Path accessor for `sub_ideologies` layers, which are
/// `(ideology, range, path)` tuples. A named fn rather than a closure so the
/// `Fn(&T) -> &str` bound gets the higher-ranked signature.
fn sub_ideology_path(v: &(InternedStr, ast::Range, InternedStr)) -> &str {
    v.2.as_ref()
}

fn update_ideologies(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    ideology_scanner::find_ideologies_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    let mut sub_map: HashMap<InternedStr, (InternedStr, ast::Range, InternedStr)> = HashMap::new();
    for ideology in new_entries.values() {
        for (sub, range) in &ideology.sub_ideology_ranges {
            sub_map.insert(
                std::sync::Arc::from(sub.as_str()),
                (
                    std::sync::Arc::from(ideology.name.as_str()),
                    range.clone(),
                    ideology.path.clone(),
                ),
            );
        }
    }

    retain_path!(
        scanner_data.ideologies,
        scanner_data.ideologies_file_index,
        path_str,
        new_entries
    );

    // `sub_ideologies` layers are (ideology, range, path) tuples, so this uses
    // the macro's custom path accessor. The hand-rolled copy that used to sit
    // here called `push`, which appends at the highest-priority end: re-scanning
    // a lower-priority file promoted its sub-ideology over the mod that
    // overrides it, until a full rescan.
    retain_path!(
        scanner_data.sub_ideologies,
        scanner_data.sub_ideologies_file_index,
        path_str,
        sub_map,
        sub_ideology_path
    );
}

fn update_traits(
    scanner_data: &ScannerData,
    trait_type: &str,
    path_str: &str,
    script: &ast::Script,
) {
    let mut new_entries = HashMap::new();
    if path_str.contains("scientist_traits") {
        trait_scanner::find_top_level_traits_in_entries(
            &script.entries,
            &script.source,
            path_str,
            trait_type,
            &mut new_entries,
        );
    } else {
        trait_scanner::find_traits_in_entries(
            &script.entries,
            &script.source,
            path_str,
            trait_type,
            &mut new_entries,
        );
    }

    retain_path!(
        scanner_data.traits,
        scanner_data.traits_file_index,
        path_str,
        new_entries
    );
}

fn update_ideas(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    idea_scanner::find_ideas_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.ideas,
        scanner_data.ideas_file_index,
        path_str,
        new_entries
    );
}

fn update_characters(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    character_scanner::find_characters_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.characters,
        scanner_data.characters_file_index,
        path_str,
        new_entries
    );
}

fn update_buildings(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    let path = Path::new(path_str);
    building_scanner::extract_buildings(&script.entries, &script.source, path, &mut new_entries);

    retain_path!(
        scanner_data.buildings,
        scanner_data.buildings_file_index,
        path_str,
        new_entries
    );
}

fn update_equipments(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    crate::scanner::equipment_scanner::find_equipments_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.equipments,
        scanner_data.equipments_file_index,
        path_str,
        new_entries
    );
}

fn update_resources(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    let path = Path::new(path_str);
    resource_scanner::extract_resources(&script.entries, &script.source, path, &mut new_entries);

    retain_path!(
        scanner_data.resources,
        scanner_data.resources_file_index,
        path_str,
        new_entries
    );
}

fn update_state_categories(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    let path = Path::new(path_str);
    state_category_scanner::extract_categories(
        &script.entries,
        &script.source,
        path,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.state_categories,
        scanner_data.state_categories_file_index,
        path_str,
        new_entries
    );
}

fn update_continents(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    let path = Path::new(path_str);
    continent_scanner::extract_continents(&script.entries, &script.source, path, &mut new_entries);

    retain_path!(
        scanner_data.continents,
        scanner_data.continents_file_index,
        path_str,
        new_entries
    );
}

fn update_tag_aliases(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    tag_alias_scanner::find_tag_aliases_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.tag_aliases,
        scanner_data.tag_aliases_file_index,
        path_str,
        new_entries
    );
}

fn update_technologies(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    // Step 1: Collect old tech IDs for this file BEFORE retain_path! clears
    // the index — needed to scrub stale outgoing edges from the dep graph.
    let old_tech_ids: Vec<String> = scanner_data
        .technologies_file_index
        .get(&index_key(path_str))
        .map(|keys| keys.value().iter().map(|k| k.to_string()).collect())
        .unwrap_or_default();

    // Step 2: Parse new technology definitions from the fresh AST.
    let mut new_entries = HashMap::new();
    technology_scanner::find_technologies_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    // Step 3: Collect edges BEFORE retain_path! consumes new_entries.
    let mut new_edges: Vec<(String, String)> = Vec::new();
    for (caller, tech) in &new_entries {
        for callee in &tech.leads_to_tech {
            if callee != caller {
                new_edges.push((caller.clone(), callee.clone()));
            }
        }
    }

    // Step 4: Update the technologies DashMap.
    retain_path!(
        scanner_data.technologies,
        scanner_data.technologies_file_index,
        path_str,
        new_entries
    );

    // Step 5: Update the tech dependency graph incrementally.
    scanner_data.tech_dep_graph.remove_callers(&old_tech_ids);
    for (caller, callee) in &new_edges {
        scanner_data.tech_dep_graph.add_edge(caller, callee);
    }
}

fn update_technology_tags(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    technology_tags_scanner::find_tags_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.technology_tags,
        scanner_data.technology_tags_file_index,
        path_str,
        new_entries
    );
}

fn update_abilities(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    ability_scanner::find_abilities_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.abilities,
        scanner_data.abilities_file_index,
        path_str,
        new_entries
    );
}

fn update_operations(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    operation_scanner::find_operations_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );
    retain_path!(
        scanner_data.operations,
        scanner_data.operations_file_index,
        path_str,
        new_entries
    );
}

fn update_operation_phases(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    operation_phase_scanner::find_operation_phases_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );
    retain_path!(
        scanner_data.operation_phases,
        scanner_data.operation_phases_file_index,
        path_str,
        new_entries
    );
}

fn update_operation_tokens(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    operation_token_scanner::find_operation_tokens_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );
    retain_path!(
        scanner_data.operation_tokens,
        scanner_data.operation_tokens_file_index,
        path_str,
        new_entries
    );
}

fn update_ai_strategy_plans(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    let path = Path::new(path_str);
    ai_strategy_plan_scanner::extract_plans(
        &script.entries,
        &script.source,
        path,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.ai_strategy_plans,
        scanner_data.ai_strategy_plans_file_index,
        path_str,
        new_entries
    );
}

fn update_ai_areas(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    let path = Path::new(path_str);
    ai_area_scanner::extract_areas(&script.entries, &script.source, path, &mut new_entries);

    retain_path!(
        scanner_data.ai_areas,
        scanner_data.ai_areas_file_index,
        path_str,
        new_entries
    );
}

fn update_focuses(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    focus_scanner::find_focuses_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.focuses,
        scanner_data.focuses_file_index,
        path_str,
        new_entries
    );
}

fn update_defines(scanner_data: &ScannerData, content: &str) {
    let mut new_defines = defines_parser::GameDefines::default();
    defines_parser::parse_defines_lua(content, &mut new_defines);

    let mut defines = (*scanner_data.defines()).clone();
    defines.defines.extend(new_defines.defines);
    scanner_data.set_defines(defines);
}

fn update_country_tags(scanner_data: &ScannerData, path_str: &str, content: &str) {
    let mut new_entries = HashMap::new();
    let lower = path_str.to_ascii_lowercase();

    if lower.contains("/common/country_tags/") || lower.contains("\\common\\country_tags\\") {
        // Line-by-line parsing: TAG = "countries/TAG - Name.txt"
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(eq_pos) = trimmed.find('=') {
                let tag = trimmed[..eq_pos].trim();
                if !country_scanner::is_valid_tag(tag) {
                    continue;
                }
                let name = country_scanner::extract_country_name(
                    trimmed[eq_pos + 1..].trim().trim_matches('"'),
                );
                new_entries.insert(
                    tag.to_string(),
                    country_scanner::CountryTag {
                        tag: tag.to_string(),
                        name,
                        path: path_str.into(),
                        range: ast::Range {
                            start_line: 0,
                            start_col: 0,
                            end_line: 0,
                            end_col: 0,
                        },
                        dynamic: false,
                    },
                );
            }
        }
    } else if lower.contains("/common/countries/")
        || lower.contains("\\common\\countries\\")
        || lower.contains("/history/countries/")
        || lower.contains("\\history\\countries\\")
    {
        // Filename-based: TAG - Name.txt
        let path = Path::new(path_str);
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            if let Some(tag) = stem.split_whitespace().next() {
                if country_scanner::is_valid_tag(tag) {
                    let name = country_scanner::extract_country_name(stem);
                    new_entries.insert(
                        tag.to_string(),
                        country_scanner::CountryTag {
                            tag: tag.to_string(),
                            name,
                            path: path_str.into(),
                            range: ast::Range {
                                start_line: 0,
                                start_col: 0,
                                end_line: 0,
                                end_col: 0,
                            },
                            dynamic: false,
                        },
                    );
                }
            }
        }
    }

    retain_path!(
        scanner_data.country_tags,
        scanner_data.country_tags_file_index,
        path_str,
        new_entries
    );
}

fn update_variables(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_vars: HashMap<String, Vec<variable_scanner::Variable>> = HashMap::new();
    let mut new_arrays: HashMap<String, Vec<variable_scanner::Array>> = HashMap::new();
    let mut new_targets: HashMap<String, Vec<variable_scanner::EventTarget>> = HashMap::new();
    variable_scanner::scan_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_vars,
        &mut new_arrays,
        &mut new_targets,
    );

    // Remove old variable entries from this path, keeping others untouched.
    // Then insert new ones — DashMap entry API lets us append to a Vec value.
    scanner_data.variables.retain(|_, vec| {
        vec.retain(|v| !path_matches(v.path(), path_str));
        !vec.is_empty()
    });

    // Maintain the reverse per-path index (path → variable names) so entity_at
    // stays O(variables-in-file). The old entry is dropped and rebuilt from
    // this file's fresh declarations. Keys are normalized (see `index_key`) so
    // they match the full-scan-built index on Windows.
    scanner_data
        .variables_file_index
        .remove(&index_key(path_str));
    let mut file_keys = Vec::new();
    for (k, v) in &new_vars {
        if v.iter().any(|var| path_matches(var.path(), path_str)) {
            file_keys.push(InternedStr::from(k.as_str()));
        }
    }
    if !file_keys.is_empty() {
        scanner_data
            .variables_file_index
            .insert(index_key(path_str), file_keys);
    }

    for (k, mut v) in new_vars {
        scanner_data
            .variables
            .entry(k.into())
            .or_default()
            .append(&mut v);
    }

    // --- Arrays (same pattern as variables) ---
    scanner_data.arrays.retain(|_, vec| {
        vec.retain(|a| !path_matches(a.path(), path_str));
        !vec.is_empty()
    });
    scanner_data.arrays_file_index.remove(&index_key(path_str));
    let mut file_array_keys = Vec::new();
    for (k, v) in &new_arrays {
        if v.iter().any(|arr| path_matches(arr.path(), path_str)) {
            file_array_keys.push(InternedStr::from(k.as_str()));
        }
    }
    if !file_array_keys.is_empty() {
        scanner_data
            .arrays_file_index
            .insert(index_key(path_str), file_array_keys);
    }
    for (k, mut v) in new_arrays {
        scanner_data
            .arrays
            .entry(k.into())
            .or_default()
            .append(&mut v);
    }

    scanner_data.event_targets.retain(|_, vec| {
        vec.retain(|t| !path_matches(t.path(), path_str));
        !vec.is_empty()
    });
    for (k, mut v) in new_targets {
        scanner_data
            .event_targets
            .entry(k.into())
            .or_default()
            .append(&mut v);
    }
}

fn update_music_asset(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let ext = Path::new(path_str)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if ext == "asset" {
        let mut assets = HashMap::new();
        music_scanner::find_assets_in_entries(
            &script.entries,
            &script.source,
            path_str,
            &mut assets,
        );

        retain_path!(
            scanner_data.music_assets,
            scanner_data.music_assets_file_index,
            path_str,
            assets
        );
    } else if ext == "txt" {
        let mut stations = HashMap::new();
        let mut songs = HashMap::new();
        music_scanner::find_stations_and_songs_in_entries(
            &script.entries,
            &script.source,
            path_str,
            &mut stations,
            &mut songs,
        );

        retain_path!(
            scanner_data.music_stations,
            scanner_data.music_stations_file_index,
            path_str,
            stations
        );
        retain_path!(
            scanner_data.songs,
            scanner_data.songs_file_index,
            path_str,
            songs
        );
    }
}

fn update_sounds(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut sounds = HashMap::new();
    let mut effects = HashMap::new();
    let mut falloffs = HashMap::new();
    let mut categories = HashMap::new();
    sound_scanner::find_sound_definitions(
        &script.entries,
        &script.source,
        path_str,
        &mut sounds,
        &mut effects,
        &mut falloffs,
        &mut categories,
    );

    retain_path!(
        scanner_data.sounds,
        scanner_data.sounds_file_index,
        path_str,
        sounds
    );
    retain_path!(
        scanner_data.sound_effects,
        scanner_data.sound_effects_file_index,
        path_str,
        effects
    );
    retain_path!(
        scanner_data.falloffs,
        scanner_data.falloffs_file_index,
        path_str,
        falloffs
    );
    retain_path!(
        scanner_data.sound_categories,
        scanner_data.sound_categories_file_index,
        path_str,
        categories
    );
}

fn update_portraits(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    let path = Path::new(path_str);
    portrait_scanner::extract_portraits(&script.entries, &script.source, path, &mut new_entries);

    retain_path!(
        scanner_data.portraits,
        scanner_data.portraits_file_index,
        path_str,
        new_entries
    );
}

fn update_sprites(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    sprite_scanner::find_sprites_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.sprites,
        scanner_data.sprites_file_index,
        path_str,
        new_entries
    );
}

fn update_strategic_regions(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries: HashMap<u32, strategic_region_scanner::StrategicRegion> = HashMap::new();
    strategic_region_scanner::extract_strategic_region(
        &script.entries,
        &script.source,
        Path::new(path_str),
        &mut new_entries,
    );

    let p: &str = path_str;
    if let Some((_, old_keys)) = scanner_data
        .strategic_regions_file_index
        .remove(&index_key(p))
    {
        for key in old_keys {
            scanner_data.strategic_regions.remove(&key);
        }
    } else {
        let p_owned = p.to_owned();
        scanner_data
            .strategic_regions
            .retain(|_, v| !path_matches(v.path(), &p_owned));
    }
    let mut file_keys = Vec::with_capacity(new_entries.len());
    for (key, value) in new_entries {
        scanner_data.strategic_regions.insert(key, value);
        file_keys.push(key);
    }
    scanner_data
        .strategic_regions_file_index
        .insert(index_key(path_str), file_keys);
}

fn update_states(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries: HashMap<u32, state_scanner::State> = HashMap::new();
    state_scanner::extract_state(
        &script.entries,
        &script.source,
        Path::new(path_str),
        &mut new_entries,
    );

    let p: &str = path_str;
    if let Some((_, old_keys)) = scanner_data.states_file_index.remove(&index_key(p)) {
        for key in old_keys {
            scanner_data.states.remove(&key);
        }
    } else {
        let p_owned = p.to_owned();
        scanner_data
            .states
            .retain(|_, v| !path_matches(v.path(), &p_owned));
    }
    let mut file_keys = Vec::with_capacity(new_entries.len());
    for (key, value) in new_entries {
        scanner_data.states.insert(key, value);
        file_keys.push(key);
    }
    scanner_data
        .states_file_index
        .insert(index_key(path_str), file_keys);
}

/// Incremental refresh of `scanner_data.provinces` from definition.csv content.
///
/// Parses with the same row parser as the startup scan
/// (`province_scanner::parse_definition_csv`) so an edit+save lands in exactly
/// the state a fresh scan would produce — and never `parse_script`: csv rows
/// are line data, scripting them is O(n²). Mirrors `update_states`: scrub the
/// ids this file contributed, insert the fresh rows, record the file index.
fn update_provinces_csv(scanner_data: &ScannerData, path_str: &str, content: &str) {
    let new_entries =
        province_scanner::parse_definition_csv(content, std::path::Path::new(path_str));

    let p: &str = path_str;
    if let Some((_, old_keys)) = scanner_data.provinces_file_index.remove(&index_key(p)) {
        for key in old_keys {
            scanner_data.provinces.remove(&key);
        }
    } else {
        let p_owned = p.to_owned();
        scanner_data
            .provinces
            .retain(|_, v| !path_matches(v.path(), &p_owned));
    }
    let mut file_keys = Vec::with_capacity(new_entries.len());
    for (key, value) in new_entries {
        scanner_data.provinces.insert(key, value);
        file_keys.push(key);
    }
    scanner_data
        .provinces_file_index
        .insert(index_key(path_str), file_keys);
}

fn update_terrains(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = HashMap::new();
    terrain_scanner::extract_terrain_categories(
        &script.entries,
        &script.source,
        Path::new(path_str),
        &mut new_entries,
    );

    retain_path!(
        scanner_data.terrain_categories,
        scanner_data.terrain_categories_file_index,
        path_str,
        new_entries
    );
}

fn update_balance_of_powers(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = std::collections::HashMap::new();
    bop_scanner::extract_balance_of_powers(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );

    retain_path!(
        scanner_data.balance_of_powers,
        scanner_data.balance_of_powers_file_index,
        path_str,
        new_entries
    );
}

fn update_oobs(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut result = oob_scanner::OobScanResult {
        division_templates: std::collections::HashMap::new(),
        divisions: std::collections::HashMap::new(),
        fleets: std::collections::HashMap::new(),
    };
    oob_scanner::extract_oob_entities(&script.entries, &script.source, path_str, &mut result);
    retain_path!(
        scanner_data.oob_division_templates,
        scanner_data.oob_division_templates_file_index,
        path_str,
        result.division_templates
    );
    retain_path!(
        scanner_data.oob_fleets,
        scanner_data.oob_fleets_file_index,
        path_str,
        result.fleets
    );
}

fn update_units(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = std::collections::HashMap::new();
    unit_scanner::extract_unit_types(&script.entries, &script.source, path_str, &mut new_entries);
    retain_path!(
        scanner_data.unit_types,
        scanner_data.unit_types_file_index,
        path_str,
        new_entries
    );
}

fn update_decisions(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_entries = std::collections::HashMap::new();
    crate::scanner::decision_scanner::find_decisions_in_entries(
        &script.entries,
        &script.source,
        path_str,
        &mut new_entries,
    );
    retain_path!(
        scanner_data.decisions,
        scanner_data.decisions_file_index,
        path_str,
        new_entries
    );
}

/// Incrementally update `decision_categories` from a `categories/*.txt` file.
///
/// Unlike `decision`/`events` (whose layered values carry a `path`), the
/// category layer is `LayeredValue<()>` with no per-file path, so `retain_path!`
/// can't attribute a category to its declaring file. We keep our own reverse
/// index (file path → declared category names) and only drop a category when no
/// other indexed file still declares it.
fn update_decision_categories(scanner_data: &ScannerData, path_str: &str, script: &ast::Script) {
    let mut new_cats: Vec<InternedStr> = Vec::new();
    for entry in &script.entries {
        if let ast::Entry::Assignment(ass) = entry {
            if let ast::Value::Block(_) = &ass.value.value {
                new_cats.push(InternedStr::from(ass.key_text(&script.source)));
            }
        }
    }
    new_cats.sort();
    new_cats.dedup();

    let key_path = index_key(path_str);
    let old_cats = take_decision_categories_for_path(scanner_data, path_str);
    for old in old_cats {
        if !new_cats.contains(&old)
            && !category_still_declared_elsewhere(scanner_data, &key_path, &old)
        {
            scanner_data.decision_categories.remove(&old);
        }
    }

    for cat in &new_cats {
        if !scanner_data.decision_categories.contains_key(cat) {
            scanner_data.decision_categories.insert(
                cat.clone(),
                crate::data::layered_value::LayeredValue::new(()),
            );
        }
    }
    scanner_data
        .decision_categories_file_index
        .insert(key_path, new_cats);
}

/// Remove a `categories/*.txt` file's declared categories and update its map.
fn remove_decision_categories(scanner_data: &ScannerData, path_str: &str) {
    let key_path = index_key(path_str);
    let old_cats = take_decision_categories_for_path(scanner_data, path_str);
    for old in old_cats {
        if !category_still_declared_elsewhere(scanner_data, &key_path, &old) {
            scanner_data.decision_categories.remove(&old);
        }
    }
}

/// Remove every `decision_categories_file_index` entry matching `path_str`
/// (tolerant path match, so the full-scan seed key format needn't be byte-
/// identical to the incremental `path_str`) and return the categories those
/// entries declared.
fn take_decision_categories_for_path(
    scanner_data: &ScannerData,
    path_str: &str,
) -> Vec<InternedStr> {
    let mut hits: Vec<InternedStr> = Vec::new();
    let mut old_cats: Vec<InternedStr> = Vec::new();
    for entry in scanner_data.decision_categories_file_index.iter() {
        if path_matches(entry.key().as_ref(), path_str) {
            hits.push(entry.key().clone());
            old_cats.extend(entry.value().iter().cloned());
        }
    }
    for hit in hits {
        scanner_data.decision_categories_file_index.remove(&hit);
    }
    old_cats
}

/// Whether any file OTHER than those matching `exclude_path` still declares `cat`.
fn category_still_declared_elsewhere(
    scanner_data: &ScannerData,
    exclude_path: &InternedStr,
    cat: &InternedStr,
) -> bool {
    scanner_data
        .decision_categories_file_index
        .iter()
        .any(|e| !path_matches(e.key().as_ref(), exclude_path.as_ref()) && e.value().contains(cat))
}

/// Remove all scanner data entries originating from a given file path.
/// Used by `did_change_watched_files` when a file is deleted externally
/// (Git branch switch, file explorer rename, etc.).
pub fn remove_path_from_scanner_data(
    scanner_data: &ScannerData,
    path_str: &str,
    definitions_file: &str,
) {
    let categories = classify_file(path_str, definitions_file);

    for category in categories {
        match category {
            FileCategory::Localization => {
                remove_path!(
                    scanner_data.localization,
                    scanner_data.localization_file_index,
                    path_str
                );
            }
            FileCategory::Events => {
                // Collect the IDs this file defined BEFORE removal so we can
                // scrub them from the dependency graph (both as callers and as
                // callees) — otherwise hover "called-by / calls-ed by" data keeps
                // stale edges referencing deleted events.
                // index_key() is mandatory for ALL index reads: keys are stored
                // forward-slash normalized (windows-path-normalization-2026-08-05).
                let old_event_ids: Vec<String> = scanner_data
                    .events_file_index
                    .get(&index_key(path_str))
                    .map(|keys| keys.value().iter().map(|k| k.to_string()).collect())
                    .unwrap_or_default();
                remove_path!(
                    scanner_data.events,
                    scanner_data.events_file_index,
                    path_str
                );
                remove_path!(
                    scanner_data.event_namespaces,
                    scanner_data.event_namespaces_file_index,
                    path_str
                );
                scanner_data.event_dep_graph.remove_events(&old_event_ids);
            }
            FileCategory::ScriptedTriggers => {
                remove_path!(
                    scanner_data.scripted_triggers,
                    scanner_data.scripted_triggers_file_index,
                    path_str
                );
            }
            FileCategory::ScriptedEffects => {
                remove_path!(
                    scanner_data.scripted_effects,
                    scanner_data.scripted_effects_file_index,
                    path_str
                );
            }
            FileCategory::ScriptedLocalisation => {
                remove_path!(
                    scanner_data.scripted_locs,
                    scanner_data.scripted_locs_file_index,
                    path_str
                );
            }
            FileCategory::Achievements => {
                remove_path!(
                    scanner_data.achievements,
                    scanner_data.achievements_file_index,
                    path_str
                );
            }
            FileCategory::Modifiers => {
                remove_path!(
                    scanner_data.custom_modifiers,
                    scanner_data.custom_modifiers_file_index,
                    path_str
                );
            }
            FileCategory::Ideologies => {
                remove_path!(
                    scanner_data.ideologies,
                    scanner_data.ideologies_file_index,
                    path_str
                );
                // sub_ideologies stores (InternedStr, Range, InternedStr)
                // tuples — handle separately since tuples don't impl HasPath
                let p: &str = path_str;
                if let Some((_, old_keys)) =
                    scanner_data.sub_ideologies_file_index.remove(&index_key(p))
                {
                    for key in &old_keys {
                        let empty = match scanner_data.sub_ideologies.get_mut(key) {
                            Some(mut value) => {
                                let p_inner: &str = p;
                                value.layers_mut().retain(|v| !path_matches(&v.2, p_inner));
                                value.layers().is_empty()
                            }
                            None => false,
                        };
                        if empty {
                            scanner_data.sub_ideologies.remove(key);
                        }
                    }
                } else {
                    let p_owned = p.to_owned();
                    scanner_data.sub_ideologies.retain(|_, lv| {
                        lv.layers_mut().retain(|v| !path_matches(&v.2, &p_owned));
                        !lv.layers().is_empty()
                    });
                }
            }
            FileCategory::UnitLeaderTraits
            | FileCategory::CountryLeaderTraits
            | FileCategory::Traits => {
                remove_path!(
                    scanner_data.traits,
                    scanner_data.traits_file_index,
                    path_str
                );
            }
            FileCategory::Ideas => {
                remove_path!(scanner_data.ideas, scanner_data.ideas_file_index, path_str);
            }
            FileCategory::Characters => {
                remove_path!(
                    scanner_data.characters,
                    scanner_data.characters_file_index,
                    path_str
                );
            }
            FileCategory::Buildings => {
                remove_path!(
                    scanner_data.buildings,
                    scanner_data.buildings_file_index,
                    path_str
                );
            }
            FileCategory::Resources => {
                remove_path!(
                    scanner_data.resources,
                    scanner_data.resources_file_index,
                    path_str
                );
            }
            FileCategory::Equipments => {
                remove_path!(
                    scanner_data.equipments,
                    scanner_data.equipments_file_index,
                    path_str
                );
            }
            FileCategory::StateCategories => {
                remove_path!(
                    scanner_data.state_categories,
                    scanner_data.state_categories_file_index,
                    path_str
                );
            }
            FileCategory::Continents => {
                remove_path!(
                    scanner_data.continents,
                    scanner_data.continents_file_index,
                    path_str
                );
            }
            FileCategory::TagAliases => {
                remove_path!(
                    scanner_data.tag_aliases,
                    scanner_data.tag_aliases_file_index,
                    path_str
                );
            }
            FileCategory::Abilities => {
                remove_path!(
                    scanner_data.abilities,
                    scanner_data.abilities_file_index,
                    path_str
                );
            }
            FileCategory::Operations => {
                remove_path!(
                    scanner_data.operations,
                    scanner_data.operations_file_index,
                    path_str
                );
            }
            FileCategory::OperationPhases => {
                remove_path!(
                    scanner_data.operation_phases,
                    scanner_data.operation_phases_file_index,
                    path_str
                );
            }
            FileCategory::OperationTokens => {
                remove_path!(
                    scanner_data.operation_tokens,
                    scanner_data.operation_tokens_file_index,
                    path_str
                );
            }
            FileCategory::AiStrategyPlans => {
                remove_path!(
                    scanner_data.ai_strategy_plans,
                    scanner_data.ai_strategy_plans_file_index,
                    path_str
                );
            }
            FileCategory::AiAreas => {
                remove_path!(
                    scanner_data.ai_areas,
                    scanner_data.ai_areas_file_index,
                    path_str
                );
            }
            FileCategory::Countries => {
                remove_path!(
                    scanner_data.country_tags,
                    scanner_data.country_tags_file_index,
                    path_str
                );
            }
            FileCategory::Variables => {
                let p_owned = path_str.to_owned();
                scanner_data.variables.retain(|_, vec| {
                    vec.retain(|v| !path_matches(v.path(), &p_owned));
                    !vec.is_empty()
                });
                scanner_data.arrays.retain(|_, vec| {
                    vec.retain(|a| !path_matches(a.path(), &p_owned));
                    !vec.is_empty()
                });
                scanner_data.event_targets.retain(|_, vec| {
                    vec.retain(|t| !path_matches(t.path(), &p_owned));
                    !vec.is_empty()
                });
                scanner_data
                    .variables_file_index
                    .remove(&index_key(path_str));
                scanner_data.arrays_file_index.remove(&index_key(path_str));
            }
            FileCategory::MusicAssets => {
                let path = std::path::Path::new(path_str);
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if ext == "asset" {
                    remove_path!(
                        scanner_data.music_assets,
                        scanner_data.music_assets_file_index,
                        path_str
                    );
                } else if ext == "txt" {
                    remove_path!(
                        scanner_data.music_stations,
                        scanner_data.music_stations_file_index,
                        path_str
                    );
                    remove_path!(scanner_data.songs, scanner_data.songs_file_index, path_str);
                }
            }
            FileCategory::Sounds => {
                remove_path!(
                    scanner_data.sounds,
                    scanner_data.sounds_file_index,
                    path_str
                );
                remove_path!(
                    scanner_data.sound_effects,
                    scanner_data.sound_effects_file_index,
                    path_str
                );
                remove_path!(
                    scanner_data.falloffs,
                    scanner_data.falloffs_file_index,
                    path_str
                );
                remove_path!(
                    scanner_data.sound_categories,
                    scanner_data.sound_categories_file_index,
                    path_str
                );
            }
            FileCategory::Portraits => {
                remove_path!(
                    scanner_data.portraits,
                    scanner_data.portraits_file_index,
                    path_str
                );
            }
            FileCategory::Sprites => {
                remove_path!(
                    scanner_data.sprites,
                    scanner_data.sprites_file_index,
                    path_str
                );
            }
            FileCategory::StrategicRegions => {
                let p: &str = path_str;
                if let Some((_, old_keys)) = scanner_data
                    .strategic_regions_file_index
                    .remove(&index_key(p))
                {
                    for key in old_keys {
                        scanner_data.strategic_regions.remove(&key);
                    }
                } else {
                    let p_owned = p.to_owned();
                    scanner_data
                        .strategic_regions
                        .retain(|_, v| !path_matches(v.path(), &p_owned));
                }
            }
            FileCategory::States => {
                let p: &str = path_str;
                if let Some((_, old_keys)) = scanner_data.states_file_index.remove(&index_key(p)) {
                    for key in old_keys {
                        scanner_data.states.remove(&key);
                    }
                } else {
                    let p_owned = p.to_owned();
                    scanner_data
                        .states
                        .retain(|_, v| !path_matches(v.path(), &p_owned));
                }
            }
            FileCategory::Provinces => {
                let p: &str = path_str;
                if let Some((_, old_keys)) = scanner_data.provinces_file_index.remove(&index_key(p))
                {
                    for key in old_keys {
                        scanner_data.provinces.remove(&key);
                    }
                } else {
                    let p_owned = p.to_owned();
                    scanner_data
                        .provinces
                        .retain(|_, v| !path_matches(v.path(), &p_owned));
                }
            }
            FileCategory::Terrains => {
                remove_path!(
                    scanner_data.terrain_categories,
                    scanner_data.terrain_categories_file_index,
                    path_str
                );
            }
            FileCategory::BalanceOfPower => {
                remove_path!(
                    scanner_data.balance_of_powers,
                    scanner_data.balance_of_powers_file_index,
                    path_str
                );
            }
            FileCategory::Focuses => {
                remove_path!(
                    scanner_data.focuses,
                    scanner_data.focuses_file_index,
                    path_str
                );
            }
            FileCategory::Oob => {
                remove_path!(
                    scanner_data.oob_division_templates,
                    scanner_data.oob_division_templates_file_index,
                    path_str
                );
                remove_path!(
                    scanner_data.oob_fleets,
                    scanner_data.oob_fleets_file_index,
                    path_str
                );
            }
            FileCategory::Units => {
                remove_path!(
                    scanner_data.unit_types,
                    scanner_data.unit_types_file_index,
                    path_str
                );
            }
            FileCategory::Decisions => {
                remove_path!(
                    scanner_data.decisions,
                    scanner_data.decisions_file_index,
                    path_str
                );
            }
            FileCategory::DecisionCategories => {
                remove_decision_categories(scanner_data, path_str);
            }
            FileCategory::Technologies => {
                // Scrub the deleted file's techs from the dep graph (both as
                // callers and callees) before dropping the index.
                // index_key() is mandatory for ALL index reads: keys are stored
                // forward-slash normalized (windows-path-normalization-2026-08-05).
                let old_tech_ids: Vec<String> = scanner_data
                    .technologies_file_index
                    .get(&index_key(path_str))
                    .map(|keys| keys.value().iter().map(|k| k.to_string()).collect())
                    .unwrap_or_default();
                remove_path!(
                    scanner_data.technologies,
                    scanner_data.technologies_file_index,
                    path_str
                );
                scanner_data.tech_dep_graph.remove_techs(&old_tech_ids);
            }
            FileCategory::TechnologyTags => {
                remove_path!(
                    scanner_data.technology_tags,
                    scanner_data.technology_tags_file_index,
                    path_str
                );
            }
            FileCategory::Defines => {
                // Defines are cumulative (multiple files contribute to a single
                // defines struct). A full rescan of all remaining defines files
                // would be needed to remove a single file's contributions.
                // For now, log a message and leave as-is.
                // TODO: implement proper defines removal if needed
            }
        }
    }
}

// ---------------------------------------------------------------------------
// SECTION - Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_line_data_path_covers_tables_but_not_script() {
        // `*.csv` and the `map/*.txt` tables are data, not script.
        assert!(is_line_data_path(
            "/mod/map/definition.csv",
            "definition.csv"
        ));
        assert!(is_line_data_path(
            "/mod/map/adjacencies.csv",
            "definition.csv"
        ));
        assert!(is_line_data_path(
            "/mod/map/unitstacks.txt",
            "definition.csv"
        ));
        assert!(is_line_data_path(
            "/mod/map/supply_nodes.txt",
            "definition.csv"
        ));
        // The configured definitions name matches in any directory.
        assert!(is_line_data_path(
            "/mod/map/vars/definition.csv",
            "vars/definition.csv"
        ));
        // Case is not significant.
        assert!(is_line_data_path(
            "/mod/map/UnitStacks.TXT",
            "definition.csv"
        ));

        // Script is not line-data — including `adjacency_rules.txt`, which
        // carries `adjacency_rule = { ... }` blocks (76 braces and zero
        // semicolons in vanilla) and is parsed with `parse_script` by the full
        // scan. Classifying it as line-data is what kept it out of the
        // incremental path.
        assert!(!is_line_data_path(
            "/mod/map/adjacency_rules.txt",
            "definition.csv"
        ));
        assert!(!is_line_data_path(
            "/mod/common/scripted_effects/x.txt",
            "definition.csv"
        ));
        assert!(!is_line_data_path(
            "/mod/events/my_event.txt",
            "definition.csv"
        ));

        // An empty definitions name must not match everything
        // (`str::ends_with("")` is always true).
        assert!(!is_line_data_path("/mod/events/my_event.txt", ""));
    }

    #[test]
    fn test_line_data_path_is_not_script_parsed() {
        // Saving a line-data table must not reach `parse_script`: it is O(n²)
        // there (>200 s measured on a 10 MB `map/unitstacks.txt`), and
        // did_save / did_change_watched_files used to call the updater
        // unconditionally.
        let data = ScannerData::new();
        let script_like = "set_variable = { my_counter = 1 }\n";

        update_scanner_data_for_file(
            &data,
            "/mod/map/unitstacks.txt",
            script_like,
            "definition.csv",
        );
        assert!(
            data.variables.is_empty(),
            "a line-data path must not be parsed as script"
        );

        // Control: the same content on a script path is parsed and indexed, so
        // the assertion above cannot pass vacuously.
        update_scanner_data_for_file(
            &data,
            "/mod/common/scripted_effects/x.txt",
            script_like,
            "definition.csv",
        );
        assert!(
            !data.variables.is_empty(),
            "control path must still parse, otherwise this test proves nothing"
        );
    }

    /// Regression test: strategic-region files live under `map/strategicregions`
    /// (the path the full scan and scanner actually read), NOT
    /// `common/strategic_regions`. A mismatch here meant edits/renames/deletes of
    /// region files never refreshed the incremental strategic-region index.
    #[test]
    fn test_classify_strategic_regions_matches_engine_path() {
        let realistic = "/home/embi/mod/map/strategicregions/00_strategicregions.txt";
        let cats = classify_file(realistic, "definition.csv");
        assert!(
            cats.contains(&FileCategory::StrategicRegions),
            "map/strategicregions/*.txt should classify as StrategicRegions"
        );
    }

    /// The obsolete `common/strategic_regions` path must NOT classify as
    /// StrategicRegions — that directory doesn't exist in the engine layout.
    #[test]
    fn test_classify_old_strategic_regions_path_does_not_match() {
        let wrong = "/mod/common/strategic_regions/00_strategicregions.txt";
        let cats = classify_file(wrong, "definition.csv");
        assert!(
            !cats.contains(&FileCategory::StrategicRegions),
            "common/strategic_regions is not the engine path"
        );
    }

    /// States were the unwired registry: `history/states/*.txt` never
    /// classified, so `scanner_data.states` rotted after startup and the
    /// Tier-0 two-states check (HOM2003) read stale data.
    #[test]
    fn test_classify_states_matches_engine_path() {
        let realistic = "/home/embi/mod/history/states/38-Sweden.txt";
        let cats = classify_file(realistic, "definition.csv");
        assert!(
            cats.contains(&FileCategory::States),
            "history/states/*.txt should classify as States"
        );
    }

    /// Definition-name completion is gated on these categories: every
    /// `file_types` entry in the `definitions` table must name a real
    /// FileCategory variant, and the engine paths for those categories must
    /// classify accordingly — otherwise completion silently offers nothing
    /// (or the wrong thing) in definition files.
    #[test]
    fn test_definition_file_types_match_file_categories() {
        use crate::data::hoi4_data::lookup_definition;
        for (path, category, def_name) in [
            ("/mod/common/national_focus/focus.txt", "Focuses", "focus"),
            (
                "/mod/common/continuous_focus/palettes.txt",
                "Focuses",
                "shared_focus",
            ),
            (
                "/mod/common/technology_tags/tags.txt",
                "TechnologyTags",
                "technology_folders",
            ),
        ] {
            let cats = classify_file(path, "definition.csv");
            assert!(
                cats.iter().any(|c| c.as_str() == category),
                "{path} should classify as {category}"
            );
            let schema = lookup_definition(def_name)
                .unwrap_or_else(|| panic!("{def_name} must resolve as a definition"));
            assert!(
                schema.file_types.iter().any(|ft| ft == category),
                "{def_name}.file_types should contain {category}"
            );
        }
        // Negative control: event files are neither category, so no
        // definition name is ever offered there.
        let cats = classify_file("/mod/events/my_event.txt", "definition.csv");
        assert!(
            !cats
                .iter()
                .any(|c| c.as_str() == "Focuses" || c.as_str() == "TechnologyTags"),
            "event files must not match definition categories"
        );
    }

    /// Full add → edit → delete round-trip through the real incremental path:
    /// save populates provinces, re-save refreshes them, delete scrubs the entry.
    #[test]
    fn test_states_add_edit_delete_round_trip() {
        let data = ScannerData::new();
        let path = "/mod/history/states/38-Sweden.txt";
        update_scanner_data_for_file(
            &data,
            path,
            "state = { id = 38 provinces = { 130 131 } }",
            "definition.csv",
        );
        // NOTE: read guards must drop before the next write — DashMap
        // shard locks are not reentrant, holding `st` across an update
        // deadlocks the same thread.
        {
            let st = data.states.get(&38).expect("state indexed after save");
            assert_eq!(st.provinces, vec![130, 131]);
        }

        update_scanner_data_for_file(
            &data,
            path,
            "state = { id = 38 provinces = { 130 } }",
            "definition.csv",
        );
        {
            let st = data
                .states
                .get(&38)
                .expect("state still indexed after edit");
            assert_eq!(st.provinces, vec![130]);
        }

        remove_path_from_scanner_data(&data, path, "definition.csv");
        assert!(
            data.states.get(&38).is_none(),
            "state scrubbed after delete"
        );
    }

    /// Only the `map/default.map` definitions csv classifies as Provinces.
    /// Other map csvs (adjacencies) have numeric first columns that would
    /// parse as junk provinces, so the configured name gates classification —
    /// a hardcoded `*.csv` match would corrupt the index on every adjacency
    /// save.
    #[test]
    fn test_classify_provinces_needs_configured_name() {
        let cats = classify_file("/mod/map/definition.csv", "definition.csv");
        assert!(
            cats.contains(&FileCategory::Provinces),
            "default definitions csv must classify as Provinces"
        );
        let cats = classify_file("/mod/map/adjacencies.csv", "definition.csv");
        assert!(
            !cats.contains(&FileCategory::Provinces),
            "adjacencies.csv must never classify as Provinces"
        );
        // Custom default.map name: only that name matches.
        let cats = classify_file("/mod/map/vars/definition.csv", "vars/definition.csv");
        assert!(
            cats.contains(&FileCategory::Provinces),
            "configured custom name must classify as Provinces"
        );
        let cats = classify_file("/mod/map/definition.csv", "vars/definition.csv");
        assert!(
            !cats.contains(&FileCategory::Provinces),
            "default name must not match when default.map renames it"
        );
    }

    /// Full add → edit → delete round-trip for definition.csv through the
    /// real incremental path. Editing terrain/coastal/type on disk must be
    /// visible to rules without a restart (the HOM5005 stale-`-1` report);
    /// deleting the file must scrub its ids.
    #[test]
    fn test_provinces_add_edit_delete_round_trip() {
        let data = ScannerData::new();
        let path = "/mod/map/definition.csv";
        update_scanner_data_for_file(
            &data,
            path,
            "1;200;10;10;land;true;plains;1\n2;10;200;10;sea;false;ocean;0\n",
            "definition.csv",
        );
        {
            let p = data.provinces.get(&1).expect("province indexed after save");
            assert_eq!(p.terrain, "plains");
            assert_eq!(p.prov_type, "land");
            assert!(p.is_coastal);
            assert_eq!(p.rgb, (200, 10, 10));
            assert_eq!(p.continent, 1);
        }
        assert!(data.provinces.contains_key(&2));

        // Edit: terrain changes, province 2 goes away, province 3 appears.
        update_scanner_data_for_file(
            &data,
            path,
            "1;200;10;10;land;false;forest;1\n3;30;30;30;land;false;desert;2\n",
            "definition.csv",
        );
        {
            let p = data
                .provinces
                .get(&1)
                .expect("province still indexed after edit");
            assert_eq!(p.terrain, "forest");
            assert!(!p.is_coastal);
        }
        assert!(
            data.provinces.get(&2).is_none(),
            "removed row must be scrubbed on re-save"
        );
        {
            let p = data.provinces.get(&3).expect("added row indexed");
            assert_eq!(p.terrain, "desert");
            assert_eq!(p.continent, 2);
        }

        remove_path_from_scanner_data(&data, path, "definition.csv");
        assert!(
            data.provinces.is_empty(),
            "provinces scrubbed after csv delete"
        );
        assert!(
            data.provinces_file_index.get(&index_key(path)).is_none(),
            "file index scrubbed after csv delete"
        );
    }

    /// A definitions-csv edit marks state docs for re-validation (their
    /// HOM2002/HOM2009 checks read `ctx.provinces`); other map csvs don't.
    #[test]
    fn test_dependency_affected_prefixes_definitions_csv() {
        let affected = dependency_affected_prefixes("/mod/map/definition.csv", "definition.csv");
        assert!(
            affected.contains(&"/history/states/"),
            "definitions edit must re-validate state docs, got {affected:?}"
        );
        let affected = dependency_affected_prefixes("/mod/map/adjacencies.csv", "definition.csv");
        assert!(
            !affected.contains(&"/history/states/"),
            "adjacencies edit gives state docs no reason to re-validate, got {affected:?}"
        );
    }

    /// Site #6 of the scanner wiring checklist: an edit under
    /// `common/technologies` or `common/technology_tags` must mark consuming
    /// documents for re-validation via `dependency_affected_prefixes`, or
    /// their diagnostics go stale until each file is touched. Mirrors the
    /// orchestrator calls `scan_technologies` / `scan_technology_tags`
    /// ("common/technologies" / "common/technology_tags").
    ///
    /// Consumption direction: tech definitions reference sibling techs
    /// cross-file (`leads_to_tech`, `xor`, `dependencies`) AND reference
    /// declared categories/folders from technology_tags — so a tags edit
    /// re-validates tech docs, but a tech edit doesn't touch tag docs.
    #[test]
    fn test_dependency_affected_prefixes_technologies() {
        // Tech edit -> sibling tech docs re-validate.
        let p = "/home/embi/mod/common/technologies/infantry.txt";
        let affected = dependency_affected_prefixes(p, "definition.csv");
        assert!(
            affected.contains(&"/common/technologies/"),
            "tech file edits must re-validate /common/technologies/, got {affected:?}"
        );
        assert!(
            !affected.contains(&"/common/technology_tags/"),
            "a tech edit gives tag docs no reason to re-validate"
        );

        // The function normalizes separators internally — raw PathBuf
        // spellings must classify identically.
        let win = dependency_affected_prefixes(
            "C:\\mod\\common\\technologies\\tree.txt",
            "definition.csv",
        );
        assert!(
            win.contains(&"/common/technologies/"),
            "backslash-spelled tech paths must classify identically, got {win:?}"
        );

        // Tags edit -> tech docs re-validate (they consume the declared
        // categories/folders). The tags dir itself is NOT pushed: nothing in
        // a tags file renders from other registries' data (compare the
        // scripted_triggers arm, which also pushes only its consumers).
        let tags = "/home/embi/mod/common/technology_tags/00_technology.txt";
        let affected_tags = dependency_affected_prefixes(tags, "definition.csv");
        assert!(
            affected_tags.contains(&"/common/technologies/"),
            "tag edits must re-validate consuming /common/technologies/, got {affected_tags:?}"
        );
        assert!(
            !affected_tags.contains(&"/common/technology_tags/"),
            "tag docs have no consumer relationship to each other"
        );

        // No cross-contamination from unrelated directories.
        let ideas = dependency_affected_prefixes("/mod/common/ideas/usa.txt", "definition.csv");
        assert!(!ideas.contains(&"/common/technologies/"));
        assert!(!ideas.contains(&"/common/technology_tags/"));
    }

    /// `categories` and friends are BARE-IDENTIFIER lists. A `key = value`
    /// assignment inside such a block is malformed content — bare `yes` parses
    /// as Boolean (never reaching any String arm), and the old "tolerant"
    /// branch pushed the VALUE side of a String assignment (`foo = bar`
    /// recorded "bar"), which is never an identifier of anything. The branch
    /// was removed; this pins that assignments inside these lists contribute
    /// nothing rather than garbage.
    #[test]
    fn test_bare_list_blocks_ignore_assignments() {
        let (script, _) = parser::parse_script(
            r#"technologies = {
	tech_a = {
		categories = {
			good_category
			bad_form = other_identifier
			flag_form = yes
		}
	}
}"#,
        );
        let mut map = HashMap::new();
        technology_scanner::find_technologies_in_entries(
            &script.entries,
            &script.source,
            "t.txt",
            &mut map,
        );
        let cats = &map["tech_a"].categories;
        assert_eq!(
            cats,
            &["good_category".to_string()],
            "only bare identifiers collected; got {cats:?}"
        );
    }

    /// Decision-category declarations must classify as DecisionCategories (not
    /// fall through to Variables-only), so edits refresh the category map.
    #[test]
    fn test_classify_decision_categories_path() {
        let cat = "/mod/common/decisions/categories/eth_categories.txt";
        let cats = classify_file(cat, "definition.csv");
        assert!(cats.contains(&FileCategory::DecisionCategories));
        // A decision body file in the same dir is a Decisions file, not categories.
        let body = "/mod/common/decisions/some_decisions.txt";
        let body_cats = classify_file(body, "definition.csv");
        assert!(body_cats.contains(&FileCategory::Decisions));
        assert!(!body_cats.contains(&FileCategory::DecisionCategories));
    }

    /// update_decision_categories populates the map from a categories file;
    /// remove_decision_categories clears just that file's entries.
    #[test]
    fn test_update_remove_decision_categories() {
        let data = crate::data::scanner_data::ScannerData::new();
        let script =
            crate::parser::parser::parse_script("cat_alpha = { picture = x }\ncat_beta = { }\n").0;
        update_decision_categories(&data, "/mod/common/decisions/categories/eth.txt", &script);
        assert!(data.decision_categories.contains_key("cat_alpha"));
        assert!(data.decision_categories.contains_key("cat_beta"));

        // Re-parse dropping cat_beta -> incremental update removes it, keeps alpha.
        let script2 = crate::parser::parser::parse_script("cat_alpha = { picture = x }\n").0;
        update_decision_categories(&data, "/mod/common/decisions/categories/eth.txt", &script2);
        assert!(data.decision_categories.contains_key("cat_alpha"));
        assert!(!data.decision_categories.contains_key("cat_beta"));

        // Deleting the whole file removes the remaining category.
        remove_decision_categories(&data, "/mod/common/decisions/categories/eth.txt");
        assert!(!data.decision_categories.contains_key("cat_alpha"));
    }

    /// Both engine focus dirs must classify as Focuses so edits refresh the
    /// focus map incrementally — the full scan (orchestrator.rs::scan_focuses)
    /// reads BOTH common/national_focus and common/continuous_focus.
    #[test]
    fn test_classify_focus_paths() {
        let nf = "/mod/common/national_focus/finland.txt";
        let cats = classify_file(nf, "definition.csv");
        assert!(
            cats.contains(&FileCategory::Focuses),
            "common/national_focus/*.txt should classify as Focuses"
        );

        let cf = "/mod/common/continuous_focus/generic.txt";
        let cats_cf = classify_file(cf, "definition.csv");
        assert!(
            cats_cf.contains(&FileCategory::Focuses),
            "common/continuous_focus/*.txt should classify as Focuses"
        );
    }

    /// Continuous-focus palettes nest `focus = { id = ... }` inside
    /// `continuous_focus_palette = { ... }`; the incremental update must
    /// extract them (same recursion the full scan uses) and remove them on
    /// file deletion.
    #[test]
    fn test_update_focuses_continuous_palette() {
        let data = crate::data::scanner_data::ScannerData::new();
        let path = "/mod/common/continuous_focus/generic.txt";
        let script = crate::parser::parser::parse_script(
            "continuous_focus_palette = {\n\
             \tid = generic_focus\n\
             \tfocus = {\n\
             \t\tid = DEN_continuous_focus\n\
             \t}\n\
             }\n",
        )
        .0;
        update_focuses(&data, path, &script);
        assert!(
            data.focuses.contains_key("DEN_continuous_focus"),
            "nested focus inside continuous_focus_palette must be extracted"
        );
        assert_eq!(data.focuses_file_index.get(path).unwrap().value().len(), 1);

        // Deleting the file removes the focus.
        remove_path!(data.focuses, data.focuses_file_index, path);
        assert!(!data.focuses.contains_key("DEN_continuous_focus"));
    }

    /// Minimal layer type for the priority test.
    struct TestLayer {
        path: String,
        name: &'static str,
    }
    impl HasPath for TestLayer {
        fn path(&self) -> &str {
            &self.path
        }
    }

    /// Windows path-separator regression: stored layer paths (backslash form
    /// from the full scan) must match re-scan paths (forward-slash form from
    /// `Uri::to_file_path()`) so incremental updates remove the old layer
    /// instead of stacking a duplicate.
    #[test]
    fn test_path_matches_windows_separators() {
        assert!(path_matches(r"C:\mod\events\x.txt", "C:/mod/events/x.txt"));
        assert!(path_matches("C:/mod/events/x.txt", r"C:\mod\events\x.txt"));
        assert!(!path_matches(r"C:\mod\events\x.txt", "C:/mod/events/y.txt"));
        assert!(!path_matches(
            r"C:\mod\events\x2.txt",
            "C:/mod/events/x.txt"
        ));
        // Relative stored paths still match an absolute target.
        assert!(path_matches("./events/x.txt", "C:/mod/events/x.txt"));
    }

    /// End-to-end Windows regression: a layer stored with a backslash path
    /// (full-scan spelling) must be REPLACED, not duplicated, when the same
    /// file is re-scanned with a forward-slash path (to_file_path spelling),
    /// and the reverse index must let both spellings remove it.
    ///
    /// NOTE: this test deliberately does NOT touch the global `SCAN_ROOTS`
    /// (which `test_retain_path_preserves_layer_priority` owns). Tests run in
    /// parallel; writing the global here races that test. The assertions below
    /// hold under any roots value: the paths match no root, so
    /// `layer_insert_index` falls back to top-push, which is exactly what a
    /// single-layer map needs.
    #[test]
    fn test_retain_path_windows_separators() {
        let map: dashmap::DashMap<
            InternedStr,
            crate::data::layered_value::LayeredValue<TestLayer>,
        > = dashmap::DashMap::new();
        let index: dashmap::DashMap<InternedStr, Vec<InternedStr>> = dashmap::DashMap::new();

        // Initial scan stores a backslash path (Windows PathBuf form).
        let mut first = HashMap::new();
        first.insert(
            "evt".to_string(),
            TestLayer {
                path: r"C:\mod\events\x.txt".into(),
                name: "v1",
            },
        );
        retain_path!(map, index, r"C:\mod\events\x.txt", first);
        assert_eq!(map.get("evt").unwrap().layers().len(), 1);

        // Re-scan arrives with a forward-slash path (ls-types to_file_path form).
        let mut second = HashMap::new();
        second.insert(
            "evt".to_string(),
            TestLayer {
                path: "C:/mod/events/x.txt".into(),
                name: "v2",
            },
        );
        retain_path!(map, index, "C:/mod/events/x.txt", second);
        assert_eq!(
            map.get("evt").unwrap().layers().len(),
            1,
            "old layer must be replaced, not stacked"
        );
        assert_eq!(map.get("evt").unwrap().resolve().name, "v2");

        // Deleting via the other spelling also removes it.
        remove_path!(map, index, "C:/mod/events/x.txt");
        assert!(!map.contains_key("evt"));
    }

    /// Regression for the retain_path! priority bug: re-scanning a file from a
    /// LOWER-priority root (dependency sub-mod) must re-insert its layer in the
    /// correct priority slot — between vanilla and the workspace layer — NOT
    /// on top. Before the fix, `push` put the re-scanned layer at the highest
    /// priority, so editing a sub-mod file mid-session changed which entity
    /// `resolve()` returned until the next full scan.
    #[test]
    fn test_retain_path_preserves_layer_priority() {
        set_scan_roots(vec![
            PathBuf::from("/vanilla"),
            PathBuf::from("/mod/dep"),
            PathBuf::from("/mod/workspace"),
        ]);

        let map: dashmap::DashMap<
            InternedStr,
            crate::data::layered_value::LayeredValue<TestLayer>,
        > = dashmap::DashMap::new();
        let index: dashmap::DashMap<InternedStr, Vec<InternedStr>> = dashmap::DashMap::new();

        // 1. Workspace (highest priority) declares the key first.
        let mut ws = HashMap::new();
        ws.insert(
            "shared_key".to_string(),
            TestLayer {
                path: "/mod/workspace/common/x.txt".into(),
                name: "workspace",
            },
        );
        retain_path!(map, index, "/mod/workspace/common/x.txt", ws);
        assert_eq!(map.get("shared_key").unwrap().resolve().name, "workspace");

        // 2. Vanilla (lowest) declares the same key — must land BELOW workspace.
        let mut van = HashMap::new();
        van.insert(
            "shared_key".to_string(),
            TestLayer {
                path: "/vanilla/common/x.txt".into(),
                name: "vanilla",
            },
        );
        retain_path!(map, index, "/vanilla/common/x.txt", van);
        let names: Vec<&str> = map
            .get("shared_key")
            .unwrap()
            .layers()
            .iter()
            .map(|l| l.name)
            .collect();
        assert_eq!(names, vec!["vanilla", "workspace"]);
        assert_eq!(map.get("shared_key").unwrap().resolve().name, "workspace");

        // 3. Dependency mod (middle priority) re-scan — must land BETWEEN
        //    vanilla and workspace, not on top.
        let mut dep = HashMap::new();
        dep.insert(
            "shared_key".to_string(),
            TestLayer {
                path: "/mod/dep/common/x.txt".into(),
                name: "dependency",
            },
        );
        retain_path!(map, index, "/mod/dep/common/x.txt", dep);
        let names: Vec<&str> = map
            .get("shared_key")
            .unwrap()
            .layers()
            .iter()
            .map(|l| l.name)
            .collect();
        assert_eq!(names, vec!["vanilla", "dependency", "workspace"]);
        assert_eq!(
            map.get("shared_key").unwrap().resolve().name,
            "workspace",
            "re-scanning a lower-priority sub-mod file must not promote it above the workspace layer"
        );

        // Re-scanning the WORKSPACE file (highest priority) still lands on top.
        let mut ws2 = HashMap::new();
        ws2.insert(
            "shared_key".to_string(),
            TestLayer {
                path: "/mod/workspace/common/x.txt".into(),
                name: "workspace_v2",
            },
        );
        retain_path!(map, index, "/mod/workspace/common/x.txt", ws2);
        assert_eq!(
            map.get("shared_key").unwrap().resolve().name,
            "workspace_v2"
        );

        // Same rule for the tuple-valued `sub_ideologies` map, which goes through
        // the 5-arg form of the macro. That map used to be a hand-rolled copy
        // calling `push`, so re-scanning a dependency file promoted its
        // sub-ideology over the workspace layer until a full rescan.
        let data = crate::data::scanner_data::ScannerData::new();
        let ideology_text =
            |sub: &str| format!("ideologies = {{ fascism = {{ types = {{ {sub} = {{ }} }} }} }}");
        let (ws_script, _) = crate::parser::parser::parse_script(&ideology_text("nazism"));
        update_ideologies(&data, "/mod/workspace/common/ideologies/x.txt", &ws_script);
        let resolve_sub = |d: &crate::data::scanner_data::ScannerData| -> String {
            d.sub_ideologies
                .get("nazism")
                .expect("sub-ideology present")
                .resolve()
                .2
                .to_string()
        };
        assert_eq!(resolve_sub(&data), "/mod/workspace/common/ideologies/x.txt");

        let (dep_script, _) = crate::parser::parser::parse_script(&ideology_text("nazism"));
        update_ideologies(&data, "/mod/dep/common/ideologies/x.txt", &dep_script);
        assert_eq!(
            resolve_sub(&data),
            "/mod/workspace/common/ideologies/x.txt",
            "a re-scanned dependency file must not outrank the workspace layer"
        );
        assert_eq!(data.sub_ideologies.get("nazism").unwrap().layers().len(), 2);

        // A second re-scan of the dependency file replaces its layer in place.
        update_ideologies(&data, "/mod/dep/common/ideologies/x.txt", &dep_script);
        assert_eq!(data.sub_ideologies.get("nazism").unwrap().layers().len(), 2);
        assert_eq!(resolve_sub(&data), "/mod/workspace/common/ideologies/x.txt");

        set_scan_roots(Vec::new());
    }
}

// ---------------------------------------------------------------------------
// !SECTION
// ---------------------------------------------------------------------------

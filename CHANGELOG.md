# 📝 Changelog

All changes to the **Hearts of Modding** extension will be documented in this file.

| ℹ️ | If the last version here is not released yet, it's still in development. |
|----|:-------------------------------------------------------------------------|

| ℹ️ | All release dates are provided in the UTC+03:00 (MSK) time zone. |
|----|:-----------------------------------------------------------------|

## [v1.0.0] - 2027-01-02

> happy late new year!

### ✨ Added

- **Code folding for script, localization and map CSV files.**

- **Expand Selection (Shift+Alt+Right/Left Arrow) now follows the mod file structure.**

- **Occurrences of the symbol under the cursor are highlighted in the current file.**

- **Document links for localization keys, sprites and textures.**

- **Parameter hints while editing documented blocks.**

- **Localization previews beside localization keys in script files.**

- **File-local `@name` constants show their value at each use.**

- **Inlay hints are individually toggleable.** `hoi4.inlayHints.ideaPicturePrefix`, `hoi4.inlayHints.localizationPreviews`, `hoi4.inlayHints.missingLocalization`, `hoi4.inlayHints.constantValues` and `hoi4.inlayHints.translationReference` switch each hint family on or off and apply immediately.

- **Ideology definitions are now validated, hovered and completed.**

- **Ideology fields highlight and describe themselves.** Keys such as `color`, `war_impact_on_world_tension` and the `ai_*` flags show as documented fields with hover text, and the missing rule, modifier-block, sub-ideology and AI keys now highlight instead of staying plain text.

- **Intelligence operations are now validated.** Unknown keys, missing `days`, `operatives`, `network_strength` or `phases`, and wrong value types or ranges in `common/operations/*.txt` are reported as HOM3028 to HOM3032. Phase names are checked against `common/operation_phases/` and token names against `common/operation_tokens/`.

- **Country modifiers are now checked for `supply_factor`.** A national spirit, decision modifier, country leader trait or ideology modifier that uses `supply_factor` reports HOM3033: the key is a no-op at country scope; use `supply_consumption_factor` instead and invert the value. A quick fix performs the rename and sign inversion, and a file-wide action replaces all such usages when the file has more than one.

- **Operation definitions, phases and tokens now highlight and hover.** Hovering an operation lists its duration, operatives, network strength, risk chance, phases and tokens, and hovering a phase or token shows where it is defined.

- **Script files can now be formatted with Format Document.** Turn on `hoi4.formatting.script.enabled` to indent with tabs, put single spaces around operators, collapse repeated blank lines and end the file with one newline. Comments, strings and values are never changed, and a file with parse errors is left alone.

- **Mod descriptors are now validated.** Unknown keys, missing `name` / `supported_version` (and `path` in a launcher `.mod`), a malformed `supported_version`, duplicate `replace_path` entries, a duplicate scalar key and a launcher `path` with backslashes or non-ASCII characters report HOM7001 to HOM7007. `.mod` files are now recognised by the extension too.

- **Localisation strings are now checked for an unbalanced `$`, placeholder text and common misspellings.** A localisation file whose name does not end with `_l_<lang>.yml` for its language folder is also reported. The spelling hints run on English files only, and a missing localisation key now offers a quick fix that adds the key to `localisation/english/zz_hom_generated_l_english.yml`.

- **New commands `hom-lsp loc-report` and `hom-lsp loc-sync`.** `loc-report` prints each language's coverage against the English keys (text or `--json`); `loc-sync` writes the missing keys into `localisation/<lang>/zz_sync_l_<lang>.yml` with the English text as placeholder (BOM included, `--dry-run` to preview), and will not overwrite a file it did not generate.

- **Inline suppression with `# hom-ignore` comments.** Put `# hom-ignore HOMxxxx` on a line, or `# hom-ignore-next-line HOMxxxx` on the line above, to hide the listed diagnostics there. A bare `# hom-ignore` hides every diagnostic on its line. Diagnostics with no code (styling, localization text) are hidden by specifying no codes.

- **Diagnostics can be explained from the editor or the command line.** A diagnostic now offers an `Explain HOMxxx` code action that shows the code's meaning, and `hom-lsp explain HOMxxx` prints the same description.

- **`hom-lsp analyze` can filter diagnostics.** New flags `--min-severity`, `--fail-on`, `--ignore-code` (repeatable), `--baseline` and `--write-baseline` let a script hide known findings or fail only on a severity level.

- **Entries from the game's `error.log` now appear as diagnostics on the files they point at.** The log is found automatically in the game's user folder, parsed with the engine's line shapes, and published under the `HOI4 error.log` source with `errorlog/<category>` codes next to the extension's own diagnostics; `hoi4.errorLog.enabled` turns it off. A status bar counter shows the error and warning totals while the game writes to the log.

- **New command `hom-lsp errlog`.** It reads the game's `error.log` (or a path you pass), counts entries by category and lists the most frequent messages, with `--json` and `--top N`.

### 🩹 Fixed

- **Hovering a sprite no longer repeats its definition location.** Hover tooltips show definition locations as workspace-relative `path:line` links like the document link tooltips, and the sprite hover leaves the location to the link tooltip instead of printing it twice.

- **A state category, resource or building name that differs from its definition only in letter case now shows a HINT (HOM5020) instead of an unknown-name warning.**

- **The dynamic country tag warnings no longer share their codes with the state category and resource checks (HOM4007, HOM4008).**

- **The `limit` inside `set_state_province_controller` is now checked on the old controller of each province.** Country triggers in it, such as `is_ally_with`, no longer report HOM004 when the effect is called from a state.

- **A per-character trigger iterator now checks its body on the character it iterates.** Character triggers such as `has_scientist_level` no longer report HOM004 inside `any_scientist`, `any_active_scientist` and the `all_*` variants.

- **`can_guarantee_other_ideologies` inside an ideology's `rules` block no longer reports HOM004.** The whole `rules` block is treated as a modifier bag like an idea's `rule` block.

- **`FROM.FROM` inside an operation's effect blocks is now the selected state.** State-only effects such as `add_resistance_target` no longer report HOM004 in `common/operations/*.txt`.

- **Changing `hoi4.validator.ignoreFiles` or `hoi4.validator.ignoreLocalization` while the editor is open now behaves like startup.** A pattern with literal parentheses, brackets or braces, such as `event (copy)`, could stop ignoring its file after a live settings change until the extension reloaded.

- **A file whose last block is missing its closing brace no longer reports false HOM001 errors when the comments after it contain accented or non-ASCII characters.** The same fault could drop characters from the entry after an error line or a stray `}`, and could make a localisation file with a non-ASCII comment line before its header parse as empty.

## [v0.35.0] - 2026-12-14

### ✨ Added

- **Field documentation for ideas, characters, order-of-battle units and state history.** Keys like `picture`, `portraits`, `division_names_group` and `victory_points` now highlight as documented fields of their block and describe themselves on hover.

- **An idea's `picture` value now highlights as the sprite it loads.**

- **The implicit `GFX_idea_` prefix on an idea picture is drawn as an inlay hint.** A bare name shows the prefix in front of it without editing the file, and `editor.inlayHints.enabled` turns the hint off.

- **An `on_actions` hook whose effect is not wrapped in `effect = { ... }` is now reported as HOM6007.** The engine logs `Unexpected token` for the bare effect and drops the whole file, so no hook in it fires, and the editor used to stay silent.

### 🔧 Changed

- **HOM002a on an idea picture now names the prefix rule.** The message says the value is loaded as `GFX_idea_<value>` and that the raw name is never tried, so `picture = GFX_something` reads as the miss it is.

- **HOM2001 (VP province not being in the state's province list) is now a warning rather than a hint, and now mentions which state the province belongs to.**

### 🩹 Fixed

- **HOM2001: A victory point that names a province outside its state is now reported for every entry, not only the last one.**

- **`naval_base` now highlights like every other building in a state's `buildings = { }` block, while inside a fleet it is the documented home-port field.** The name was a hardcoded Order-of-Battle keyword, so that meaning took priority everywhere and it did not match `naval_headquarters` in the same block.

- **Localization files with Japanese or Russian text in square brackets no longer stop being checked.** Text such as `[未割り当て]` or `[не назначено]` could make the validator fail on that file and leave it with no diagnostics at all.

- **A localization value ending in a backslash no longer swallows the next entry.** The closing quote was treated as escaped, so the value took in its quote, the newline and the following key.

- **Completion and scope checks inside iterator blocks now use the block's own scope.** Inside `any_other_country` in a state context, completions offered state triggers instead of country ones. No more HOM004 on `unit_leader_event` fired from a character block, `character_list_tooltip` limits, `any_operative_leader` bodies, collection-element iterators, or `any_country_with_core`.

- **Renaming a definition such as an idea id no longer blanks its highlighting until you switch tabs and back.**

- **Definitions that exist only in an unsaved buffer now appear in completion.**

- **An array loop now checks its body in the array's element scope.** State effects and triggers inside `for_each_scope_loop`, `random_scope_in_array`, `any_of_scopes` and `all_of_scopes` over a state array no longer report HOM004, and hover and completion inside the loop use the same scope.

- **The `limit` inside `teleport_armies` is now checked on the army owner.** Country triggers in it, such as `original_tag` and `has_war_with`, no longer report HOM004 when the effect is called from a state.

- **`FROM.FROM` inside `on_state_control_changed` now checks as a state.** State effects and triggers there, such as `set_compliance` and `is_owned_by`, no longer report HOM004.

## [v0.34.1] - 2026-12-13

### 🩹 Fixed

- **Problems from a file a branch switch deleted no longer stick in the Problems panel after you close the tab.**

- **Files a branch switch adds or edits get their Problems without being opened first.**

- **Equipment-bonus blocks no longer report their contents as Country-scope triggers.** The `bonus = { <equipment group> = { ... } }` body of `add_equipment_bonus` is keyed by equipment groups and holds equipment stats, so group and stat names that double as Unit-scope triggers (`armor`, `hardness`) were reported as scope mismatches in focus rewards and special projects. The block is now treated as a modifier bag, like the idea-side `equipment_bonus`.

### 🧹 Internal

- **Bumped extension dependencies:**

  - Dev dependencies:
    - `eslint` v10.15.0 -> v10.17.0
    - `@stylistic/eslint-plugin` v5.10.0 -> v6.1.0
    - `typescript-eslint` v8.72.1 -> v8.75.0
    - `globals` v17.14.0 -> v17.15.0
  - Individual `package-lock.json` bumps:
    - `cross-spawn` v7.0.6 -> v7.1.2 (addresses: [CVE-2026-137197](https://github.com/advisories/GHSA-w3gc-668g-rf8f), [CVE-2026-137198](https://github.com/advisories/GHSA-m6qr-m48x-3xhh), [CVE-2026-137199](https://github.com/advisories/GHSA-ghv9-86vm-4v8m))

- **Bumped LSP dependencies:**

  - `tokio` v1.54.1 -> v1.54.2
  - `serde` v1.0.229 -> v1.0.230
  - `serde_json` v1.0.154 -> v1.0.157 (addresses: [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html), [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html), [RUSTSEC-2026-0659](https://rustsec.org/advisories/RUSTSEC-2026-0659.html))
  - `sysinfo` v0.40.4 -> v0.40.5
  - `rustc-hash` v2.1.3 -> v2.1.4
  - `tikv-jemallocator` v0.7.0 -> v0.8.0 (bundled jemalloc 5.4.0)

## [v0.34.0] - 2026-11-19

### ✨ Added

- **Equipment names are indexed.** Go to definition, find references, rename and hover work on equipment in `equipment_bonus`, `has_equipment`, `send_equipment`, `add_equipment_to_stockpile` and `create_equipment_variant`.

- **Equipment definitions and bonus blocks highlight, hover and complete**, including inside `add_equipment_bonus`.

- **Completion inside an equipment block offers only what belongs there**, instead of every trigger and effect in the game.

- **Keys the engine builds from data now highlight.** `remove_trigger` and `custom_modifier_tooltip` read as block keywords, custom modifier tokens from `common/modifier_definitions` are recognised, and generated modifiers such as `temporary_state_resource_iron` or `modifier_army_sub_unit_cavalry_attack_factor` colour for a mod's own resources and sub-units, not just vanilla's.

- **Leader trait bodies highlight, hover and complete.** Traits in `common/country_leader` and `common/unit_leader` are documented now.

- **Leader role blocks complete their keys.** `corps_commander`, `field_marshal`, `navy_leader` and `country_leader` list what each block accepts.

- **New diagnostic `HOM1005`:** a leader role block that sets a stat belonging to a different role, such as `planning_skill` on an admiral.

- **`hom-lsp analyze <file>` checks one file without an editor.** Readable report or `--json`, `--tokens` for the semantic tokens, `--game` to point at an install. Exit code 0 means clean, 1 means diagnostics, 2 means the file could not be analysed.

### 🩹 Fixed

- **`has_trait` inside `start_civil_war` is no longer reported.**

- **Dynamic modifier conditions are no longer reported as out of scope.** `enable` and `remove_trigger` run in whichever scope the modifier was added to, and the definition does not say which.

- **Unit stats inside a technology's sub-unit blocks are no longer reported.** A technology can key a block by the sub-unit it improves (`motorized = { hardness = 1.0 }`), and the stats inside belong to that sub-unit.

- **`PREV` inside a `limit` is no longer reported as the wrong scope.**

- **A leader role grant no longer flags its own stat keys.**

- **`complete_tooltip` no longer flags the effects it lists.**

- **A leader trait whose id is also a character id no longer reports its own modifiers.**

- **Modifiers that vanilla uses are documented**, so they highlight and hover instead of showing as unknown.

- **A decision that can never be selected is no longer told it does nothing.**

### 🧹 Internal

- **Bumped extension dev dependencies:** `vsce` v4.1.0 -> v4.1.1, `eslint` v10.14.0 -> v10.15.0.

- **Bumped LSP dependencies:** `regex` 1.13.1 -> 1.13.2, `sysinfo` 0.40.1 -> 0.40.4, `arc-swap` 1.9.3 -> 1.9.5, `smallvec` 1.16.4 -> 1.16.6.

## [v0.33.0] - 2026-11-17

> A sweep of the entire vanilla script corpus: all 8,347 files driven through the real
> language server over stdio, in both diagnostic and semantic-token mode. On a clean,
> unmodified install the diagnostics went from **693,741 to 2,810** (−99.6%), and every
> surviving diagnostic was read by hand and classified as a real vanilla defect or a
> documented limitation. Nothing here was silenced to make a number smaller.

### ✨ Added

- **`Scope::ScriptedLocalisation`, for the polymorphic definition family that produced 536,141 diagnostics on its own.** `common/scripted_localisation/*.txt` definitions are evaluated in whatever scope the caller uses, so validating them against the file's initial scope was always wrong. They now resolve to a structural scope that defers to the caller, the way `Scope::ScriptedEffect` already did.

- **`HOM4006`, for a texture a `.gfx` file references but the install does not ship.** Vanilla DLC `.gfx` files reference textures that are genuinely absent (`gfx/interface/ideas/idea_roman_dmowski.dds` exists nowhere in the install), and the old code reported these with no code at all, so they could not be filtered or searched. 275 of them are now a named diagnostic.

- **The overloaded `HOM002` is split into `HOM002a`–`HOM002g`** — sprite, country tag, trait, ideology, ability, sound and province. One code covering seven unrelated entity kinds meant a user could not tell which of them a message referred to, and could not suppress one without suppressing all seven.

- **`vanilla_scope_families.rs`, 14 tests with negative controls.** Every scope family resolved by this release is covered by a fixture taken from vanilla and by a control that fails if the resolution is widened too far. Reverting any single branch makes its fixture fail.

### 🩹 Fixed

- **`HOM005` "Missing localization key": 110,446 → 152.** The check fired on files that are not script at all — `.gui` property names (`text = "atk_flag"` inside a UI type definition), `.gfx` and `.asset` data, `game_rules`, and event `title`/`desc` keys that `HOM3018`/`HOM3019` already own. The 152 survivors are genuine: keys that no localisation file in the install defines.

- **The localisation string linter is silent on clean vanilla: `unnecessary_version` 2,378 → 0, `dangling_color_reset` 1,929 → 0, `unescaped_quote` 445 → 0, `unclosed_color_code` 56 → 0, `unknown_loc_formatter` 5 → 0, `invalid_var_format` 77 → 7.** The seven survivors are real malformed strings in shipped files, including a fullwidth `｜` used as a formatter separator.

- **`invalid_loc_scope` 8,084 → 693, by teaching the checker real HOI4 forms rather than widening its allow-list.** It now understands `event_target:`, `?event_target:` and `global_event_target:` prefixes, and recognises character IDs and saved event targets as valid scope roots. The 693 that remain are names the checker cannot resolve statically — dynamic targets saved at runtime, and scripted-localisation names — and are reported rather than guessed at.

- **Sprites and textures from DLC roots are visible to the scanner.** Only the top-level `interface/` tree was walked, so all 53 DLC interface directories were invisible and every sprite they define read as undefined: `HOM4001` 2,844 → 68, and the ~8,492 texture diagnostics that carried no code at all dropped to 10.

- **`HOM004` scope mismatches: 557,091 → 693.** The definition families were resolved to their real structural scopes rather than to their file's initial scope: `common/scripted_localisation` (see above), `history/units/` order-of-battle files (Country scripts: 6,844 assignments), `unit_leader_event` and `operative_leader_event` bodies (Country), and event definitions, which no longer push a scope at all.

- **The parser accepts the script vanilla actually ships.** `;` is a statement terminator in `.gui` and `.gfx`; `§` is a valid identifier character; a nested `id` inside an event is no longer mistaken for the event's own id; `name` inside an `instance` block is no longer a duplicate key; ideology references are case-insensitive and `@`-prefixed values are treated as dynamic; `common/scientist_traits/` is scanned; and the `-1` sentinel row in `adjacencies.csv` is skipped instead of being read as a province.

- **Scattered single-rule false positives.** `HOM9001` (203 → 1) no longer reads `randomize_variable` as a variable read and no longer rejects a correctly scoped array prefix; `HOM3017` (748 → 273) no longer hints on first-party `news_event`s; `HOM3006` no longer flags a division template defined in another file in the same OOB; `HOM2007` no longer ingests `adjacencies.csv` and clobbers the coastal flag; `HOM3013` no longer fires on option blocks that are legitimately empty.

- **Structural scopes for the remaining definition families.** Equipment and hull bodies hold stat keys (`build_cost_ic`, `repair_speed_factor`, `max_strength`) and resolve as property bags; `common/combat_tactics.txt` bodies evaluate in a combined country-and-combatant context, which the engine states in its own comment and which is now modelled explicitly as `Combatant` rather than skipped; profile-picture definitions are data, not script.

- **A state-targeted decision's `target_trigger` keeps country scope; the candidate state is `FROM`.** Vanilla writes `owns_state = FROM` and `has_completed_focus` inside it, both country triggers, so treating the block as state-scoped reported correct script as broken. `target_root_trigger` was already country-scoped and stays that way.

- **Semantic tokens land in the right columns on non-ASCII localisation keys.** The localisation token path mixed byte offsets with UTF-16 columns, so every token after a non-ASCII character was shifted. The range path also tokenised the whole file and then filtered to the requested range; it now tokenises only the range, which matters on the 948,508-line scripted-localisation files.

- **Files with no dedicated scanner get keyword tokens instead of none.** Assignment keys in families without a scanner emitted no keyword token at all; they now fall back to keyword/property tokens derived from the scanned data rather than a hand-maintained allow-list.

- **Static modifiers get hover text.** `hover_handler.rs` had no `MODIFIERS` branch, so a documented static modifier showed nothing — 68 of the 80 most frequent hover misses across the corpus were exactly this. Hover also now names the scopes a modifier applies to, and the scope keywords (`ROOT`, `FROM`, `PREV`, `THIS`, `OWNER`, `CONTROLLER`, `OVERLORD`, `FACTION_LEADER`) explain themselves.

- **Twelve high-frequency entities had empty descriptions** (`hidden_effect`, `random`, `promote_leader`, `set_temp_variable`, `random_list`, `for_each_scope_loop`, …) and 9 of the 25 scope variants had no documentation at all. Filled from verified vanilla usage; nothing was invented for an entity whose behaviour was not confirmed against shipped script.

- **Strategic region weather keys no longer flag as `HOM004`.** A strategic region's `weather = { period = { ... } }` block carries weather properties (`temperature`, `no_phenomenon`, `rain_light`, `rain_heavy`, `snow`, `blizzard`, `arctic_water`, `mud`, `sandstorm`, `min_snow_level`, `between`), none of which are triggers or effects. `temperature` is also registered as a Unit-scope trigger, so the enclosing Strategic Region scope made every one of these report "is not valid in Strategic Region scope. Expected scopes: Unit". The `weather` and `period` blocks now resolve as `ModifierBag` (validation skipped) inside strategic region files, matching how modifier and equipment-bonus blocks are already handled. Covered by `strategic_region_scope.rs`; reverting the branch makes `temperature` reappear as a mismatch.

- **History country files no longer flag their top-level effects as `HOM004`.** `initial_scope_for_uri` had no branch for `/history/countries/`, so those files started in Global scope and every `capital`, `set_country_flag`, `oob`, `set_technology`, `add_ideas`, `set_politics`, `recruit_character`, … reported "is not valid in Global scope". They now start in Country scope, matching the engine. Test on a representative effect list; reverting the branch reproduces the mismatches. `history/states/` and `history/general/` are left at the default; `history/units/` is resolved separately, above.

## [v0.32.0] - 2026-11-05

### ✨ Added

- **Non-ASCII file name validation (HOM6006).** File names under `common/`, `events/`, `history/` and `map/` (the files the game's `checksum_manifest.txt` covers) now warn when they contain non-ASCII characters. The multiplayer checksum hashes file names, and Windows and Linux encode non-ASCII names differently, so players on different systems compute different checksums and cannot join the same session. Rename the file to ASCII; in-game names come from localisation.

### 🩹 Fixed

- **A missing server binary now reports the reason instead of failing inside the language client.** The branch logged "No server binary found" and then built a language client against a path that does not exist and awaited `start()`, so the only user-visible result was an extension with no language features and no explanation. It now stops before the client is created and shows an error message with a Show Log button.

- **The styling and memory-usage toggles write workspace settings instead of global ones.** Both called `update('enabled', …, true)`, the deprecated boolean form of `ConfigurationTarget.Global`, so enabling styling checks in one workspace enabled them in every other window. They now write `Workspace`, matching the scope-validation toggle. The game path command keeps global scope, which is the right level for a machine path, and now passes `ConfigurationTarget.Global` explicitly.

- **Hover, go to definition, references and completion resolve scope inside `random_list` and `state_target` decisions the way validation does.** Those call sites built a `ScopeCtx` with both context flags false, so a `random_list` weight (`10 = { … }`) pushed State scope, and `FROM` inside a decision carrying `state_target` resolved to Country, which made the state triggers under it look wrong in hover while validation accepted them. The cursor walkers now compute the flags from the block they descend into, sharing `is_weight_block_key` and `block_targets_state` with the validation walker, and the five literals are gone in favor of `ScopeCtx::new`. Tests cover both symptoms, both controls (a numeric key outside a weight block still resolves as State, `FROM` without `state_target` stays Country) and the completion walker.

- **`winning_files_in` no longer collects sibling directories that share a name prefix.** The filter also matched `rel_path.starts_with(prefix)`, so `map` returned files under `map_modes/` and `common/ideas` returned `common/ideas_extra/`. Only the exact key and the `prefix/` subtree match now, and an empty prefix still means every winning file, which the variable scan depends on. The test covers both collision pairs and the empty prefix; restoring the old arm puts both `map` files in the result.

- **Re-scanning a lower-priority file no longer promotes its sub-ideology over the mod that overrides it.** `update_ideologies` inserted `sub_ideologies` layers with `push`, which appends at the highest-priority end, so editing a vanilla or dependency file moved its definition to the top for the rest of the session while the ideology map itself kept its order. The sub-ideology map now goes through the same priority-aware `retain_path!` form as every other layered registry, with a path accessor for its `(ideology, range, path)` tuples, and the hand-rolled copy of the macro is gone. The layer-priority regression test now covers this: a workspace sub-ideology stays resolved after a dependency file with the same name is rescanned, and after that file is rescanned a second time.

- **A workspace scan no longer overwrites an open file's Problems with its disk state.** Phase 3 published every file the scan validated, including documents open in the editor, so a file with unsaved edits showed the diagnostics of its saved version: a fix made but not yet saved reappeared as an error, and an unsaved mistake disappeared, until the next keystroke. The publish loop now skips open documents, the same guard `publish_workspace_clear` already used. Verified over a real stdio session: a 1503-file scan running while a clean buffer sat over a file whose disk copy reports HOM004 no longer sends HOM004 to the open URI, and a closed file with the same error is still published.

- **Mod flags no longer lose to vanilla flags in `@TAG` previews.** `resolve_flag_image` walked `workspace_roots` in build order, which is game path first and the opened mod last, and returned the first file it found. The doc comment above it promised the opposite. Hovering a tag that a mod redefines therefore showed vanilla art: the reference consumer mod redefines seven flags (CAT, HAW, ICE, OMN, SAM, SER, SOL), and each one rendered as the vanilla 82x52 flag instead of the mod's 82x164 flag. The resolver now walks the stack from the highest-priority root down, so the workspace and the last dependency mod win over the game path. The game path is still consulted when it is not part of that stack. Covered by a two-root test in `loc_preview.rs`, and checked against the installed reference mod, where CAT now resolves to the mod file (12x24 thumbnail) rather than vanilla (38x24).

- **Idea and character definition files no longer report valid vanilla triggers as scope mismatches (HOM004).** `allowed` was listed in `transparent_block_types`, and the transparency check runs before the `Country` mapping in `Scope::from_str`, so `allowed = { original_tag = ... }` was checked in the enclosing `Idea` scope. Vanilla uses `allowed = {` 6,315 times in `common/ideas` and 3,373 times in `common/characters`, which produced 8,516 warnings in the first directory and 6,487 in the second, all of them on valid content. The transparency list and the keyword list are now separate fields: `keyword_block_types` keeps `allowed` and the other structural keywords coloured, while `transparent_block_types` holds only the blocks that inherit a scope. `allowed_civil_war`, `allowed_to_remove`, `cancel`, `do_effect` and the hooks `on_add`/`on_remove` push `Country` again, and the modifier containers (`modifier`, `targeted_modifier`, `research_bonus`, `equipment_bonus`, an idea's `rule`) are read as bags of modifier keys rather than trigger blocks. What remains on the vanilla corpus is 3 warnings in `common/ideas` and 4 in `common/characters`, and the sample run adds none.

- **`common/characters/` now has a scope model.** These files started in `Global`, so an advisor, corps commander or country leader body was checked as `Global`: `skill = 4` warned that it expected `Character, Unit`, and no character trigger resolved. A character file now starts in `Country`, since `THIS` is the character and `ROOT` is its country (vanilla writes `ROOT = { has_government = ... }` inside an advisor's `on_add`). The `characters` and `generate_character` blocks push `Character`, so token bodies are checked as characters, and the blocks inside them follow the engine: `on_add` and `on_remove` run on the character, `do_effect` runs on the country, and `allowed`, `available` and `visible` are skipped. Vanilla mixes country triggers such as `original_tag` and `has_completed_focus` with character triggers such as `has_character_flag` and `is_country_leader` in the same block, so no single scope describes them, and a missed diagnostic costs less than a false one.

- **`ROOT` inside a definition file resolves to the country (HOM004).** The pointer took the first non-transparent stack node, which for a definition file is its initial `Global` marker, so `ROOT = { exists = no }` in an idea was checked in `Global`. The marker is now skipped, and the definition scopes (`Idea`, `Hidden Idea Category`, `Focus Tree`, `National Focus`, `Technologies`) resolve to `Country`, which is the scope the engine evaluates them on.

- **Scope validation no longer reports an effect's *parameters* as scope mismatches (HOM004).** `promote_leader = yes` inside `add_country_leader_role = { ... }` is a documented boolean parameter, but the same word also names a Character-scope effect, so the vanilla pattern warned on every country-scope focus reward and decision that used it. When the enclosing block documents a key as a parameter, the check now treats it as a parameter; that also clears `skill` inside `create_corps_commander`. The same key used as a real invocation is still flagged.

- **Decisions using the scoped `state_target` form now resolve `FROM` to the target state (HOM004).** Vanilla writes `state_target = yes` 209 times, but it also writes the iterator form (`any_controlled_state`, `any_owned_state`) and continent names, and only the boolean was recognised. State triggers inside `FROM = { ... }` in the other forms were reported as Country-scope mismatches.

- **Decision parameters now highlight like event parameters.** A decision instance is arbitrarily named, so nothing in the block chain identified its body, and only the parameters that also sat in the static keyword list were coloured: `cancel_if_not_visible` rendered as plain text beside a coloured `fire_only_once`. Decision bodies now resolve against the `decision` schema, so every documented parameter is tokenized. Inside decisions that moves `fire_only_once`, `icon` and `cost` from the keyword colour to the parameter colour.

- **Highlighting now reaches inside `highlight_states`.** The block's sub-keys (`highlight_state_targets`, `highlight_states_trigger`, `highlight_provinces`, `highlight_only_provinces`, `highlight_color_before_active`, `highlight_color_while_active`) rendered as plain text, because the block has no key of its own to carry a schema. Hover and completion pick them up as well.

- **The `highlight_states_trigger` body now validates in State scope (HOM004).** The engine evaluates the block once for every state on the map, so State triggers belong there, but the body was validated as Country and a filter using `is_capital` or `state_population` was reported as a scope mismatch. Vanilla's uses are all `state =` lines and the dual-scope `is_owned_by`, which is why the gap stayed hidden.

### 🧹 Internal

- **Release builds now compile from the version-bump commit, so shipped binaries report the version their tag names.** The bump used to run *after* the server binaries were built, so every release shipped an `hom-lsp` that self-reported the previous version (the v0.31.0 asset answered `0.30.0` in the LSP handshake), and the extension warned about a "stale server binary" on fresh installs. The bump is now the first job, the binaries build from its commit, and the tag is pinned there. The Cargo.lock sync edits one version line instead of re-resolving the dependency graph, and any other lockfile churn fails the release. All CI cargo steps run `--locked`, so dependency-lock drift fails CI instead of being silently repaired, and a version-sync job fails any change where `client/package.json` and `server/Cargo.toml` versions disagree.

- **The Rust toolchain is pinned (`rust-toolchain.toml`, currently 1.99.0) and an MSRV floor is declared (`rust-version = "1.95"`).** CI used to float on the latest `stable`, so any new Rust release could change `rustfmt` output or add lints and turn CI red with no repo change. The CI jobs, local dev setups and the declared floor now agree on a version that is bumped on purpose.

- **CI clippy now lints every target (`--all-targets`) on Linux and Windows.** Test code and `cfg(windows)` code sat outside the gate before; enabling it surfaced one lint, fixed in the same change (`clippy::for_kv_map` in `tests/loc_dups.rs`).

- **Release dispatches are re-run safe.** The release workflow no longer cancels a run mid-flight, aborts before doing anything when the target tag already exists (with a `none`-bump remedy for a bumped-but-unreleased tree), and checks the CHANGELOG's section for the release version *before* the bump is pushed. A missing or mismatched section therefore fails while nothing has left the repository.

- **Clamped the minimal Node.js version required to build the extension to `^22.13.0 || >=24`.**

- **Bumped extension dependencies:**

  - Dev dependencies:
    - `vsce` v3.9.2 -> v4.1.0
    - `eslint` v10.11.0 -> v10.14.0
    - `globals` v17.12.0 -> v17.14.0
    - `typescript-eslint` v8.70.1 -> v8.72.1

- **Bumped LSP dependencies:**

  - `tokio` v1.53.1 -> v1.54.1
  - `smallvec` v1.16.1 -> v1.16.4
  - `sysinfo` v0.39.6 -> v0.40.1
  - `tokio-util` v0.7.19 -> v0.7.20
  - `serde_json` v1.0.151 -> v1.0.154
  - `arc-swap` v1.9.2 -> v1.9.3

## [v0.31.0] - 2026-09-24

### ✨ Added

- **Event and decision definition schemas.** All five event types (`country_event`, `state_event`, `news_event`, `unit_leader_event`, `operative_leader_event`) and the `decision` / mission union document their sub-keys for completion and hover, measured against the vanilla corpus; dual-shape keys resolve file-aware (definition form in event files, invocation form elsewhere and when nested).

- **Definition blocks separated from effects in `hoi4_data`.** `focus` / `shared_focus` / `joint_focus` and the technology-tags blocks no longer complete as effects inside event/decision bodies; they complete as definition blocks in their own files instead, with hover docs to match.

- **Ideology-group-only validation (HOM3023).** `set_politics.ruling_party`, `set_popularities` keys, `add_popularity.ideology`, `has_government`, and `has_ideology_group` now warn when given a sub-ideology or unknown token instead of an ideology group, while scope refs, `var:`, and country tags still pass through.

- **`activation` blocks are now recognized in decisions.** The decision/mission appearance trigger block gets Keyword highlighting, pushes Country scope for its contents, and never flags itself.

- **Inline country flags in localisation previews.** `@TAG` in `.yml` hover previews now embeds the real `gfx/flags/TAG.tga` (mod roots shadow the game path) as an inline image instead of `[Flag: TAG]` text, matching the in-game render; unknown tags still fall back to text. This also fixes `@TAG` being mislabelled `****[Scope: Flag: TAG]****` by the scope pass.

  - Added LSP dependency `image` v0.25.10 for this functionality.

- **Focus `cost` overflow validation (HOM5011).** `cost` inside `focus` / `shared_focus` / `joint_focus` now errors past the engine maximum of 131762457.66935 weeks (~922,337,203 days), beyond which the value integer-overflows instead of extending the focus.

- **Documented `prioritize` for random state scopes.**

- **Per-building construction and repair modifiers now highlight.** `production_speed_bunker_factor` and its siblings (`production_speed_<building>_factor`, `repair_speed_<building>_factor`, `state_production_speed_<building>_factor`, `state_repair_speed_<building>_factor`) rendered as plain text; they are now generated from the buildings in your workspace scan, so mod-added buildings highlight with no data update.

- **File-wide `@` variables now highlight.** A name defined once with `@SPE_BASE = 10` and every `base = @SPE_BASE` that uses it render as variables instead of plain text — including names defined indented inside a block, the way vanilla technologies do it — while targeted-variable and flag suffixes such as `resource@iron` and `my_flag_@PREV` stay untouched.

### 🩹 Fixed

- **Fixed a crash on non-ASCII script keys.** Highlighting and scope inference tested `var:` / `temp_var:` prefixes by slicing at a fixed byte index, so a key as ordinary as `café_industry` panicked the language server and dropped the connection; both paths now share one byte-wise prefix helper.

- **Fixed a workspace scan abort on an unterminated `textcolors` block.** An `interface/*.gfx` file that ends mid-block — or right at the opening brace — made the colour-code scanner slice past its own start, and the panic takes the whole scan down with it; such a block now reads to the end of the file instead.

- **Fixed Format Document giving localization files a second BOM.** The formatter pushed a U+FEFF character into the document text to "ensure" a BOM, but a BOM belongs to the file's *encoding* — the editor keeps its own and writes both, producing exactly the "2+ BOMs" state HOM6005 then reports on our own output; BOM-prefixed input is now formatted instead of silently skipping.

- **Fixed "Fix all styling issues" eating a character on non-ASCII indents.** Indentation fixes emitted a byte length where LSP wants a UTF-16 column, so a line indented with a non-breaking space — the usual result of pasting from a wiki page or a word processor — had its edit range overrun the indent and swallow the first character of the key.

- **Fixed saving a line-data file hanging the language server.** `map/unitstacks.txt` and the other `;`-delimited tables were gated on open and change but not on save or external changes, so a save ran the script parser across every row — over 200 seconds on a 10 MB file, with the editor unresponsive; the gate now lives in the incremental updater itself, so every caller inherits it.

- **Fixed `map/adjacency_rules.txt` being classified as line-data.** It is script (`adjacency_rule = { ... }` blocks), so the misclassification kept it out of the incremental path entirely; the line-data list is now one shared predicate used by both the LSP entry points and the incremental updater.

- **Fixed the language server going silent right after "server initialized!".** Semantic highlighting, hover and diagnostics all stopped at once: the startup file scan treated "the workspace root" as the relative path `.`, which resolves to the *server process's* working directory — the editor's, not the folder you opened. For a normally-launched editor that is your home directory, where an unrelated Wine-prefix symlink leads into a self-referencing system path and the walk never returned, inside the initialization handler. The scan now indexes the folder(s) the editor actually reports, and every directory walk carries a visited-directory guard so no symlink can stall it again.

- **Fixed `HOM3017` still flagging options the AI cannot really choose between.** The "solid 100" half of what the v0.28.0 notes promised was never implemented, so an event with one option at `factor = 100` or `base = 100` and the others left unwritten still warned about the unwritten ones, even though the AI takes the weighted option ~99% of the time. Two options whose triggers are exact negations of each other (`original_tag = SPE` vs `NOT = { original_tag = SPE }`) are understood as well: exactly one can ever be visible, so the pick is forced no matter what the weights say. A written weight below 100, a weight carrying a `modifier`, or a trigger-gated heavy option beside two or more unwritten options all report exactly as before.

- **Fixed the `add_manpower` hover text describing only half of what the effect does.** It is scope-dispatched — Country scope adds manpower to the pool, State scope adds population to that state — but the description said only "total population to the current state", leaving the country-scope meaning unstated.

### 🧹 Internal

- **Dead code removed and the file-level `#![allow(dead_code)]` suppressions dropped from all 44 files.** The compiler can see unused items again: ~1,800 lines of superseded pre-FileOverlay scanner entry points, dead API surfaces (`EntityHit` / `find_symbols` / `symbol_kind`), structs nothing constructs, and unused imports are gone, and two scanner tests now exercise the live `_files` path instead of the directory-walking variant. The ~19 suppressions that remain are item-scoped with a stated reason, so `cargo check --all-targets` is warning-free and a new dead item fails CI.

- **Definitions (`focus`, `shared_focus`, `joint_focus`, `technology_folders`, `technology_categories`) moved into a new top-level `definitions` table.** No longer counted as effects.

- **Bumped extension dependencies:**

  - Dev dependencies:
    - `eslint` v10.9.1 -> v10.11.0
    - `typescript-eslint` v8.69.0 -> v8.70.1
  - Individual `package-lock.json` bumps:
    - `js-yaml` v4.3.1 -> v4.3.2 (addresses: [CVE-2026-84375](https://github.com/advisories/GHSA-2883-xcg3-v3hh); [PR #15](https://github.com/emberglazee/hearts-of-modding/pull/16))

- **Bumped LSP dependency:**

  - `smallvec` v1.16.0 -> v1.16.1

## [v0.30.0] - 2026-09-07

### ✨ Added

- **Extension update notice.** Notifies when the extension gets updated, prompts to see the changelog.

- **Documented focus `available` / `bypass` / `bypass_effect` / `ai_will_do` / `offset` / `allow_branch` parameters.**

- **Map/state cross-file validation (HOM2002–HOM2009).**

- **Column-aware `map/definition.csv` completions.**

- **Incremental `map/definition.csv` tracking.**

- **Scope-aware completion filtering.**

- **Resolve `var:` / `temp_var:` scope blocks from tracked variable definitions.**

### 🩹 Fixed

- **Fixed false-positive HOM9001 on builtin arrays `core_countries` and `exiles`**, which the docs describe without the word "array" but vanilla uses as arrays (`for_each_scope_loop`, decision `target_array`).

- **Added structural `parameters` for variable/array ops (`set_variable`, `for_each_scope_loop`, `random_scope_in_array`, etc.).**

- **Fixed accidental double colons by Format Document for localization.**

- **Fixed workspace scan never clearing fixed errors for unopened files.**

- **Removed range-less duplicate terrain check (HOM5005).**

- **Fixed overlapping TextEdits in "Fix all styling issues" code action.**

- **Fixed assignment spacing diagnostics to emit UTF-16 columns instead of raw bytes, ensuring correct placement on unicode lines.**

- **Fixed decorator loc color highlighting lagging one keystroke behind when completing color code pairs.**

### 🧹 Internal

- **Renamed `hoi4_data_v2.json` to `hoi4_data.json`.**

- **Bumped extension dev dependencies:**

  - `globals` v17.11.0 -> v17.12.0
  - `typescript-eslint` v8.68.0 -> v8.69.0
  - Individual `package-lock.json` bumps:
    - `fast-uri` v3.1.5 -> v3.1.7 (addresses: [CVE-2026-75899](https://github.com/advisories/GHSA-fph4-wmhf-6fwf), [CVE-2026-75931](https://github.com/advisories/GHSA-5jgf-p345-68v8), [CVE-2026-75975](https://github.com/advisories/GHSA-f65p-4m7j-42xc), [CVE-2026-76172](https://github.com/advisories/GHSA-jqff-g426-hqxp); [PR #15](https://github.com/emberglazee/hearts-of-modding/pull/15))
    - `qs` v6.15.3 -> 6.16.0 (addresses: [CVE-2026-82417](https://github.com/advisories/GHSA-4mjr-xmp4-gh2g), [CVE-2026-82562](https://github.com/advisories/GHSA-x5fp-wj9c-mxmx))

- **Bumped LSP dependency:**

  - `smallvec` v1.15.2 -> v1.16.0

## [v0.29.0] - 2026-09-02

### ✨ Added

- **Array validation (HOM9001).** `add_to_array` / `add_to_temp_array` create the array (tracked workspace-wide like variables, with per-file scope); all other array ops — `is_in_array`, `for_each_loop` / `for_each_scope_loop` / `random_scope_in_array`, `any_of` / `any_of_scopes` / `all_of` / `all_of_scopes`, `find_highest/lowest_in_array`, `remove_from_array`, `clear_array`, `resize_array` (and their `*_temp_array` variants) — validate the array is defined in the same or an accessible scope (same scope hierarchy as variables, `global.` prefix always accessible). Unset arrays read as empty, so diagnostics are `WARNING` typo-guards with the message `arrays are empty by default; possible typo.` — fixes false-positive on `TIR_global_campaign_holders`'s `NOT is_in_array` dedup guard.

- **Localization language header case check.** A more specific diagnostic to report correct language but wrong casing (must be all lowercase, like `l_english:`).

- **Scripted effects and triggers scopes.**

- **Scope validation option in LSP's CLI.**

- **Implemented and documented built-in pre-existing dynamic HOI4 variables in `hoi4_data`.**

### 🔧 Changed

- **No longer accepting code suggestions on Enter.** Caused annoyances when expanding braces like this: `key = {<enter>}`. From here on out press Tab to accept code suggestions.

### 🩹 Fixed

- **Made focus detection consistent across `focus`, `shared_focus`, and `joint_focus`.** `shared_focus` and `joint_focus` are now properly tokenized.

## [v0.28.0] - 2026-08-29

### ✨ Added

- **The extension now has an icon.** Orange represents the LSP being written in Rust. Medal because, well, HOI4.

  > might change in the future, looks meh to me but i think thats the bare minimum for recognition

- **BOM validation for localization files (HOM6005).**

- **Unit type scanner is now fully integrated into the LSP.** `common/units/*.txt` sub-unit definitions resolve everywhere entity names do: go-to-definition, hover (group, combat width, support flag, categories), completion, workspace symbols, and semantic highlighting. OOB template validation (HOM3005/HOM3007) already consumed the scanner; the editor surfaces now match it.

- **HOM3017 now understands solid zero and solid 100 AI factors for event options.** Specifically where one option might have an AI chance factor or base of 100 or 0 without the other options having an AI chance set at all.

- **Focus search filters are now understood, validated, auto-completed, and semantically highlighted.**

- **Toggle Scope Validation command.** (again)

  > accidentally obliterated it sometime in the past, oops

- **Scope stack integration for `common/on_actions/*.txt`.**

- **History country keys `capital` and `oob` are now documented in `hoi4_data.json`.**

### 🩹 Fixed

- **Fixed tag aliases not being semantically highlighted.**

- **Reserved country tags (`RED` etc.) no longer cause false-positive `invalid_loc_scope` and are now properly indexed (HOM4005).** The scanner previously dropped `RED`/`NOT`/`AND`/`TAG`/`OOB`/`LOG`/`NUM` at scan time, so `[RED.GetFlag]` in `mcc2e.d` was always flagged as unknown even though `RED = "countries/Redstone Mountain.txt"` was defined and the engine loads it (only custom map modes break). The scanner now indexes reserved tags, `invalid_loc_scope` and `Scope::from_str` recognise them when defined, and a new `HOM4005` warns at the definition site in `common/country_tags` / `history/countries` instead of silently hiding the tag.

### 🧹 Internal

- **Refactored the LSP test suite** for less code bloat and easier implementation for new future functionality.

- **The python script for generating GitHub release descriptions now ignores `@github-actions` commits.**

- **Bumped extension dev dependencies:**

  - `eslint` v10.9.0 -> v10.9.1;
  - `typescript-eslint` v8.67.0 -> v8.68.0.

## [v0.27.0] - 2026-08-24

### ✨ Added

- **Technology and technology tag scanner.** Scans, validates, and integrates technologies, technology folders, and technology categories from `common/technology_tags/*.txt` and `common/technologies/*.txt`.

### 🩹 Fixed

- **Missing-localization diagnostics (HOM005) now fire for standard `TAG_snake_case` keys.** A "looks like a literal" heuristic suppressed any value starting with an uppercase letter and containing lowercase ones — which is what most real localization keys look like, since they begin with the uppercase country tag. Literal names without underscores or dots are still exempt.

- **Province hover tooltips show terrain and type the right way around.** The definition.csv parser stored the province type (land/sea/lake) as "terrain" and the terrain category (plains/forest/ocean) as "type", so every province tooltip read inverted; terrain cross-validation also relied on a comment documenting the swap.

- **Outgoing call hierarchy now works on real events and scripted triggers/effects.** It only ever scanned the line an entity was declared on, so "Show Outgoing Calls" came back empty (or showed the entity calling itself) for every multi-line definition; fired child events and `name = yes` scripted-entity calls are now all discovered.

- **Deleting an event or technology file now always scrubs its relationship edges from hover.** The dependency-graph cleanup on file deletion read its reverse index with a raw path key while every other site stores keys normalized, so a path-spelling mismatch silently skipped the scrub and left stale "prerequisites of" / "called-by" entries pointing at deleted entities.

### 🧹 Internal

> new changelog segment, yippee

- **Fixed a massive workspace validation bottleneck.** The duplicate-key check rebuilt a whole-document line index for every block it inspected; it now reuses the one built per file. Workspace validation is now several times faster.

- **Release workflow runs now carry descriptive names** like "Release (minor)" in the Actions list, and post a job summary with the actual released version, bump type, and previous version.

- **Release descriptions now include the last 3 patch versions** instead of just the current patch + its parent minor, so upgrading from an older patch shows the intermediate fixes.

- **Extension: Bump dev dependency ESLint (v10.8.1 -> v10.9.0).**

## [v0.26.2] - 2026-08-13

### 🔧 Changed

- Dependency updates.

### 🩹 Fixed

- **The "Fix all styling issues in this file" bulk action now also adds the trailing newline.**

## [v0.26.1] - 2026-08-13

### ✨ Added

- **Dynamic semantic highlighting for ideology-derived modifier names like `communism_drift` or `democratic_acceptance`.**

### 🩹 Fixed

- **[PR #14](https://github.com/emberglazee/hearts-of-modding/pull/14): The LSP now stays responsive during a workspace scan.**

  - Thanks to @jiangji0721!

## [v0.26.0] - 2026-08-13

### ✨ Added

- **Releases now publish a `SHA256SUMS` file** covering the VSIX and all six standalone LSP binaries, so downloads can be verified with `sha256sum -c SHA256SUMS`. CI builds attach one for their VSIX too.

- **Downloaded LSP binaries are verified before use.** On platforms where the server isn't bundled, the extension checks the download against the release checksum and refuses to install it on mismatch, rather than quietly trying a different release — previously a truncated transfer, or an error page served with HTTP 200 by a proxy, would be cached and reused forever. Releases published before checksums existed still install as before, but a checksum that can't be fetched at all no longer counts as "no checksum". Binaries from older extension versions are also cleaned up now.

- **The log now says which extension and server builds are actually running.** Startup records the extension version, the `hom-lsp` version and where the server binary came from — bundled, downloaded from a specific release, reused from cache, or a local build — and warns when the two don't match. Previously a stale or mismatched server looked identical to a working one, and telling them apart meant digging through the extensions directory by hand.

- **Structured-block sub-key awareness:** For a lot of relevant modifiers/triggers/effects, documented scope data for their sub-keys/parameters, e.g. `add_timed_idea = { idea = ... days = ... }`. Sub-keys are semantically highlighted, hover shows their type and description, and completion offers them first.

- **Text files anywhere under `gfx/` now use HoM's `hoi4` language mode.** The vanilla tree keeps script data across many subfolders (`army_icons`, `3dviewenv`, `interface/equipmentdesigner/graphic_db`, `maparrows`, `particles`, `train_gfx_database`, plus `naval_combat.txt`/`posteffect_volumes.txt`), and mods may add custom folders of their own, so a single `**/gfx/**/*.txt` association replaces per-folder entries. Font license files under `gfx/fonts/` stay plain text (they're not script).

### 🔧 Changed

- **Renaming is dramatically faster in large mods.** The position index was rebuilt for every nested block instead of once per file; a single pass over a 100 KB event file went from ~175ms to ~0.17ms.

- **File validation no longer blocks the LSP event loop.** An open file's diagnostics were produced synchronously on the server's message loop, so validating a large file (seconds of work) stalled every other LSP request — hover, completion, and edits to other files all hung until it finished. Validation now runs on a bounded compute pool behind a cheap Arc-clone of the shared server state (the rust-analyzer `Analysis` pattern), leaving the event loop free. Workspace scanning already used the same pool.

### 🩹 Fixed

- **[PR #13](https://github.com/emberglazee/hearts-of-modding/pull/13): The bundled Windows amd64 server no longer exits immediately on systems without the Visual C++ Redistributable.** Windows MSVC release binaries now link the C runtime statically, and CI starts the packaged executable and verifies an LSP initialize response before publishing it.

  - Thanks to @jiangji0721!

- **Quick fixes for spacing no longer crash the LSP on lines with non-English characters.** Requesting a code action on a line containing something like `café` could abort the request, as could a brace-spacing fix on a line whose closing brace fell outside the highlighted range.

- **The `hoi4.logLevel` setting now does something.** It was declared in the settings UI and handled by the server, but the extension never actually sent it — so the server always ran at `info` no matter what you picked, and `debug`/`trace` could never be used to diagnose anything.

- **Enabling scope validation (HOM004) now survives a restart.** The setting was only sent to the server when you changed it mid-session, so it reverted to off on every window reload and the scope diagnostics you'd switched on quietly disappeared.

- **Editing resources, state categories, continents or country tag aliases now takes effect immediately.** These four were only ever read on startup, so changes needed a window reload and deleting a file left its entries behind — most visibly, a removed tag alias kept producing wrong diagnostics in `common/country_tags/`.

- **Toggling the LSP off and back on left the extension half-broken.** The log panel command was re-registered on every start, which threw after the server was already up — silently skipping the color code listener (leaving loc colours on wiki defaults) and the RAM usage indicator.

- **Downloading the server no longer hangs startup indefinitely.** On platforms without a bundled binary, a stalled or black-holed network left the extension starting up forever with no error and no way to tell what it was waiting on — the request had no time limit at all. Downloads now give up and fall back to a local build instead.

- **Toggling the LSP no longer leaks file watchers or leaves stray server processes behind.** Every off→on cycle created two more workspace-wide file watchers that were never released, and toggling quickly — before the previous start or stop had finished — could launch a second `hom-lsp` that the extension then lost track of, leaving it running with a full workspace scan in memory and no way to stop it short of reloading the window.

- **HOM6004 (`MALFORMED_LEADING_DOT_NUMBER`) no longer fires on identifiers containing non-English characters.** Accented and Cyrillic names are valid in HOI4 (vanilla uses them in `00_names.txt`), so IDs like `crisé.12` or `событие.1` were wrongly reported as errors. Genuine `.5` values are still caught.

- **3 color code rename bugs:**

  - Accidental mid-character slicing causing a critical LSP crash;
  - Byte offsets emitted as UTF-16 columns, drifting edits off-target;
  - Range width in bytes, causing each edit to be one unit too wide.

- **Opening or editing a huge map data file no longer wedges the server.** `map/unitstacks.txt` and other line-oriented data files (`supply_nodes.txt`, `definition.csv`, …) were run through the HOI4 script parser on every open and edit. The engine never parses these as scripts, and the script parser's recovery is O(n²) on brace-less files scanned from the start — a 10 MB unitstacks.txt (264k lines) took minutes per keystroke, and diagnostics never appeared. These files now skip the script parse entirely (validation stays line-based and instant), and the parser's brace-resync recovery is guarded by a whole-file brace pre-scan so no large brace-less file can ever trigger the quadratic path.

## [v0.25.3] - 2026-08-06

### ✨ Added

- **HOM4004 (`IDEA_CASE_MISMATCH`) hint level diagnostic.** Offers a code action to fix the case mismatch.

### 🔧 Changed

- **National ideas are now parsed without case sensitivity to fire HOM4004 instead of "Unknown idea".**

## [v0.25.2] - 2026-08-06

### ✨ Added

- **HOM4003 `IDEA_PICTURE_NOT_FOUND` code for an existing related warning diagnostic.**

### 🔧 Changed

- **HOM5009 (`DECISION_DUAL_COST`) now fires only for decisions with both `cost > 0` and `custom_cost_trigger`.**

  - Decisions with both `custom_cost_trigger` and `cost = 0` are observed 71 times in vanilla as of 1.19.2.0.

### 🩹 Fixed

- **HOM005 (`MISSING_LOCALIZATION`) no longer fires on scripted localization identifiers.**

- **Idea parsing fixes to prevent false HOM4003 diagnostics.**

## [v0.25.1] - 2026-08-05 (Hotfix)

### ✨ Added

- **Go to definition (F12) for states and provinces.**

### 🩹 Fixed

- **False HOM5008 on `remove_effect`-only decisions.**

## [v0.25.0] - 2026-08-05

### ✨ Added

- **Changing `hoi4.modRegistryPath` now prompts a reload.**

- **Associated `portraits/**/*.txt` with HoM's `hoi4` language mode.**

- **Scan `common/continuous_focuses/**/*.txt` as focuses.**

- **Localization file cache** to avoid wasteful re-parsing.

- **Reverse per-path index for workspace variables.**

- **Recognize mission and timer type decisions** to prevent false HOM5008 `DECISION_MISSING_COMPLETE_EFFECT` diagnostics.

### 🔧 Changed

- **Slightly optimized the extension VSIX file size.**

- **Optimized the localization color decorator.**

- **Optimized the localization parsing done by the hover handler and localization validation.**

### 🩹 Fixed

- **Fixed wrong balance of power and character portrait paths in overlay prefix and scanners.**

- **Fixed call hierarchy and localization goto-definition UTF-16 inception bugs.**

- **Removed provably dead localization scans that resulted in wasted O(N)** from the hover handler, entity lookup, and the events parser.

- **Resolve the map files per-URI instead of server CWD.**

- **Incremental scanner now correctly re-inserts layers at their correct priority.**

- **Client color-code query raced the workspace scan resulting in only the default color codes being displayed.** Now event-driven by the server instead.

- **Toggling `hoi4.validator.scopeValidationEnabled` while the LSP was running had no effect** until a server restart. The setting is now applied live via `workspace/didChangeConfiguration`.

- **Fixed incremental updates on Windows never matching the file's own stored entries.**

- **Fixed scripted localization being dropped during scans.** Long standing bug since the v0.17.0 VFS overhaul.

## [v0.24.1] - 2026-08-03

### ✨ Added

- **Experimental LSP support for ARM64 Linux and Windows, as well as AMD64 (Intel) MacOS.** Not bundled with the extension (only AMD64 Linux and Windows, and ARM64 MacOS are bundled), downloaded separately upon extension install/update.

## [v0.24.0] - 2026-08-03

> been a while, eh?

***The biggest update since v0.14.0.***

### ⭐ Highlights

- ⭐ **Scope V2 refactor:** Rewrote the scope system from the ground up.

- **Continued fixes for multi-byte characters in UTF-8 files, and parser improvements.**

### ✨ Added

- **Introduced `Modifier Bag` scope for the scope stack** to avoid scope classification issues in modifier blocks like `country_modifier` or `unit_modifier`. Will be revisited at a later date.

- **Ace scanner:** Scans `common/aces/*.txt` for ace categories.

- **The RAM usage indicator in the status bar now shows when the LSP is busy processing something.**

### 🔧 Changed

- ⭐ **Scope V2 refactor:** Rewrote the scope system from the ground up. Scope validation is experimental, incomplete due to sheer scale. Opt-in via `hoi4.validator.scopeValidationEnabled` boolean configuration property.

- **Improved scope stack for focuses.** Introduced custom `Focus Tree` and `National Focus` scopes.

- **Improved UTF-16 char handling in UTF-8 script files.**

- **Continued parser improvements:** Skip comments between assignment and a starting block at a new line (`SOV_CAV_02 = #COSSACK CAVALRY\n{`), recover from stray closing braces and erroneous section signs in script files.

- Dependency updates.

### 🩹 Fixed

- **Allowed curly quotes and apostrophe as identifier chars.** Commonly used in character names (`“Lha-bzang”`, `“Savas’jan”`) but causing parsing errors due to these chars not being ASCII alphanumeric.

- **Fixed wrong offset calculations in semantic highlighting for multi-byte chars in script files.**

- **Event namespace ordering checks are now prevented for nested event calls.** Those caused false `HOM3008` (`MISSING_EVENT_NAMESPACE`) diagnostics.

- **Fixed parsing of `hidden = yes` in events.** Led to wrongful `HOM3016` (`EVENT_MISSING_TITLE`) diagnostics. Neither titles nor pictures are expected for `hidden` events.

> ...and _many_ more undocumented changes and fixes, i had to shift my workflows to better understand my own codebase due to how huge it got

> full list of 100+ commits: https://github.com/emberglazee/hearts-of-modding/compare/v0.23.1...v0.24.0

## [v0.23.1] - 2026-06-30

### 🔧 Changed

- **Optimized the log panel for a large amount of log entries.** Should feel more performant now.

- **Parallel scanning of workspace files for diagnostics.**

### 🩹 Fixed

- **Fixed the log entries disappearing from the log panel after switching to another panel.**

- **Fixed the `"Warning: No keys found in localization file"` log message being misleadingly `[INFO]` level.**

- **Fixed false `HOM5007` (`CATEGORY_KEY_IN_DECISION`) diagnostics for category-only keys at sub-block depths within a decision.**

## [v0.23.0] - 2026-06-30

### ✨ Added

- ⭐ **Decision scanner:** Scan, parse, and validate decisions and decision categories.

- **Event and scanner data dependency graphs** to ensure better workspace data synchronization.

- **Added more missing keywords to the list of semantic tokens.**

### 🔧 Changed

- **Parser improvements:** Correctly handle commas as value separators within blocks and omitted closing brackets at the end of files.

## [v0.22.2] - 2026-06-28 (Hotfix)

### 🩹 Fixed

- **Fixed case-insensitivity not working correctly for event namespaces.**

## [v0.22.1] - 2026-06-28 (Hotfix)

### 🔧 Changed

- **Dead code cleanup.**

### 🩹 Fixed

- **Fixed namespace ordering validation applying to `country_event` uses as an effect.**

## [v0.22.0] - 2026-06-28

### ✨ Added

- **Added more missing keywords to the list of semantic tokens.**

- **Distinctive semantic highlighting for booleans (`yes`/`no`) and meta-scopes (`ROOT`, `FROM`, `PREV`, `THIS`).**

### 🔧 Changed

- ⭐ **Better event namespace validation:** Same-file namespace after event, cross-file namespace ordering, case-insensitive namespace lookup, vanilla namespaces, ignoring `events/` subdirectories.

- **Raised severity of diagnostic `HOM3008` (`MISSING_EVENT_NAMESPACE`) from a warning to an error.** Not declaring a namespace causes `Malformed token` errors and the game fails to register the events.

- **Lowered severity of diagnostic `HOM3012` (`DUPLICATE_EVENT_NAMESPACE`) from a warning to information.** The game silently merges the two declarations into one internal ID without any error logs.

- **General improvements for diagnostics `HOM3017` to `HOM3020`.**

### 🩹 Fixed

- **Quoted strings in event titles no longer trigger error diagnostic `HOM3018` (`EVENT_MISSING_TITLE_LOC`).**

## [v0.21.2] - 2026-06-27

### ✨ Added

- Added missing `hidden_effect` keyword to the list of semantic tokens.

### 🔧 Changed

- **Minor improvements to the log panel:** Milliseconds in the timestamp, and additional buttons to copy the logs, or export them as a file.

- **Slight refactor for the localization scan logging.**

- **Updated dependencies.**

### 🩹 Fixed

- **Optimize localization content validation.**

## [v0.21.1] - 2026-06-16

### 🔧 Changed

- **Slight refactor to reduce scanner boilerplate code.**

- **Better `common/countries/*.txt` scanning.**

- Updated dev dependencies.

## [v0.21.0] - 2026-06-15

> its becoming a bit too burdensome

### ✨ Added

- **Experimental log tab:** Allows the extension log to be displayed in a prettier way. Open with `Hearts of Modding: Show Log Panel`.

  - Will not be documented in the README.md yet due to its current lack of features.

### 🔧 Changed

- **Various optimizations to improve the extension performance.**

- **More logging messages for troubleshooting.**

- **Updated dependencies.**

## [v0.20.0] - 2026-06-11

### ✨ Added

- **Event namespace, ID, and option validation.**

### 🔧 Changed

- **Better semantic highlighting in events.**

- **Meta-scope resolution refactor.**

- **Precomputed lookup table for ASCII identifier characters.**

### 🩹 Fixed

- **Fixed duplicate detection in vanilla files:** If your workspace has the same path as `hoi4.gamePath` (so your workspace is your specified HOI4 install) the extension will no longer give false warnings about duplicates.

- **Fixed wrongful duplicate key warnings for `icon` in `gfx/army_icons/army_icons.txt`, and for `add_province_modifier = { province = { id = 1 id = 2 }`.**

- **Fixed relative path resolution for locally created mods in manual descriptor files.**

## [v0.19.1] - 2026-06-10

### 🩹 Fixed

- **Fixed handling of Windows paths in the `FileOverlay` introduced in v0.17.0 as part of the VFS refactor.** Addresses [issue #5](https://github.com/emberglazee/hearts-of-modding/issues/5).

  > the joys of developing on and testing only for linux.

## [v0.19.0] - 2026-06-10

### ✨ Added

- **Ignore known non-script vanilla files when parsing.**

### 🔧 Changed

- **Updated dependencies.**

- **Minor refactors.**

### 🩹 Fixed

- **Fix buggy semantic highlighting when adding or removing lines from a document.**

## [v0.18.0] - 2026-06-07

### ✨ Added

- **Respect `replace_path` in the mod descriptor file.**

- **Order of Battle (`history/units/*.txt`) scanner.** Self-validates division templates.

- **Unit (`common/units/*.txt`) scanner.** Units are validated within OOBs.

- **Missing bookmark related keywords.**

- `x` and `y` (in `.gui`s, OOBs, etc) are now semantically highlighted in a distinctive color.

### 🩹 Fixed

- **Fixed an air wings OOB edge-case where HoM was emitting a `duplicate_key` warning for multiple `name` keys being under the same state scope under respective equipment types (planes).** This is *required* to name air wings when there are more than one of them in the same state/airfield.

- **Fixed an issue where `did_change_watched_files` only updated the scan data, never re-validated open documents whose diagnostics could depend on that data.**

- **Fixed semantic highlighting of the date in a bookmark.**

## [v0.17.0] - 2026-06-07

### ✨ Added

- ⭐ **VSCode decorators for localization text:** Shows the color the text will be right in the editor. Supports custom color codes.

- **Highlight newline (`\n`) and escaped double quotes (`\"`) in localization text.**

- **Bracket-matching error recovery:** Missing brackets should no longer cause as many cascading parse failures through the rest of the file.

- **Added some more missing keywords.**

### 🔧 Changed

- ‼️ **Extension activation behavior** has been changed and clarified:

  - **"Extension activation" now only means when VSCode runs the extension code.**

  - **Command `Hearts of Modding: Activate Extension` is replaced with `Hearts of Modding: Toggle LSP`:** controls the setting to either enable or disable the LSP on extension activation.

    - **Users get reminded when they have the LSP off and get prompted to enable it. That prompt can be supressed.**

  - **VSCode now should only automatically activate the extension if it sees `descriptor.mod` in the workspace root directory (`./descriptor.mod`).**

- ⭐ **Massive virtual filesystem refactor:** Overhauled the VFS to more closely resemble the HOI4 mod loading behavior.

- **Improved variable scanning.**

- **Slightly optimized the algorithm that checks for unescaped quotes in localization.**

- **Fast-path check for `parse_identifier_value` to avoid unnecessary CPU-heavy 64-bit float parsing.**

- **Optimized quoted string parsing.**

- **...and many other optimizations.**

- **Better handle parsing the ignored files list (`hoi4.validator.ignoreFiles`).**

### 🩹 Fixed

- **String interner memory leak:** The interner stored every interned string forever. Implemented a garbage collector to solve this.

- **Miscelaneous idea scanner fixes.**

## [v0.16.1] - 2026-06-04

### 🩹 Fixed

- **Fixed sprite scanner not detecting other sprite types.**

- **Fixed false "Texture file not found" warnings** caused by looking for texture files in the wrong directory.

## [v0.16.0] - 2026-06-04

Mostly addressing some long-time deeply rooted issues within the extension.

### ✨ Added

- **Implemented range-based semantic token request support**, reducing the CPU usage in huge files.

### 🔧 Changed

- **Optimized localization string offset calculation.**

- **Debounce AST parsing and cancel ongoing stale AST parsing** while actively editing a file to further decrease stutter and wasted processing.

- **AST ByteSpan optimization:** AST nodes now store start/end byte offsets instead of raw text for lower memory usage and faster parse times.

### 🩹 Fixed

- **Fixed the `styling_assignment_space` diagnostic not being emitted.**

- **Fixed workspace scan diagnostics being broken for AST-dependent checks.**

- **Fixed the ability scanner.**

- **Correct the army/naval leader max skill levels:** Skill level 9 (hardcap), and sub-skill level 10 (practical cap).

## [v0.15.1] - 2026-06-04

### 🔧 Changed

- **Asynchronous AST updates** to reduce stutter while actively editing a file.

- **Hidden ideas are no longer expected to have a picture.**

### 🩹 Fixed

- **Fixed an idea picture validation bug which caused the LSP to check for a picture in the wrong (idea category) scope.**

## [v0.15.0] - 2026-06-03

### ✨ Added

- ⭐ ***Experimental submod support:*** Introduced a mod discovery system (only activates if the base game path is set) that allows the extension to mimic how HoI4 handles mod dependencies (submods).

- **Balance of Power scanner:** Parsing and highlighting for `common/bop/*.txt` files.

- **Terrain scanner:** Parsing, highlighting, and validation for `common/terrain/*.txt` terrain definitions and their uses for strategic region naval terrain and `definition.csv` province terrain.

- **Centralized AST Visitor:** File edit performance optimization by introducing a centralized AST visitor.

### 🔧 Changed

- **Refactored workspace file watcher** to properly track file creations, changes, and deletions.

- **VFS refactor:** Refactored the Virtual File System and how it overrides existant vanilla files to make it more reliable and allow submod support.

- **Rewrote `README.md`** to better describe the current functionality of the extension.

### 🩹 Fixed

- **Fixed URI-to-file-path conversion for call hierarchy and symbol rename** for Windows users.

## [v0.14.1] - 2026-06-03

### ✨ Added

- **Added a prompt offering to switch to the custom VSCode theme for workspaces where HoM is active.**

### 🩹 Fixed

- **Corrected `README.md` to mention the higher minimal VSCode version requirement to v1.82.0.**

## [v0.14.0] - 2026-06-03

***The home stretch to v1.0.0 is here.***

### ✨ Added

- **Huge semantic highlighting improvements:**

  - **Custom Light/Dark VSCode theme:** Introduced a custom Hearts of Modding VSCode theme that greatly expands the potential for richer semantic highlighting.

  - **Semantic highlighting for localization and `.csv` map files** with the new custom Hearts of Modding VSCode theme set.

- **Validation for country tags in localization commands.**

- **Expanded state scanner:** Validation for custom resources, buildings, and state categories, with expanded semantic highlighting.

- **Country metadata scanner:** Scan and validate `country_metadata/*.txt` GFX.

- **Added more missing keywords to semantic highlighting.**

### 🔧 Changed

- **Bumped up the minimal VSCode version requirement to v1.82.0.**

- **Massive internal LSP refactor:**

  - **Split `advanced_validation.rs` and `backend.rs` into a more coherent code structure.**

  - **Implemented Reverse Index for localization, and String Interning** for memory optimization wherever possible.

  - (finally) **Sorted and organized the 80+ flat Rust files into separate directories.**

  - **Switched from `malloc` to `@emberglazee/jemalloc`** (personal `jemalloc` fork fixing Windows support) resulting in lower RAM usage.

## [v0.13.0] - 2026-06-01

### Changed

- **Improved semantic token highlighting for ideology, idea, national focus, and music definitions.**

## [v0.12.1] - 2026-06-01

### Changed

- **Move trigger, effect, and modifier definitions to a static JSON file** rather than a hardcoded Rust file.

## [v0.12.0] - 2026-06-01

### Changed

- **Continued general LSP refactors** to increase maintainability and improve the code architecture. I do not wanna end up like [PirateSoftware](https://youtu.be/HHwhiz0s2x8?t=250).

## [v0.11.3] - 2026-05-29

### Changed

- Several more miscellaneous LSP optimizations to ensure a smoother experience.

### Fixed

- **Wrongful diagnostics column calculation for localization:** A sequel to the **Critical localization-related LSP crash** in v0.11.2. Fixed wrongful diagnostic offsets when the line had UTF-16 characters like the paragraph sign.

  - > my brain hurts

## [v0.11.2] - 2026-05-29

### Changed

- Several more optimizations for the LSP to ensure a smoother experience.

### Fixed

- **Critical localization-related LSP crash:** Fixed an LSP crash when trying to autocomplete after the paragraph sign (for color codes) in localization, caused by incorrect handling of 1 UTF-16 code unit vs 2 UTF-8 bytes.

## [v0.11.1] - 2026-05-29

### Changed

- **Localization key overrides:** Now there's a warning for duplicate localization keys only if they are defined twice in the mod, as vanilla game overrides are intentional (in most cases).

- **Localization regex optimization:** Compile regular expressions outside of localization validation functions, solving a critical performance bottleneck during workspace validation.

  - Applies to both localization validation and preview.

### Fixed

- **Flat color code stacking:** The localization parser no longer stacks the color codes, which led to wrongful `unclosed_color_code` warnings.

  - e.g., `§4To fight for liberty and new §2freedoms!§!` is now okay.

## [v0.11.0] - 2026-05-28

### Added

- **Custom color code validation:** Scanning .gfx files for custom defined color codes in `bitmapfonts = { textcolors = { ... } }` blocks to validate against. No more just hardcoded vanilla ones.

- **Incremental scanner:** Re-run the corresponding single-file parser on file save.

### Fixed

- **LSP memory leak:** Fixed not clearing memory (raw text and parsed AST) when closing documents (files).

- **Duplicate configuration event listeners:** Fixed a potential client-side leak where if `startServer` was to be called multiple times it would register duplicate configuration event listeners.

- **Duplicate victory point diagnostics:** Fixed the victory point validation to prevent any duplicate diagnostics.

- **Ignored province-level building count validation:** Now correctly validates province-level building counts.

- **Modern character definitions ignored:** Now detects the character type using the bare role names as well (`create_field_marshal` -> `field_marshal`).

- **High memory usage tracker CPU overhead:** Now only refreshes the LSP process to get the memory usage information, not all processes running on the system.

- **Static indices after startup:** The LSP now does incremental parsing of files that have been edited and saved after the LSP startup. (**Incremental scanner**)

## [v0.10.0] - 2026-05-27

### Added

- **AST cache:** Eliminated the bottleneck of having one document be parsed multiple times every single change in the document. Now it is parsed only once per change into the in-memory AST cache.

- **AI area and Continent scanner:** Handle `common/ai_areas` and `map/continent.txt`.

- **Texture path validation:** Added validation for texture paths in `.gfx` and `.gui` files.

- **Abstract Directory Traversal:** Reduced LSP boilerplate by introducing a new `walk_and_parse_files` function, which abstracts away the common pattern of traversing directories and parsing files, improving code maintainability.

### Changed

- **Migration to `tower-lsp-server`:** Migrated from `tower-lsp` v0.20.0 to `tower-lsp-server` v0.23.0 (a community fork with continued support), including a slight LSP refactor for the breaking changes.

- **Optimize case-insensitive key checks:** Optimized the way the LSP performs case-insensitive checks for keys to lessen the parsing processing overhead.

### Fixed

- **Undo escaped square brackets (v0.8.0):** Anything other than newlines (`\n`) and escaped double quotes (`\"`) is considered invalid escape sequences by the HOI4 parser, this includes square brackets. The code action to escape square brackets has been removed, and the diagnostic message has been changed to reflect this.

- **Test modules in release build:** Fixed accidentally including development test modules in release LSP builds for the extension.

## [v0.9.0] - 2026-05-26

### Added

- **Country Scanner:** Parse, validate, and syntax highlight country tags.

### Changed

- **Major LSP refactor:** Continued LSP refactors to increase modularity and improve maintainability.

- **Improved Scripted Trigger and Effect Semantic Highlighting**: Now correctly highlights scripted triggers and effects, the same as custom advancemenets, characters, etc.

### Fixed

- **Wrongful idea GFX lookup logic:** Now replicates the correct in-game behavior of looking up the idea GFX.

  - > thank you hoi4 wiki, very cool

## [v0.8.1] - 2026-05-26

### Added

- **Custom Advancements Semantic Highlighting:**

  - Achievement names (from both regular and custom achievements) now receive TYPE (entity) highlighting in semantic tokens, making them visually distinct from keywords and plain strings.

  - `custom_achievement`, `custom_ribbon`, `key`, and `achievement` are now recognized as hardcoded keywords in semantic tokens.

### Fixed

- Fixed achievement scanner to properly handle `custom_achievement` and `custom_ribbon` blocks. The scanner now extracts identifiers from inner `achievement` and `key` fields in addition to the block key itself, supporting both naming conventions used by mods.

## [v0.8.0] - 2026-05-24

### Added

- **AI strategy plan support:** Parse, validate, and provide expanded syntax highlighting for `common/ai_strategy_plans/*.txt`.

- **Expanded character support:** Better syntax highlighting, validation, and completions for characters, including better portrait validation.

- **Handle escaped square brackets in localization.**

  - Having literal text inside square brackets was already handled 'literally' by HOI4 but there is no indication of intent: was it meant to be literal text or is it an invalid command? This addresses it by offering to 'escape' (e.g., `-[NON-EXISTANT]-` -> `-\[NON-EXISTANT\]-`) the square brackets with backslashes. They're correctly parsed by the HOI4 localization parser and show the intent of this being meant as literal text.

### Changed

- **Huge Rust LSP refactor:** Refactored the LSP server code to be more modular and maintainable.

### Fixed

- Stop the conflicts between TextMate and LSP semantic syntax highlighting by reducing the TextMate scope to the structural basics.

- Don't highlight entity references when a string value's parent assignment key is one of `name`, `desc`, `custom_description`, or `text`.

- Fix handling escaped square brackets in localization preview.

## [v0.7.0] - 2026-05-23

### Added

- **Expanded Leader Ability Intelligence:**
  - Added validation for ability definitions: warns on missing `name`/`desc` localization keys, missing required fields (`cost`, `duration`, `type`), and missing `ai_will_do` block (AI will never use the ability).
  - Enhanced ability scanner to extract additional fields: `cancelable`, `cooldown`, `icon`, and block presence indicators (`allowed`, `unit_modifiers`, `one_time_effect`, `ai_will_do`).
  - Built-in fallback of 10 vanilla ability names for completions when no ability files exist in the workspace.
  - Semantic highlighting now uses token type `TYPE` for ability names (e.g. `force_attack`) to make them visually distinct from keywords.
  - `unit_modifiers` blocks now display formatted modifier tooltips on hover.
  - `one_time_effect` blocks now show a summary of contained effects on hover.
  - Added `has_ability`, `add_ability`, `remove_ability` to semantic highlighting and TextMate grammar.
  - Warning diagnostics for unknown ability names in `has_ability`/`add_ability`/`remove_ability` values.
- **Hover Documentation:**
  - Added hover documentation for `add_ability` and `remove_ability` effects.
  - Richer ability hover card now shows cooldown, cancelable flag, icon, and block presence.
- **Document Symbols:** Ability files now show `ability` blocks as `METHOD` symbols in the outline view with proper child classification for `duration`, `cooldown`, `type`, `sound_effect`, and `cancelable`.
- **Scope Inference:** Files in `common/abilities/` now start with `Character` scope for more accurate trigger/effect validation.

### Changed

- Added `name`, `desc`, `type`, `icon`, `sound_effect`, `cancelable`, `allowed`, `cooldown` to semantic token keyword highlighting.

- Added `alwaystransparent` to the casing styling check.

- Numerous LSP performance optimizations.

- Proper Workspace-wide rename symbol support, including for files that aren't opened in the editor.

- Extensive modernization throughout the LSP codebase and adopting Rust 2024 idioms by addressing `cargo clippy` errors and warnings.

### Fixed

- Properly parse localization keys with dashes (`-`) in them (TextMate syntax highlighting).

- Proper float number parsing fallback to a number type.

## [v0.6.1] - 2026-05-22

### Changed

- Optimized the localization parser to fix a performance bottleneck.

- Added `containerWindowType` and `origo` to the keyword casing styling check.

- Added the trailing newline check in the "Fix all styling issues" bulk code action.

- Updated Rust LSP and extension dependencies.

## [v0.6.0] - 2026-05-17

### Added

- **Enhanced Adjacency Support:**
  - Improved `adjacency_rules.txt` scanning to extract `required_provinces` and `icon` data for use in tooltips and validation.
  - Added context-aware hover tooltips for `adjacencies.csv` that resolve province IDs (Start, End, Through) into their terrain/type and display full rule details for rule references.
  - Added completions for adjacency rule names in `adjacencies.csv` and for all `adjacency_rule` fields and sub-blocks in `adjacency_rules.txt`.
  - Implemented specialized validation for `adjacency_rules.txt` to verify that all province IDs in `required_provinces` exist in the workspace.
  - Added a sea-adjacency validation hint for `adjacencies.csv` entries missing a Through province.
  - Expanded TextMate grammar to highlight `adjacency_rule` and its associated fields (`required_provinces`, `icon`, `contested`, etc.).
- **Integrated CSV Support:**
  - Implemented a specialized CSV formatter (`csv_parser.rs`) for map definition and adjacency files. It provides semantic alignment by padding columns with spaces to match the maximum width of each column across the entire file.
  - Added support for the standard LSP `documentFormatting` command for `.csv` files.
  - Exempted `.csv` files from standard Paradox script styling checks (indentation, trailing whitespace) to allow for custom tabular formatting.
- **Context-Aware Hover Refinements:**
  - Improved the LSP's identifier resolution to track the "context key" (parent assignment or block name) during AST traversal.
  - Restricted Province, State, and Strategic Region tooltips for integers to only appear when the surrounding context is relevant (e.g., inside `provinces = { ... }` or assigned to `owns_state`). This significantly reduces false-positive tooltips when hovering over generic numbers like quantities or years.
  - Enabled hover and navigation support for `Number` and `Boolean` values in the AST, allowing tooltips to appear when hovering directly over values, not just their keys.
- **Bug Fixes:**
  - Fixed a false-positive where specialized map data validation and hover tooltips were incorrectly applied to regular script files named `buildings.txt` (e.g., `common/buildings/00_buildings.txt`). These are now strictly restricted to files in the `map/` directory.
  - Fixed a diagnostic bug where `remove_ideas = all` was flagged as an "Unknown idea". The `all` keyword is now recognized as valid within this context.
- **Map Validation Improvements:**
  - Added specific validation for `map/buildings.txt` to warn about empty lines, which are counted as errors by the HOI4 engine.
  - Added a styling exception for `map/buildings.txt` to suppress the end-of-file newline diagnostic, preventing forced empty lines at the end of the file.

- Added an option to bulk fix all styling issues in a file.

## [v0.5.4] - 2026-05-16

### Added

- **Idea Picture Resolution & Validation:**
  - Implemented engine-accurate resolution for the `picture` field in country ideas. The extension now strictly prepends the `GFX_idea_` prefix to the `picture` attribute value, matching HOI4's internal sprite lookup.
  - Added support for graphical culture fallbacks. Validation and hover resolution now intelligently check for culture-specific variants (e.g., `_middle_eastern_2d`) when the base sprite is not found.
  - Added default picture resolution: if the `picture` field is omitted, the extension automatically validates against the implied `GFX_idea_[videa_name]` sprite.
  - Introduced a specialized internal `Idea` scope to correctly handle these context-sensitive resolution and validation rules within idea definition blocks.
- **UI Keyword Casing Diagnostic:** Expanded the keyword casing check to include `orientation` and `buttonType`. The extension now flags non-standard casing (e.g., `Orientation` or `buttontype`) in `.gui` and script files, providing links to interface modding documentation and a bulk fix to standardize casing across the entire file.
- **Major TextMate Grammar Expansion:** Significantly expanded the base TextMate syntax highlighting using official engine documentation and vanilla file analysis to provide richer, high-fidelity colors without relying on the LSP.
  - Categorized highlighting for hundreds of Effects, Triggers, and Modifiers extracted directly from the HOI4 documentation.
  - Added specialized highlighting for scopes (`ROOT`, `FROM`, etc.), 3-letter country tags, and event IDs.
  - Improved variable highlighting for `[v?var]` and scoped variables (e.g., `var:tag@name`).
  - Added full support for GUI files (`.gui`), including component types (`containerWindowType`, `buttonType`, etc.) and common UI properties (`font`, `clipping`, `shortcut`).
  - Improved numeric highlighting to support double-percentage values (e.g., `100%%`) commonly used in UI layouts.
  - Added highlighting for punctuation (braces/brackets) and hundreds of additional top-level blocks and effects.
  - Localization grammars now correctly highlight numeric color codes and bindable `$VAR$` variables.
- **Enhanced Leader Ability Support:** Expanded semantic highlighting for leader abilities to include key fields like `cost`, `duration`, `one_time_effect`, and `unit_modifiers`, ensuring better visual hierarchy in ability definition files.
- **Refined Hybrid Syntax Highlighting:** Improved the balance between TextMate and Semantic highlighting. Semantic tokens are now more conservative, only applying to known HOI4 keywords, operators, and variables. This ensures that TextMate's specialized colors for identifiers, country tags, and scopes are preserved and no longer overwritten by generic LSP tokens.

### Fixed

- **Scoped References in Ideology Fields:** `ideology = ROOT` (and other scoped references like `FROM`, `PREV`, `THIS`, `OWNER`, `CONTROLLER`, `CAPITAL`) are now recognized as valid runtime scope references instead of being flagged as unknown ideologies. This pattern is used extensively in vanilla HOI4 and workshop mods for `start_civil_war`, `add_popularity`, and similar effects.

## [v0.5.3] - 2026-05-16

### Added

- **Sound Effects Support:**
  - Added sound effects, sounds, falloffs, and sound categories to Workspace Symbols (`Ctrl+T`), enabling direct navigation to sound asset definitions.
  - Added validation for `sound_effect` references in ability files, warning when referencing undefined sound effects.

### Fixed

- **VFS-Aware Sound Effect Validation:** Sound effect scanner now scans `integrated_dlc/` and `dlc/` directories from the HOI4 game path, eliminating false-positive "Unknown sound effect" warnings for vanilla sound effects defined in DLC files.

### Removed

- Removed .cwt (CWTools) schema parsing and validation to be replaced with an alternative in a future version.

## [v0.5.2] - 2026-05-16

### Changed

- Updated VSCode extension dependencies, cleaned up unused dependencies.

- Bundle VSCode extension with `esbuild` for better performance.

## [v0.5.1] - 2026-05-16

### Added

- Added static modifiers to workspace symbols.
- **Cross-File Localization Duplicate Detection:** Added a warning diagnostic for localization keys defined in multiple files across the workspace.
- **VFS-Aware Overrides:** Duplicate localization warnings intelligently respect the `replace/` folder priority, suppressing warnings when an override is intentional.

### Changed

- Updated the LSP server Rust edition to 2024, reformatted the project code, updated some dependencies.
- **Streamlined Localization Versions:** Updated validation to always flag localization version numbers (e.g., `:0`) as unnecessary. Research confirms these are purely for internal Paradox translation tracking and ignored by the game engine.

### Fixed

- **Commented Localization Parsing:** Fixed an issue where the parser incorrectly interpreted commented-out localization keys as valid entries when they were preceded by specific multi-byte characters, resolving false positive duplicate key warnings.
- **Localization Version False Positives:** Fixed a bug where version numbers were incorrectly flagged due to improper file path tracking during duplicate checks.

## [v0.5.0] - 2026-05-15

### Added

- **Leader Abilities Support:**
  - Added full support for parsing and visualizing leader abilities from `common/abilities/`.
  - Tooltips display name, description, cost, duration, and associated sound effects.
  - Hover, completion, goto definition, rename, and workspace symbols are now supported for leader abilities.
- **Scripted Localisation Support:**
  - Implemented `scripted_loc_scanner` to index scripted localization from `common/scripted_localisation/`.
  - Fixes false-positive `invalid_loc_scope` warnings in localization files when referencing valid scripted localizations.
  - Scripted localizations are now fully integrated with Hover previews, Goto Definition (`F12`), and Workspace Symbols (`Ctrl+T`).
- **State Cross-Referencing & Intelligence:**
  - Implemented a fast `state_scanner` to parse all state definitions from `history/states/`.
  - Hovering over state IDs in triggers/effects (e.g. `owns_state = 123` or `any_state_of = { 123 }`) will dynamically look up and display the corresponding state's ID, its localized in-game name, and its definition source file.
  - States are now fully searchable through Workspace Symbols (`Ctrl+T`) by both their ID (e.g. `123`) and their localized name (e.g. `Texas`).
- **Workspace Symbols Update:**
  - Added support for sub-ideologies in Workspace Symbols (`Ctrl+T`), which now displays the sub-ideology and its parent ideology context.
  - Added support for localization keys in Workspace Symbols. The search will fuzzy-match against all parsed localization string keys, displaying them as `Localisation` entries. Results are capped at 1,000 matches to ensure IDE responsiveness while searching across potentially huge localization databases.
- **Map & Logistics Intelligence:**
  - **Custom Map Configurations:** Added support for parsing `map/default.map`. The extension dynamically reads the `definitions` and `adjacencies` assignments so that renamed mapping files (e.g. custom `definition.csv` names) receive full validation, highlighting, and tooltip support. Textmate rules have been updated to recognize `.map` files as native script.
  - **Deep CSV Validation:** Integrated `definition.csv` and `adjacencies.csv` directly into the document validation pipeline. The extension performs rigorous structural checks (e.g., ensuring exact column counts, validating bounds for RGB values, verifying province types and coastal booleans, checking coordinates).
  - **Column-Snapping Tooltips:** Hovering over map `.csv`, `unitstacks.txt`, or `buildings.txt` definitions now identifies the exact column your cursor is under and displays specific, contextual metadata (e.g., resolving a Province ID column into its terrain and coastal status, or highlighting exactly what coordinate a specific integer maps to).
  - **Logistics Scanner:** Added full support for `supply_nodes.txt` and `railways.txt`, exposing them to Workspace Symbols and validating their Province IDs.
  - **Map Objects Scanner:** Parses `buildings.txt`, `unitstacks.txt`, and `weatherpositions.txt`. This enables "Jump to Definition" for map buildings/objects, validates State and Province assignments, and provides contextual hover metadata for weather positions (Strategic Region lookup).
  - **Adjacencies & Rules:** Implemented parsing for `adjacencies.csv` and `adjacency_rules.txt`. This enables cross-referencing of straits and impassable borders, and validating province connectivity rules. Descriptive header lines in `adjacencies.csv` are now correctly handled and skipped during validation.
  - **Strategic Regions:** Added `strategic_region_scanner` to process `map/strategicregions/*.txt`.
  - **Enhanced Validations:** Direct document validation now supports `.csv` and `.txt` map definition files, highlighting invalid province/state references inline without needing script AST parsing.

### Fixed

- **Parser & Styling Robustness:**
  - Fixed a critical off-by-one error in `quoted_string` range calculations. This resolves a bug where the styling engine would incorrectly insert extra spaces before the assignment operator when using quoted keys (e.g., in bookmark files).
  - Fixed an issue where strategic region files bypassed general semantic and styling checks. They now receive full validation, including assignment operator spacing and brace placement rules.
  - Fixed a validation bug in `adjacencies.csv` where the column header was incorrectly flagged as an invalid ID.

### Notes

Because this version also scans the map files expect a major jump in extension memory usage in total conversion mod code bases. You can track Rust LSP server memory usage in the status bar with the `HOI4: Show Memory Usage` command.

## [v0.4.0] - 2026-05-12

### Added

- **Character Modding Support:**
  - **Comprehensive Character Scanner:** Recursively indexes character definitions from `common/characters/`, parsing traits, skills, roles, ideologies, and portraits.
  - **Rich Hover Visualizations:** Hovering over character IDs now displays their localized name, defined roles (advisor, country leader, unit leaders), their specific stats (attack, defense, planning, logistics, etc.), and their associated traits.
  - **Portrait Previews:** Sprite (`GFX_...`) or direct file paths (`"gfx/leaders/..."`) for character portraits are dynamically resolved and linked in the tooltip for quick viewing.
  - **IDE Integration:** Added character entities to Workspace Symbols (`Ctrl+T`), enabling direct navigation to definitions.
  - **Rename Refactoring:** Full support for renaming character identifiers across all script usages (e.g., `recruit_character`, `has_character`).
  - **Syntax Highlighting:** Added semantic highlighting coverage for character-specific keywords (e.g., `characters`, `portraits`, `field_marshal`, `corps_commander`).
- **Comprehensive Trigger, Effect, and Modifier Support:**
  - Added built-in support for over 550 individual HOI4 triggers, over 530 effects, and over 550 modifiers based on the official documentation.
  - Tooltips, autocompletion, and syntax highlighting are now fully operational for virtually all game triggers, effects, and modifiers.
- **Smart Localization Fixes:**
  - **Unescaped Quote Detection:** Added a context-aware diagnostic that identifies unescaped double quotes *inside* localization values while ignoring valid delimiters and comments.
  - **Quick Fixes:** Added both individual "Escape double quote" and bulk "Escape all unescaped double quotes in this file" code actions.
- **Advanced Localization Support (Patch 1.15+):**
  - **Contextual Objects:** Support for 1.15 objects like `IndustrialOrg`, `SpecialProject`, `PurchaseContract`, and `Ace`.
  - **Ternary Logic:** Full validation and preview support for conditional localization: `[v(Object.Property ? TRUE_KEY : FALSE_KEY)]`.
  - **Localization Formatters:** Support for `<formatter>|<token>` syntax (e.g., `tech_effect|id`).
  - **Bindable Localization:** Support for `$VAR$` style bindable variables within localization strings.
  - **New Formatting Codes:** Added support for `^` (SI units) and `%%` (literal percentage sign) in variable blocks.

### Changed

- **Backend Upgrades:**
  - Updated the Rust toolchain target to 1.95.0.
  - Bumped core dependencies including `tokio` (v1.52.3), `nom` (v8.0.0), `dashmap` (v6.1.0), and `sysinfo` (v0.39.1) for improved stability and performance.
- **Improved Localization Parser:**
  - Added support for hyphens (`-`) in localization keys to match native game behavior.
  - Recognized over 10 additional localization commands (e.g., `GetDateText`, `GetBopTrendTextIcon`).
  - Improved UTF-8 BOM handling to prevent rare parsing offsets.
- **VFS Priority:** Refined the workspace scanner to ensure files in `/replace/` subdirectories correctly override keys from standard folders.

### Fixed

- **Workspace Symbols Path Resolution:** Fixed an issue where `Url::from_file_path` incorrectly generated invalid paths like `//./` for workspace symbols and call hierarchies on relative paths. Paths are now correctly resolved to their absolute form before parsing.

## [v0.3.0] - 2026-05-10

### Added

- **Diagnostic Infrastructure Overhaul:**
  - **Unique Diagnostic Codes:** Introduced a standardized coding system with the `HOM` prefix (e.g., `HOM001` for Parse Errors, `HOM1002` for Building Levels). This enables easier filtering and future suppression rules.
  - **Diagnostic Related Information:** Implemented support for linking diagnostics to other parts of the codebase (e.g., linking a validation error to a specific building definition).
  - **New Diagnostic Tags:** Redundant localization version numbers are now tagged as `Unnecessary`, allowing editors to render them with faded/greyed-out styling.
  - **Unified Metadata:** All diagnostics now consistently report "Hearts of Modding" as their source for better attribution in the Problems view.
- **Workspace-Wide Awareness:**
  - **Automatic Workspace Scan:** The server can now perform a full recursive scan of all `.txt` and `.yml` files in the mod directory upon initialization.
  - **Toggleable Scanning:** This feature is **off by default** and can be enabled via `hoi4.validator.workspaceScan.enabled` or the new **HOI4: Toggle Workspace Scan** command.
  - **Custom Ignore Patterns:** Added `hoi4.validator.ignoreFiles` configuration. Supports regex patterns to completely exclude files or directories from diagnostics and intelligence features (References, Rename).
  - **Proactive Reporting:** You can now see all errors and warnings across your entire mod without needing to open every file manually.
  - **Mod Scope Isolation:** The full scan is strictly limited to the mod workspace, ensuring you aren't flooded with diagnostics from base game files.

### Changed

- **Improved Parser Robustness:**
  - Added support for `|` (pipe) and `*` (asterisk) characters in identifiers, fixing parsing errors in complex effect tooltips and SI-unit localization formatters.
  - Refactored internal diagnostic handling to a modular `validate_content` pipeline.
- **Internal Optimization:**
  - Cleaned up unused imports and suppressed dead code warnings across the server for a more stable build.
  - Improved workspace symbol search (`Ctrl+T`) by making fuzzy matching case-insensitive.

## [v0.2.2] - 2026-05-10

### Added

- MacOS ARM64 support.

### Changed

- Move README.md and CHANGELOG.md files from root into `client/` during extension compilation/packaging, otherwise the Marketplace is oblivious to them.

## [v0.2.1] - 2026-05-10

### Changed

- Bumped [fast-uri](https://github.com/fastify/fast-uri) from v3.1.0 to v3.1.2 ([security update](https://github.com/fastify/fast-uri/releases/tag/v3.1.2)) | [PR #1](https://github.com/emberglazee/hearts-of-modding/pull/1)

## [v0.2.0] - 2026-05-10

### Added

- **First-Class Achievement Support:**
  - Implemented `achievement_scanner` to index achievements and ribbons from `common/achievements/`.
  - Added specialized tooltips for achievements featuring custom headers (🏆/🎀), localized name/description previews, and direct definition links.
  - Added validation for missing `_NAME` and `_DESC` localization keys.
- **Workspace Intelligence & Navigation:**
  - **LSP Rename:** Full support for renaming Events, Scripted Triggers, Scripted Effects, Ideas, and Variables across the entire mod.
  - **Call Hierarchy:** Added support for visualizing incoming and outgoing relationships for events and scripted entities.
  - **Workspace Symbols:** Added global fuzzy search (`Ctrl+T`) for all indexed HOI4 symbols (Events, Ideas, Traits, Achievements, Sprites, etc.).
  - **Document Symbols:** Added comprehensive outline view support for script files, categorizing logic into meaningful sections (Events, Focuses, Characters, etc.).
- **Advanced Validation Engine:**
  - Added `advanced_validation` module for complex logical checks.
  - **Deep Schema Validation (CWT Support):** Rewrote the schema engine to support the full CWTools specification, including cardinality (e.g., `## cardinality = 1..1`), severity levels, and recursive blocks.
  - **Enum Validation:** Now parses `shared_enums.cwt` to validate values against thousands of game-defined constants (DLCs, tech bonuses, etc.).
  - **Custom Mod Schemas:** Added support for project-level schemas; `.cwt` files in `.cwtools/` or `Config/` are automatically merged into the validation engine.
  - **Building Levels:** Validates that building levels in state history do not exceed their `max_level` defined in `common/buildings/`.
  - **Character Skills:** Validates character skill levels against limits defined in `common/defines/*.lua`.
  - **Victory Points:** Validates that victory point provinces are correctly located within their assigned state.
- **Rich Tooltips & Documentation:**
  - **Modifier Display:** Implemented a sophisticated modifier formatting service that converts snake_case to Title Case, handles percentage formatting, and uses ✓/✗ indicators for beneficial/detrimental effects.
  - **Enhanced Scopes:** Tooltips now show a "Scope Stack" to help track nested logic; added specialized headers for Achievement and Music contexts.
- **Localization Improvements:**
  - Expanded recognized localization commands from 15 to over 80 (e.g., `GetNameDefCap`, `GetPartySupport`).
  - Added support for localization version numbers in the parser.
  - Added detection and "Hint" diagnostics for unnecessary version numbers in localization files.
- **Asset Visualization:**
  - **Enhanced Color Picker:** Added support for RGB and HSV color formats with integrated color picker/presentation support.

### Changed

- **Improved Syntax Highlighting:**
  - Updated semantic token engine to recognize thousands of game triggers, effects, and links as keywords.
  - Achievement keywords (`possible`, `happened`, `ribbon`) now receive proper semantic highlighting.
- **Refined Parser:**
  - Improved identifier boundary checks and support for special characters.
  - Enhanced robustness when handling large blocks and complex assignments.

### Fixed

- Fixed color picker appearing for arbitrary sets of three numbers that weren't intended as colors.
- Fixed scope detection for state history files (properly identifying the `state` scope).
- Removed redundant achievement hover blocks that caused duplicate tooltips.
- Resolved various unused import and dead code warnings across the server.

## [v0.1.0] - 2024-05-09

### Added

- **Core Features:**
  - Initial implementation of CWT schema parsing for triggers and effects.
- **New Asset Scanners:**
  - Implemented Music scanner for `music/*.asset` and `music/*.txt` files. Tracks music assets, radio stations, and song assignments.
  - Implemented Sound scanner for `sound/*.asset` files. Tracks sounds, sound effects, falloffs, and categories.
- **Advanced Localization Support:**
  - Added first-class support for `.yml` localization files with full syntax highlighting and validation.
  - Added validation for bracketed scopes (e.g., `[vRoot.GetName]`) within localization strings.
  - Added validation for Paradox color codes (`§Y...§!`) and support for numeric color codes (`§5`).
  - Implemented "Cosmetic Localization Indentation" heuristic to improve visual hierarchy of localization variants (e.g., `_DEF`, `_ADJ`).
- **Refined Activation Logic:**
  - Added `hoi4.enabled` workspace setting to control extension activation per workspace.
  - Extension now prompts to enable itself when a `descriptor.mod` file is detected in a new workspace.
  - Language associations for `.txt` and `.yml` are now scoped to standard HOI4 directories (e.g., `common/`, `events/`, `localisation/`) to avoid hijacking unrelated files.
- **UI & Tooling Improvements:**
  - Added memory usage display for the language server in the status bar (toggleable via `hoi4.showMemoryUsage.enabled`).
  - Added emoji-based categorization in tooltips (🎵 for music, 📜 for rules, 🌐 for localization) to improve readability.
  - Hyperlinked file paths and textures in tooltips for direct navigation.
- **Styling & Formatting:**
  - Added code action to remove all trailing whitespaces in the file.
  - Added "Convert all mixed indentation to tabs in this file" code action.
- **Backend Enhancements (LSP Server):**
  - Updated parser to support identifiers starting with digits and containing special characters like `'` and `%`.
  - Improved robustness by handling UTF-8 BOM in script and localization files.
  - Expanded `Value::TaggedBlock` (e.g., `rgb { ... }`) to track internal ranges for better diagnostic precision.
  - Integrated `sysinfo` for real-time memory monitoring.

### Fixed

- Fixed not being able to parse bookmark files due to quoted identifiers for country tags.
- Fixed language server not reporting its memory usage correctly to the client.
- Fixed broad `.yml` file associations incorrectly applying to GitHub workflow files.
- Improved identifier boundary checks in the parser to prevent false positives for keywords like `yes`/`no` when part of a longer string.
- Fixed styling code action "Convert indentation to tabs" not doing anything.

## [v0.0.1] - 2026-04-26

Initial release.

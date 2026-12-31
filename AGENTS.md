# Hearts of Modding

VS Code extension for HOI4 modding. Two-part architecture: `client/` (TypeScript VS Code extension) + `server/` (Rust LSP server, `tower-lsp-server` + `tokio` + `tikv-jemallocator`, Rust 2024 edition).

## Reference Docs (`hoi4-wiki/`)

When editing the extension's code (parser, scopes, triggers, effects, semantic tokens, validation, etc.), consult the `hoi4-wiki/` directory first. It contains **Paradox Wiki-format** HOI4 modding reference pages scraped from the official wiki, organized by category:

| Category | Contents |
|----------|----------|
| `scripting/` | Event modding, national focus modding, decision modding, idea/ideology, unit, equipment, technology, doctrine, division, character, building, MIO, country creation, cosmetic tags, balance of power, autonomy/state, achievements, AI modding, AI focuses, faction, bookmark, resources, scripted GUI |
| `documentation/` | Reference: triggers, effects, scopes, modifiers, defines, localisation, on-actions, data structures, ideology modding |
| `graphical/` | Interface modding, graphical assets, entity modding, particle/posteffect/font modding |
| `cosmetic/` | Portrait modding, namelist modding, music/sound modding |
| `map/` | Map modding, strategic region modding, state modding |
| `other/` | Mod structure, mods, nudger, troubleshooting, console commands |

These pages use Paradox Wiki markup (`{{version|1.12}}`, `{{path|events/}}`, `{{Main|Scopes}}`, `<pre>` blocks, `{|` wiki tables) but are otherwise plain markdown. They are the canonical reference for how HOI4 mod files are structured — the parser, scope inference, trigger/effect databases, and validator logic all relate directly to what's documented here. Read these files whenever you need to understand the underlying game mechanics that the extension operates on.

Categories roughly map to extension concerns: `documentation/triggers.md`, `documentation/effects.md`, `documentation/scopes.md` wire directly to `data/hoi4_data.rs` and `scope/scope.rs`; `documentation/localisation.md` to `parser/loc_parser.rs`; `scripting/event-modding.md`, `decision-modding.md`, `national-focus-modding.md` etc. inform scanner logic and semantic token behaviour.

`docs/superpowers/specs/` carries approved design specs (e.g. definition blocks, game rules); `docs/design/` and `docs/plan/` hold earlier working notes.

## Build & Dev

| Scope | Commands |
|-------|----------|
| Client | `cd client && npm install && npm run compile` |
| Server | `cd server && cargo build --release --locked` |
| Both + VSIX | `cd client && npm run package` |
| Rust tests | `cd server && cargo test --locked --bin hom-lsp` — the bin target holds the suite; plain `cargo test` also runs empty secondary targets whose `0 tests` block can be the last output |
| Rust lint | `cd server && cargo clippy --all-targets --locked -- --deny warnings` (CI runs this same command on Linux + Windows; bare `cargo clippy` passes code CI rejects) |
| Rust check | `cd server && cargo check --all-targets --locked` |
| Rust format | `cd server && cargo fmt` (CI checks `cargo fmt --check`) |
| CLI analysis | `server/target/release/hom-lsp analyze <file> [--json] [--tokens] [--game <install>] [--no-game] [--workspace <mod root>] [--styling] [--scope-validation] [--no-scope-validation]` |

Client helpers in `package.json`: `npm run cargo:test`, `cargo:check`, `cargo:fmt`, `cargo:clippy` (run from `client/`), plus `check-all` (lint fix + fmt + check + clippy + test) and `check-all-package`.

**Toolchain:** Rust 2024 edition; `rust-toolchain.toml` pins **1.99.0** (rustfmt + clippy) and CI's `dtolnay/rust-toolchain@1.99.0` refs (4 in `.github/workflows/server-build.yml`) must be bumped together. `server/Cargo.toml` `rust-version = "1.95"` is the floor forced by `sysinfo`. Node >= 20.19 (CI uses Node 24).

**CLI analysis (`server/src/cli_analyze.rs`):** `hom-lsp analyze <file>` (or a bare `<file>`) drives the same `Backend` over an in-process socket — same scanners, rules and diagnostics payload as the editor, no JSON-RPC framing and no client handshake. Exit codes: 0 clean, 1 diagnostics found, 2 could not analyse. Diagnostic filters: `--min-severity`, `--fail-on <severity>`, `--ignore-code <code>` (repeatable), `--baseline <file>`, `--write-baseline <file>` (FNV-1a fingerprints of `relpath|line|code|message`). Other subcommands: `hom-lsp explain <CODE>` (description from `data/diagnostic_explanations.rs`), `hom-lsp errlog [<log>] [--json] [--top N]` (`cli_errlog.rs`), `hom-lsp loc-report <mod-root> [--json]` and `hom-lsp loc-sync <mod-root> <lang> [--dry-run]` (`cli_loc.rs`). Always pass `--workspace <mod root>` when analysing a copy outside the mod tree (otherwise every entity/tag/idea resolves as unknown); keep the `--workspace` directory small — with no `--workspace` the analysed file's parent becomes the scan root.

**CI / Release:**
- `build.yml` (push to main / PR): reusable `server-build.yml` runs `check` on Linux + Windows (`cargo fmt --check`, `cargo clippy --all-targets --locked -- --deny warnings`), `test` on 5 native targets (`cargo test --locked`: linux amd64, linux arm64, windows amd64, windows arm64, macos arm64), then builds 6 release binaries from 5 jobs (macos amd64 cross-built from the arm64 runner). Plus `lint-client` (`eslint`), `version-sync` (`client/package.json` == `server/Cargo.toml`), `package-extension` (stages the 3 primary binaries into `client/server-bin/`, packages the VSIX, writes `SHA256SUMS`).
- `release.yml` (`workflow_dispatch`, inputs `bump` patch/minor/major/none): the `bump` job is the ONLY writer of version files — `npm version --no-git-tag-version` in `client/` (rewrites `package.json` + `package-lock.json`), mirrors the version into `server/Cargo.toml` and the single `hom-lsp` version line in `server/Cargo.lock` (churn guard: exactly 1 added + 1 removed line), refuses an already-tagged version, and requires the matching `## [v<version>]` section in `CHANGELOG.md` before pushing. Downstream builds from the bump commit SHA; publishes the VSIX (3 bundled primaries), standalone binaries for all 6 combos + `SHA256SUMS`, the GitHub release, and the Open VSX package. Never hand-edit version files — only write the CHANGELOG section; `bump = none` re-releases an already-bumped tree.
- `requeue-starved.yml`: re-queues a failed Build run when its only failures are never-acquired runner jobs (GitHub's macOS runner starvation cancels jobs with zero steps, `runner_id: 0`); deliberately not wired to Release.

**VS Code debugging:** Use "Launch Extension" config (`.vscode/launch.json`). Binary resolution order falls back to `../server/target/release/hom-lsp`, then `../server/target/debug/hom-lsp`, if `client/server-bin/` has no binary for the platform.

**Validation-rule test convention:** never hand-build a `ValidationContext` literal — the struct has 42 fields and every new field breaks each literal. Use the shared builder instead: tests in `src/tests/` use `crate::test_support::TestCtx` (e.g. `TestCtx::new().with_file(path, content).walk(input, uri, scope, rules, visitors)`); rule modules' own `#[cfg(test)]` blocks use the same builder via `crate::test_support` (`TestCtx`, or `TestCtxRef::wrap_ref` when seeding an external `&ScannerData`). Prefer `.with_file(...)` (runs the real incremental scanner) over hand-stuffing DashMaps; promote a repeated raw seed to a named `with_*` method (e.g. `with_unit_types`, `with_ideas`, `with_event_namespaces`, `with_sprites`, `with_provinces`).

## Architecture

**Server module layout** (`server/src/`):

```
server/src/
├── main.rs               # LSP entrypoint + CLI `analyze` dispatch, module decls, jemalloc, UTF-16 utils, CancellationToken
├── lib.rs                # (empty — binary crate; tests live in --bin hom-lsp)
├── cli_analyze.rs        # in-process `hom-lsp analyze` over a private socket (same Backend, no transport setup)
├── cli_loc.rs            # `loc-report` / `loc-sync` localisation coverage and stub generator
├── cli_errlog.rs         # `errlog` triage (classify + group error.log entries)
├── error_log.rs          # error.log discovery/parsing + Backend::refresh_error_log
├── backend.rs            # Backend struct + ValidationCtx (both Deref → shared DocumentStore) + compute_pool (Rayon) + entity/completion caches
├── validation_engine.rs  # ValidationCtx pipeline (validate_content per-kind validators, check_semantic, check_styling) + Backend validate_document / validate_and_publish_closed coordinators
├── workspace_index.rs    # Backend validate_workspace scan driver, collect_workspace_files, find_references_in_root text search
├── semantic_context.rs   # SemanticContext: base/token keywords (ArcSwap), entity token context, lazy completion-entity cache
├── config.rs             # Config struct (ArcSwap + AtomicBool + AtomicU8 log_level + Regex fields)
├── document.rs           # Document layer: DocKind/classify_doc_kind, is_line_data_uri, DocumentSnapshot + DocView (Arc text, lazy LineIndex/RangeMapper), Backend::doc_view, DocumentStore (buffers, AST/loc caches, parse cancel tokens, debounce helpers)
├── log_level.rs          # LogLevel enum (error/warn/info/debug/trace, AtomicU8)
├── test_support.rs       # TestCtx / TestCtxRef builders for ValidationContext
├── data/                 # Static databases & shared data
│   ├── mod.rs
│   ├── diagnostic_explanations.rs # HOM code -> short description (generated from the code table; powers explain + code action)
│   ├── hoi4_data.rs      # Static DB — triggers/effects/modifiers + definitions + keyword/transparent block types + dynamic variables (hoi4_data.json, minified at build.rs); leader-role schema tables
│   ├── focus_filters.rs  # Focus search-filter definitions
│   ├── ideology_schema.rs # Static ideology validation sets (rules, sub-ideology keys)
│   ├── operation_schema.rs # Static operations schema (41 operation keys, phase-entry keys, ranges)
│   ├── scanner_data.rs   # ScannerData: manual DashMaps/DashSets/ArcSwap + Deref to generated StandardScannerFields (23 std map+index pairs), reverse indexes, dep graphs
│   ├── entity_lookup.rs  # Adapter over &ScannerData — find_definition, entity_at, EntityKind enum, etc.
│   ├── interner.rs       # String interning (InternedStr = Arc<str>) for DashMap keys
│   └── layered_value.rs  # VFS layering: LayeredValue<T> preserves vanilla→mod→submod layers
├── lsp/                  # LSP protocol handlers
│   ├── mod.rs
│   ├── handler.rs        # impl LanguageServer for Backend — LSP protocol method delegates
│   ├── bootstrap.rs      # initialize + initialized: workspace roots, VFS overlay build, scan join, watchers
│   ├── config_sync.rs    # did_change_configuration: applies settings blocks to Config + re-validation
│   ├── document_sync.rs  # did_open/did_change/did_save/did_close/did_change_watched_files lifecycle + debounced parses
│   ├── capabilities.rs   # Server capability advert + semantic-token legend (one table; server_capabilities())
│   ├── diagnostics_service.rs # DiagnosticsService: workspace_problem_uris bookkeeping + publish/clear transitions (open-doc vs workspace-owned)
│   ├── semantic_tokens.rs # Context-aware highlighting (script, .yml loc, .csv map files)
│   ├── inlay_hint_handler.rs # Inlay hints (idea prefix, loc previews/missing, @constants, translation overlay)
│   ├── folding_range_handler.rs # Folding ranges from live text (braces, comments, sections)
│   ├── selection_range_handler.rs # Expand-selection ladders (script AST, loc entries, CSV cells)
│   ├── document_highlight_handler.rs # Document highlights (script AST, loc keys/$refs$, CSV tokens)
│   ├── document_link_handler.rs # Document links (loc keys, sprites, textures)
│   ├── signature_help_handler.rs # Signature help (documented script block parameters)
│   ├── text_scan.rs      # Shared byte-span, line-offset, token and loc-entry helpers
│   ├── hover_handler.rs  # Hover docs (achievement/event/variable/scope context)
│   ├── completion_handler.rs  # Completion logic for script and localization
│   ├── code_action_handler.rs # Code actions (formatting, validation fixes)
│   ├── rename.rs         # Cross-file rename
│   ├── call_hierarchy.rs # Event relationship graphs
│   ├── document_symbols.rs # Document symbol provider
│   └── workspace_symbols.rs # Workspace symbol search
├── parser/               # HOI4 script parsers
│   ├── mod.rs
│   ├── parser.rs         # nom-based HOI4 script parser (complex identifiers)
│   ├── ast.rs            # AST definitions (ByteSpan-based, no owned strings)
│   ├── loc_parser.rs     # Localization .yml parser (+ validate_loc_file_name, validate_loc_spelling)
│   ├── loc_spelling.rs   # curated English misspelling table (binary-searched)
│   ├── script_formatter.rs # opt-in conservative .txt formatter (token round-trip verified)
│   ├── defines_parser.rs # Game defines parser (common/defines/*)
│   └── csv_parser.rs     # CSV file parser
├── scanner/              # File scanners + orchestration (51 files: 44 entity scanners + dep graphs, overlay, incremental, orchestrator, registry)
│   ├── mod.rs            # Registry — re-exports all scanner modules
│   ├── registry.rs       # `standard_scanners!` descriptor table (23 1:1 scanners: dirs, exts, scan fn, log) — generates ScannerData fields, lookup arms, HasPath, orchestrator batch
│   ├── orchestrator.rs   # Orchestrates all scans + load_assets
│   ├── incremental_scanner.rs # Partial rescans (descriptor-generated classify/update/remove/affected for standard 1:1 scanners) + special families (events/tech dep graphs, ideology tuples, decision categories)
│   ├── file_overlay.rs   # FileOverlay VFS — file-level override for script scanning
│   ├── event_dep_graph.rs # Event call-graph (forward + reverse edges)
│   ├── tech_dep_graph.rs # Technology prerequisite graph
│   ├── ability_scanner, ace_scanner, achievement_scanner, adjacency_scanner
│   ├── ai_area_scanner, ai_strategy_plan_scanner, bop_scanner
│   ├── building_scanner, character_scanner, continent_scanner
│   ├── country_scanner, decision_scanner, equipment_scanner
│   ├── event_scanner, event_namespace_scanner
│   ├── focus_scanner, gfx_scanner
│   ├── idea_scanner, ideology_scanner, logistics_scanner
│   ├── operation_scanner, operation_phase_scanner, operation_token_scanner
│   ├── map_object_scanner, modifier_scanner, music_scanner
│   ├── portrait_scanner, province_scanner, resource_scanner
│   ├── scripted_loc_scanner, scripted_scanner, sound_scanner
│   ├── sprite_scanner, state_category_scanner, state_scanner
│   ├── strategic_region_scanner, tag_alias_scanner
│   ├── technology_scanner, technology_tags_scanner
│   ├── terrain_scanner, trait_scanner
│   ├── unit_scanner, variable_scanner
│   └── oob_scanner
├── scope/                # Scope inference
│   ├── mod.rs
│   ├── scope.rs          # Scope enum + ScopeStack / resolve_entry_scope (ScopeCtx maps are Option)
│   └── scope_context.rs  # Scope-aware hover context
├── rules/                # Validation rules (trait-based + AstVisitor-based) — 31 rule modules + mod.rs/visitor.rs
│   ├── mod.rs            # ValidationContext struct + ValidationRule trait + ParentContext
│   ├── visitor.rs        # AstVisitor trait + centralized walk_script() (single AST traversal)
│   ├── registry.rs       # RuleSpec registry: semantic_registry(uri, scanner_data) — one entry per rule family
│   ├── abilities.rs, aces.rs, achievements.rs, ai_areas.rs, buildings.rs
│   ├── characters.rs, country_metadata.rs, country_tags.rs
│   ├── decisions.rs, descriptor.rs, events.rs, focus_cost.rs, focus_search_filters.rs
│   ├── gfx_textures.rs, ideas.rs, ideologies.rs, leader_role_skills.rs
│   ├── localization.rs, modifier_usage.rs, oob_regiments.rs, on_actions.rs, portraits.rs
│   ├── provinces.rs, sounds.rs, sprites.rs, state_definitions.rs
│   ├── strategic_regions.rs, terrains.rs, traits.rs, v2_scope.rs, variables.rs
├── validation/           # Formatting & semantic validation
│   ├── mod.rs
│   ├── advanced_validation.rs  # Diagnostic code constants (HOM001–HOM9001)
│   ├── formatting.rs     # Styling fixes (collect fixes, brace checks)
│   ├── modifier_format.rs # Modifier display formatting
│   └── suppression.rs    # `# hom-ignore` / `# hom-ignore-next-line` filtering
├── utils/                # Utility modules (10 files + mod.rs)
│   ├── mod.rs
│   ├── lsp_convert.rs    # RangeMapper (byte→UTF-16 col), to_byte_position, location/position helpers
│   ├── line_index.rs     # Precomputed index: O(1) UTF-16↔byte offset lookups for a line
│   ├── color_utils.rs    # Color-related utilities
│   ├── enhanced_color.rs # Enhanced color parsing
│   ├── fs_util.rs        # File system helpers (incl. WalkedDirs cycle guard)
│   ├── loc_preview.rs    # Localization preview rendering
│   ├── map_config.rs     # Map configuration helpers
│   ├── modifier_display.rs # Modifier display formatting
│   ├── mod_registry.rs   # Paradox mod registry path detection + submod resolution
│   └── symbol_search.rs  # Symbol search utilities
└── tests/                # 41 test modules (+ mod.rs); 872 #[test] fns in src (370 here, 502 inline across 61 files)
    ├── mod.rs
    ├── abilities.rs, architecture.rs, backend.rs, cursor_scope_flags.rs
    ├── decision_activation.rs, decision_highlight.rs, decision_state_target.rs
    ├── dependency_resolution.rs, events.rs, filename_checksum.rs
    ├── formatting.rs, history_countries_scope.rs, hover_scripted.rs
    ├── ideas.rs, ideologies.rs, leader_role_skills.rs
    ├── loc_columns.rs, loc_dups.rs, loc_empty.rs, loc_escapes.rs
    ├── loc_format.rs, loc_version.rs, map_crossfile.rs, modifier_usage.rs, on_actions.rs
    ├── oob_regiments.rs, operations.rs, parser_skip.rs, provinces.rs, red_reserved.rs
    ├── registry.rs, scope_blocks.rs, scope_parameters.rs
    ├── scripted_loc.rs, strategic_region_scope.rs, technology.rs
    ├── units.rs, utf16_conversion.rs, vanilla_scope_families.rs
    └── variables.rs, workspace_diagnostics.rs
```

**Key data flow:**

1. `main.rs`: a positional file path dispatches to `cli_analyze::run` (same `Backend`); otherwise it starts the stdio LSP `Server` with `LspService::new(Backend::new)`. `Backend::new()` builds `config.rs` + `ScannerData` + bounded `compute_pool` (Rayon) + `semantic_context::SemanticContext` (base/token keywords, entity token context via ArcSwap, lazy completion cache) + `DiagnosticsService` + `DocumentStore`.
2. `scanner::orchestrator` runs the scanner modules in parallel (standard 1:1 scanners driven by the `standard_scanners!` descriptor table through `scan_standard_scanners` + custom scans), populates `ScannerData` DashMaps (vanilla → dependency mods → workspace via `LayeredValue`); `data/hoi4_data.json` is embedded at compile time via `include_str!` (minified in `build.rs` into `OUT_DIR`). It holds `triggers` (~600), `effects` (~580), `modifiers` (~880), `definitions` (35 `BlockSchema`s — declarative definition blocks, separate from invocable entities), `scopes`, `keyword_block_types`, `transparent_block_types`, `dynamic_variables`.
3. `lsp::handler` receives LSP requests, uses debounced AST cache (`document_asts`) + loc parse cache (`document_locs`, open docs only) with per-document `CancellationToken` to cancel stale parses; `client_workspace_roots` is captured from `initialize` (`workspaceFolders`, falling back to `rootUri`) and is the only valid source of "the workspace root".
4. Semantic processing uses centralized `walk_script()` from `rules/visitor.rs` — single AST traversal calls both `AstVisitor` hooks + `ValidationRule::check_assignment`, replacing per-rule recursive walks. Heavy validation is dispatched to `compute_pool` via `ValidationCtx` (`Arc`-wrapped shared fields, `ArcSwap` roots) so the tokio event loop stays free; `run_in_compute_pool` wraps closures in `catch_unwind` and uses a oneshot.
5. `ValidationRule::check_block` handles only top-level cross-entry analysis (no recursion); `AstVisitor` hooks cover per-node recursion (`BuildingRule`, `CharacterRule`, `EventValidationRule`, `DecisionsRule`, `StrategicRegionRule`, etc.). Rule families are registered once in `rules::registry::semantic_registry(uri, &scanner_data)` as `RuleSpec` entries (id + optional rule/visitor hooks); `GfxTextureRule` is URI-scoped to `.gfx`/`.gui`.
6. `validation::formatting` collects + applies style fixes.
7. `scope::scope` tracks scope stacks for context-aware validation, hover, completion and goto-definition — shared `scope::scope::initial_scope_for_uri(uri)` per-file-type initial scope plus `ScopeStack::resolve_entry_scope(key, &ScopeCtx)` (no parallel resolver).
8. `did_change` / `did_save` / `did_change_watched_files` update scanner data through `incremental_scanner` and refresh every derived cache (token keywords, entity token context, completion cache) — never leave a scanner-derived cache stale after an edit.

## Extension

- **Version:** `0.35.0` — `client/package.json` and `server/Cargo.toml` are kept in sync (CI `version-sync` gate); the release `bump` job writes `package.json`, `package-lock.json`, `server/Cargo.toml` and `server/Cargo.lock` in one commit. Do not bump versions by hand.
- **Edition:** Rust 2024 (`server/Cargo.toml`); toolchain pinned in `rust-toolchain.toml` (1.99.0).
- **Allocator:** `tikv-jemallocator` 0.8.0 via the `emberglazee/jemallocator` fork (both `tikv-jemallocator` and `tikv-jemalloc-sys` patched in `[patch.crates-io]` at rev `034f0b2d`, bundled jemalloc 5.4.0). Do NOT gate jemalloc off any target without re-checking the fork's `gnu_target()` mapping first (jemalloc-sys hardcodes Unix host triples, incl. `aarch64-pc-windows-msvc` → `aarch64-w64-mingw32`).
- **Activation:** `workspaceContains:./descriptor.mod` — root-only glob. Extension activates on detection; LSP then auto-starts unless `hoi4.lsp.enabled` is false (user gets a prompt on first open if disabled). Toggle with `Hearts of Modding: Toggle LSP` command. All lifecycle transitions are serialized through a promise chain (`serialize()` in `extension.ts`) — `isRunning()` is blind during `Starting`/`Stopping`; a second toggle must see the decision locked, not just the action.
- **Key settings:** `hoi4.lsp.enabled`, `hoi4.lsp.suppressDisabledPrompt` (client-side prompt-dismissal), `hoi4.gamePath`, `hoi4.modPaths`, `hoi4.modRegistryPath`, `hoi4.validator.ignoreFiles`, `hoi4.validator.ignoreLocalization`, `hoi4.validator.workspaceScan.enabled`, `hoi4.validator.scopeValidationEnabled` (off by default, HOM004), `hoi4.styling.enabled`, `hoi4.styling.cosmeticLocalizationIndentation`, `hoi4.inlayHints.ideaPicturePrefix` / `localizationPreviews` / `missingLocalization` / `constantValues` / `translationReference` (all on by default, live-toggle with a `workspace/inlayHint/refresh` request), `hoi4.logLevel` (error/warn/info/debug/trace, default info), `hoi4.showMemoryUsage.enabled`, `hoi4.formatting.script.enabled` (script formatter, off by default), `hoi4.errorLog.enabled` (error.log diagnostics, on by default), `hoi4.themePromptDismissed` (client-side prompt-dismissal).
- **Commands:** `Toggle LSP`, `Set Game Path`, `Toggle Styling Checks`, `Toggle Workspace Scan`, `Toggle Scope Validation`, `Show Memory Usage`, `Toggle Workspace Theme`, `Show Log Panel` (ids `hearts-of-modding.*`).
- **Languages:** `hoi4` (`**/common/**/*.txt`, `**/country_metadata/**/*.txt`, `**/music/**/*.txt`, `**/portraits/**/*.txt`, `**/events/**/*.txt`, `**/map/**/*.txt`, `**/map/**/*.map`, `**/history/**/*.txt`, `**/script/**/*.txt`, `**/gfx/**/*.txt`, `**/descriptor.mod`, `**/*.mod`; extensions `.gui`, `.gfx`, `.asset`), `hoi4-localisation` (`**/localisation/**/*.yml`), `hoi4-csv` (`**/map/**/*.csv`), `cwt` (`.cwt`). `configurationDefaults` sets `files.associations` `**/gfx/fonts/**/*.txt` → `plaintext` (carve-out from the broad `gfx` glob; `filenamePatterns` has no negation) and `editor.acceptSuggestionOnEnter: off` + `editor.wordBasedSuggestions: off` for all four languages (prevents completion Enter hijack inside `key = {}`).
- **Client source:** `extension.ts` (activation, binary resolution/download/checksum/provenance, serialized lifecycle, commands, watchers, status bar, log panel), `logPanel.ts` (HoM Log webview), `bomChecker.ts` (client-side per-save BOM checks on open `.yml` files, raw-byte read because VS Code strips BOM from text buffers; server also emits HOM6005 from workspace scan), `locColorDecorator.ts` (loc `§X` colour + escape decorations).
- **Distribution** ships binaries as `hom-lsp-<os>-<arch>[.exe]` (e.g. `hom-lsp-linux-amd64`, `hom-lsp-win-arm64.exe`). CI builds 6 combos from 5 jobs — linux (`ubuntu-latest` amd64, `ubuntu-24.04-arm` arm64), windows (`windows-latest` amd64, `windows-11-arm` arm64), macos arm64 (`macos-latest`), plus macos amd64 cross-built from the arm64 runner. The VSIX bundles the 3 primary combos (`hom-lsp-linux-amd64`, `hom-lsp-win-amd64.exe`, `hom-lsp-macos-arm64`) in `client/server-bin/`; ALL 6 are published as standalone release assets alongside the VSIX and `SHA256SUMS`. The client resolves the binary by `(platform, arch)`: bundled if present, else cached in `globalStorageUri/hom-lsp/<extension version>/`, else downloads from the pinned `v<installed version>` release (falling back to `releases/latest`) into that cache, then local build fallbacks. Downloads enforce an overall 150 s budget (15 s checksum / 120 s binary per-request caps), write `.part` then rename, verify SHA-256 against the SAME base's `SHA256SUMS` with three states (404 `absent` may install unverified for older releases; 5xx/timeout `unavailable` retries/does not install; mismatch is terminal and never falls through to `latest`), and record origin in a `<binary>.origin` sidecar. Startup banner logs `Hearts of Modding v<ext> — hom-lsp v<srv> (<source>)`; a bundled version mismatch warns (stale `server-bin/`), local builds log info only, local-debug warns about slowness.
- **Packaging** does NOT copy `server/assets/` into `client/server-bin/` — `hoi4_data.json` is embedded into the binary at compile time (`include_str!` via `server/build.rs`, which minifies it into `OUT_DIR` first). `client/scripts/stage-binary.mjs` stages the native build for local `npm run package` and removes any stale `server-bin/assets` copy.

## Gotchas

- **String interning:** All DashMap keys use `InternedStr` (`Arc<str>`) from `data/interner.rs`. All scanner entity `path` fields use `InternedStr`. `HasPath::path()` derefs to `&str` automatically. A reverse file-path index (`retain_path!` macro) provides O(K) incremental updates instead of DashMap::retain O(N). The interner has a garbage collector for strings no longer referenced (can be triggered via `Interner::collect`).
- **UTF-16/UTF-8:** LSP uses UTF-16 code units, Rust uses UTF-8. The O(n) conversion functions (`byte_offset_to_utf16`, `utf16_to_byte_offset`) are in `main.rs`. For repeated conversions within the same line, use `utils/line_index.rs` (`LineIndex`) which precomputes the mapping for O(1) lookups. **For LSP emission** (diagnostics, hover, rename, symbols), use `utils/lsp_convert.rs::RangeMapper` — never pass `ast::Range` byte columns straight into `Position.character`. The legacy byte-based `ast_range_to_lsp` survives only as dead plumbing for the always-empty `related_information` path; new code must use `RangeMapper`. **For LSP inception** (comparing the client cursor to byte-based AST/loc ranges, e.g. `is_pos_in_range`), convert the UTF-16 `Position.character` to byte with `utils/lsp_convert.rs::to_byte_position(content, pos)` first. Do not shadow the global hover `position`; scripts use `find_identifier_at` which self-converts — double-converting corrupts multibyte lines.
- **Semantic tokens** override TextMate grammars. Provide highlighting for `.yml` localization files too (`lsp/semantic_tokens.rs`). `.csv` map files (definition.csv, adjacencies.csv) also get semantic tokens. Semantic tokens use triggers/effects/modifiers from `data/hoi4_data.rs` + scanner data + `definitions` block schemas as the single source of truth for keyword highlighting. Loc semantic token extraction uses byte-scanning (0xC2 0xA7 for §, no regex) — handles §X color codes, [...], $...$, `\\n`, and escaped quotes. Dynamic keywords (ideology-derived `_drift`/`_popularity`, building prefixes, modifier keys built from scanner data) are rebuilt into `token_keywords` (ArcSwap) after each scan while `base_token_keywords` stays immutable.
- **Ideology definitions (`rules`/`modifiers`):** the scanner captures rules, modifiers, faction modifiers, sub-ideology details and scalar fields on `Ideology`; `IdeologyDefinitionVisitor` validates rule booleans and modifier numbers plus sub-ideology keys (HOM3024–HOM3027, WARNING) only under `/common/ideologies/` (path gate resolved once per file via `ideology_schema::is_ideology_uri`, case and slash normalized). The `rules` block is a `ModifierBag` only in ideology files (the scope arm checks `is_ideology_uri`), so `can_guarantee_other_ideologies` (a Country-scoped modifier in the data) no longer reports HOM004 there while unrelated `rules` blocks keep scope checks. `definitions.ideology` documents the group body; sub-ideology bodies share its instance anchor, and completion short-circuits before parameter resolution inside `rules`/modifier bags/sub-ideology bodies; `can_be_randomly_selected` stays a global keyword.
- **Intelligence operations (`common/operations/*.txt`):** `operation_scanner` parses top-level `<id> = { ... }` blocks into `Operation { name, fields, phases, awarded_tokens, required_tokens, path, range }` (no container block); `operation_phase_scanner` / `operation_token_scanner` index `common/operation_phases` / `common/operation_tokens` as standard scanners (registry count 23). `OperationDefinitionRule` is a file-level `ValidationRule::check_block` (HOM3028–HOM3032, WARNING) reading the 41-key schema in `operation_schema.rs`, requiring `days`/`operatives`/`network_strength`/`phases`, and checking phase/token ids only while those registries are non-empty. `scope.rs` resolves `FROM.FROM` to State only under `/common/operations/` (the selected state of an operation with `selection_target`). Hover shows operation fields/phases/tokens plus phase/token definition links; operation keys come from the same schema table as static keywords; `EntityKind::Operation` is Class and `OperationPhase`/`OperationToken` are EnumMember.
- **Inlay hints** (`lsp/inlay_hint_handler.rs`): four providers, each gated by its own `hoi4.inlayHints.*` setting. (1) an idea's `picture = <name>` renders the implicit `GFX_idea_` prefix (bare values only; idea nesting via `visitor::is_idea_structure_key`; the prefix rule lives once in `rules::sprites::idea_picture_sprite_name`). (2) Localization previews: values of loc-bearing keys (classified by the shared `utils::loc_preview::loc_reference_kind` table, also used by document links: strict = `title`, `desc`, `flavor`, `custom_tooltip`, `confirm_text`, `confirm_title`, `prompt`, `failure_desc`, `success_desc`, `localization_key`; broad = `name`, `text`, `tooltip`, `*_tooltip`) show the resolved English text after the value. The label uses `utils::loc_preview::plain_preview` and the tooltip is `MarkupContent` markdown from `localization_entry_markdown` — the exact `### 🌐 Localization:` + Raw + rendered-Preview section the token hover builds, so the two display lanes cannot drift. A strict key with no entry shows `missing loc` (only when the loc index is non-empty, and literal-looking values via the shared `rules::localization::looks_like_literal_value` are skipped). Bare `Value::String` values only; dynamic `[...]` skipped; `.gfx`/`.gui`/`.asset` files skip localization hints and `name`/`text` are skipped in `common/scripted_localisation/` (same gates as HOM005). (3) File-local `@name = <scalar>` constants show `= <value>` at each use (whole-file declaration walk, case-insensitive, first wins; use scan is comment/quote aware, skips attached `resource@iron`, `@icon!` and every declaration token). (4) Non-English localization files show `⟵ English: <text>` after each entry whose key exists in the English loc index (language from the nearest `l_<language>:` header, entry parsing bounded to the requested line range, BOM-shifted), with the same shared display markdown as its tooltip. Every hint is UTF-16 via `RangeMapper`, filtered to `params.range`, and whole responses are sorted; `initialize`/`did_change_configuration` read the five settings and a live change sends `workspace/inlayHint/refresh`. vscode-languageclient registers the inlay-hint feature and handles the refresh request itself.
- **Folding ranges** (`lsp/folding_range_handler.rs`): computed from the live document text in one lexical pass, never the AST cache (`parse_block` consumes comments via `skip_ws_comments`, and `get_or_parse_ast` reparses inside the did_change debounce). Folds brace blocks with the closing line kept visible, 2+ consecutive full-line comments (`Comment`), and `###` section banners (`Region`) capped to the enclosing block and dropped when they would cross a brace fold. Localization files fold the `l_<language>:` body plus comment/section folds; line-data/CSV files only comment/section folds. vscode-languageclient registers the folding feature itself; the client has no code for it.
- **Selection ranges** (`lsp/selection_range_handler.rs`): candidate byte spans that contain the cursor are sorted by length and kept only while they strictly contain the previous span, ending at the whole document, so the first range contains the position and every parent contains its child. Script files mix the fresh AST (`get_or_parse_ast`: assignment statements, block interiors, quoted-string interiors, tagged wrappers) with a lexical pass (comments, quoted strings, brace interiors) and the cursor line/token; localization files use a line grammar (entry, key, quoted value, language section via the shared `loc_language_header`) with a BOM byte shift; line data splits the cursor line on `;` for cells. `vscode-languageclient` registers the SelectionRange feature itself; the client has no code for it.
- **Document highlights** (`lsp/document_highlight_handler.rs`): script files walk the fresh AST and mark assignment keys and tagged-block names WRITE (comparison-operator keys such as `x > 0` are READ), unquoted identifier values READ, and quoted strings, numbers and booleans TEXT; quoted strings match by raw inner text from `scan_lexical`, with `quoted_inner` handling escapes and unterminated spans. Localization files match loc keys (WRITE) and `$KEY$` names (READ, range is the name inside the sigils); line data matches identical tokens as TEXT. When the cursor is not inside a modelled occurrence (comment word, loc value prose, parse-recovery gap) the handler falls back to plain `identifier_spans` token matches with TEXT because registering a provider replaces VS Code's built-in word highlighter. `lsp/text_scan.rs` holds the shared byte-span, line-offset, token and loc-entry helpers used by both selection ranges and document highlights. `vscode-languageclient` registers the DocumentHighlight feature itself; the client has no code for it.
- **Document links** (`lsp/document_link_handler.rs`): script values link through three indexes — loc-bearing keys (classified by the shared `utils::loc_preview::loc_reference_kind` table: strict `title`/`desc`/`flavor`/`custom_tooltip`/`confirm_*`/`prompt`/`failure_desc`/`success_desc`/`localization_key`, broad `name`/`text`/`tooltip`/`*_tooltip`) to the loc entry's file (via `scanner_data.localization`, English-only), sprite-name values to the defining `.gfx` (via `scanner_data.sprites`), and `texturefile`/`texturefile1`/`texturefile2`/`animationtexturefile` values to the file found walking `workspace_roots` in reverse (workspace shadows the game path). Localization files link `$KEY$` placeholders through the same loc index (shared `collect_loc_data` in `lsp/text_scan.rs`). Do NOT widen the script-side loc-key allowlist to every value: country tags, ideologies and idea/focus ids all have same-named English loc keys, so `tag = GER` and `ideology = fascism` would grow loc links. Self-target links (target is the current document) and paths that escape the roots (`..`) are dropped; `resolve_provider: false`, so every returned link carries its target URI and a tooltip with the relative path and 1-based line (see "Hover tooltip locations" below). Line-data files return no links. `vscode-languageclient` registers the DocumentLink feature itself; the client has no code for it.
- **Hover tooltip locations:** one location lane. `Backend::location_link(path, line)` renders the same workspace-relative `path:line` label as DocumentLink tooltips (`utils::fs_util::relative_path_label`, highest-priority root first) and is used by every hover `Defined in:` line; `Backend::make_file_link` is the no-line form for asset/file links; callers building their own label use `Backend::file_url`. VS Code renders a token's DocumentLink tooltip inside the hover box, so the Sprite hover must NOT add `Defined in:` (the tooltip already carries the definition `file:line`; the hover keeps name + Texture). Hover section providers without a DocumentLink (tech, event, idea, trait, character, ...) keep `Defined in:` with the line number.
- **Signature help** (`lsp/signature_help_handler.rs`): HOI4 has no positional function calls, so signature help describes the enclosing documented script block — inside `set_variable = { … }` it shows the block's `hoi4_data.json` `parameters` as one signature (`value = … var = … tooltip = …`; mandatory first, then optional, alphabetical inside each group) and highlights the parameter named by the assignment key on the cursor line (line-prefix parse: last unquoted `=` before the cursor, `#` comments ignored, quoted values may contain `=`). The chain walk and special cases are shared with completion through `hoi4_data::resolve_block_parameters` — keep ONE resolver: a transparent block without params stops the walk, a dual-shape key resolves definition-first only at the top level, and instance/trait/equipment bodies use their schema. Blocks over 24 documented parameters (decision 46, equipment 87, equipment_bonus_group 42, leader_trait 34) return `None`; effects/triggers top out at 15. HOI4 scripted effects/triggers take no `$PARAM$` arguments (that is CK3/Vic3; HOI4's parameterised construct is `meta_effect` with `[NAME]` placeholders, not special-cased here). Capability triggers on `{`, retriggers on `=`; `vscode-languageclient` registers the SignatureHelp feature itself; the client has no code for it.
- **TextMate grammar** (`client/syntaxes/hoi4.tmLanguage.json`) is deliberately **minimal** — only structural patterns (comments, strings, numbers, operators, punctuation, GUI keywords). All effect/trigger/modifier/block name highlighting comes from semantic tokens. Do not add keyword lists to TextMate.
- **YAML files** can be parsed by the HOI4 script parser (similar syntax). Handle indentation separately — force `script_opt = None` for YAML in bulk fixes.
- **Localization:** Escaped quotes (`\"`) must be handled to avoid truncation. Version numbers (`:0`) are cosmetic only. Newline (`\n`) and escaped double-quote highlighting is supported. BOM validation (`HOM6005`) checks that `.yml` files carry exactly one UTF-8 BOM — verified against vanilla (2073/2073 carry exactly one). Loc bracket validation must tolerate multibyte scope text (e.g. `[未割り当て]`, `[не назначено]`) — a non-ASCII line must not abort checking that file.
- **Workspace-wide rename** searches open docs AND unopened workspace files collected in `scanner_data.workspace_files` (`collect_workspace_files` uses the client workspace folders — never CWD, never game path). Unopened files are read from disk and parsed second.
- **Validation system:** Uses a `ValidationRule` trait with `check_assignment` / `check_block` hooks, plus an `AstVisitor` trait with `enter_assignment` / `exit_assignment` / `after_walk` hooks. Both share one centralized AST traversal via `rules::visitor::walk_script(&mut registry, ...)`. Rule families are registered once in `rules::registry::semantic_registry(uri, scanner_data)` as `RuleSpec` entries (id + optional rule/visitor hooks; a family with both hooks is one entry — e.g. abilities, provinces, state definitions, events, decisions, ideologies), and receive a `ValidationContext` built by `ValidationContext::from_parts`. Diagnostic codes prefixed HOM (HOM001–HOM6007) defined in `validation/advanced_validation.rs`. **Rules must emit diagnostic ranges via `ctx.range(&ast::Range)`** — the `ValidationContext` carries a `RangeMapper` (`range_mapper`) so squiggle columns are UTF-16-correct; do not call `ast_range_to_lsp` from rules. `ParentContext` tells a rule whether the key it is checking is an invocation or a parameter of the enclosing block (`promote_leader` inside `add_country_leader_role` is the canonical false-positive case).
- **AST caching:** `document::DocumentStore` (one `Arc`, shared by `Backend` and `ValidationCtx` via `Deref` → `self.documents`/`self.ensure_ast_cached`/`self.get_or_parse_ast`) owns `documents`, `document_asts: DashMap<String, CachedAst>` (parsed ASTs cached per open URI), `document_locs` (loc parse cache, open docs only), and `document_cancellation_tokens` (`begin_debounced_parse`/`cancel_parse` for rapid-edit cancellation). For unopened workspace files, ASTs are parsed on demand and not cached. `did_change` is debounced (80 ms) to avoid parse storms.
- **ByteSpan AST nodes:** AST nodes (`ast.rs`) store `start..end` byte offsets instead of owned strings, reducing memory and parsing time. Actual text is resolved against the source on demand.
- **Test suite:** 872 `#[test]` functions total — 370 in `server/src/tests/` across 41 modules, 502 in inline `#[cfg(test)]` modules across 61 files elsewhere. Run `cargo test --locked --bin hom-lsp` from `server/` (binary crate; `--lib` runs 0 tests silently). The shared `test_support::TestCtx` builder is the only supported way to construct a `ValidationContext` in tests.
- **did_change_watched_files:** Dynamic file watcher registration (`**/*.{txt,yml,asset,gfx,gui,csv,lua,mod}`). External file ops (Git branch switch, file explorer rename, etc.) trigger incremental rescans or `remove_path_from_scanner_data()` — no full re-scan needed. Workspace scan / disk-based validation passes must skip open documents (`self.documents`) — `validate_document` owns live-buffer diagnostics.
- **Locale decorators (VS Code):** `locColorDecorator.ts` (client-side) provides editor decorations for localization `§X` color codes and escaped `\n`/`\"`, showing rendered colour and escaped characters directly in the editor. `bomChecker.ts` handles BOM checks for open loc files.
- **Bracket-matching error recovery:** The parser recovers from missing brackets rather than cascading parse failures through the rest of the file.
- **Unified scope inference (one path):** Validation, hover, completion, and goto-definition all share `scope::scope::initial_scope_for_uri(uri)` (per-file-type initial scope — e.g. abilities→Character, characters→Country, decisions→Country, aces→Ace, combat_tactics→Combatant, profile_pictures/profile_backgrounds→ModifierBag, units→Global, common/on_actions→OnActions, common/technology_tags→TechnologyTags, common/technologies→Technologies, scripted_effects→ScriptedEffect, scripted_triggers→ScriptedTrigger, scripted_localisation→ScriptedLocalisation, history/units→Country, ai_*→Country, plus the country-evaluated definition families; fallback Global) plus `ScopeStack::resolve_entry_scope(key, &ScopeCtx)`. There is no parallel `resolve_scope_key` path — build a `ScopeCtx` (real `event_targets`/`characters`/`achievements` maps) and call `resolve_entry_scope` so the four features never diverge. Known scopes include `OnActions`, `TechnologyTags`/`Technologies`/`TechnologyCategories`/`TechnologyFolders`, `ModifierBag`, `FocusTree`/`NationalFocus`, `HiddenIdeaCategory`, `ScriptedEffect`/`ScriptedTrigger`/`ScriptedLocalisation`, `Combatant`, etc. The innermost stack frame wins for completion/scope-context (tier ranking must never let an outer State beat an inner Country); scope-changing array loops (`for_each_scope_loop`, `random_scope_in_array`, `any_of_scopes`, `all_of_scopes`) use the scanner-inferred array element scope; `PREV` inside a `limit` is the calling scope.
- **Double-assignment recovery (`HOM6003`):** `key = value = value` on one line (no braces) is a common slip (`custom_effect_tooltip = tooltip = LOC`), and the engine does NOT recover (Clausewitz throws `Unexpected token: =` / `Non assign trigger is not enclosed in {}`). The parser recovers the AST (last value wins) so the file doesn't cascade into generic `HOM001` parse errors, but it still emits a specific `HOM6003` ERROR via a byte-scan post-pass (`collect_double_assignment_ranges`, nesting-aware, skips strings/comments, never fires on a real block `key = { ... }`). Do not "silently" fix these — surface the ERROR (empirically verified).
- **Leading-dot numbers (`HOM6004`):** the engine REJECTS `.5` (`Malformed token: .5`, empirically verified via probe mod) — `.5` must be written `0.5`. The parser keeps `.5` as a String (so the file doesn't cascade) and emits a specific `HOM6004` ERROR via a byte-scan post-pass (`collect_leading_dot_number_ranges`; token-start dot + digit, never flags `0.5` or dotted identifiers `foo.bar`). Do NOT make `.5` a Number — Rust accepts it, the engine does not.
- **BOM validation (`HOM6005`):** `.yml` localization files must carry exactly one UTF-8 BOM (`EF BB BF`). Zero BOM or 2+ BOMs (LLM-generated) is flagged. The check is byte-level, not string-level.
- **Non-ASCII file names in checksummed dirs (`HOM6006`):** file names under `common/`, `events/`, `history/`, `map/` (the `checksum_manifest.txt` scope) warn when non-ASCII — the MP checksum hashes file names and OSes encode them differently, breaking cross-platform multiplayer. Emitted from URI-only logic in `validate_content` (`non_ascii_checksum_filename_diagnostic` + `workspace_relative_path`), so it covers open documents and workspace-scanned files without any disk read. Only the file NAME is checked, never parent directories.
- **on_actions hook wrapping (`HOM6007`):** every hook body in `common/on_actions/*.txt` must be a wrapper block — `effect = { ... }` (or `random_events = { ... }`). A bare effect directly under the hook is rejected by the engine (`Unexpected token`), and the engine drops the WHOLE file so every hook in it silently stops firing. `OnActionsRule` accepts only those two child keys and emits an ERROR otherwise; measured against vanilla (443 hook blocks over 145 hook names = 753 `effect` + 13 `random_events`).
- **Variable validation (`HOM9001`):** `variables.rs` validates variable/flag usage — unresolved variable references (no definition found in scanned `common/scripted_triggers`/`scripted_effects` or `variables` registries) emit HOM9001.
- **Check duplicate keys** uses `FxHashMap` (`rustc-hash`) for speed over the default SipHash-based `HashMap`.
- **Decision categories incremental path:** `common/decisions/categories/*.txt` classify as `FileCategory::DecisionCategories`. Because `decision_categories` stores `LayeredValue<()>` (no per-layer path), `retain_path!` can't attribute a category to its file — the scanner keeps a separate `decision_categories_file_index` (path → declared names) and only drops a category when no other indexed file still declares it. Categories are assumed globally unique.
- **Event dependency graph:** `EventDependencyGraph` (`scanner/event_dep_graph.rs`) keeps forward + reverse edges. `remove_events(&ids)` (used on event-file deletion) scrubs deleted events both as callers (outgoing) and callees (removed from every live callers' forward set and its reverse/dropped) — prevents stale hover "called-by" edges. `TechDepGraph` (`scanner/tech_dep_graph.rs`) does the same for technology prerequisites.
- **Decision rule scope tracking:** `DecisionsVisitor` (`rules/decisions.rs`) uses an explicit scope **stack** (Root→Category→Decision→SubBlock) with symmetric push/pop, not a single mutable `level` — the old single-state machine leaked sibling nesting and wrongly re-scoped later categories (`HOM5007` false positive on category-level `visible_when_empty`). Category-only keys (`visible_when_empty`, `picture`, `scripted_gui`, `on_map_area`, `day_of_week`) are valid directly inside a category; they're flagged only as a direct child of an individual decision. `allowed`/`visible` are category-field blocks and must not be treated as nested decisions (these are keyword-highlighted too).
- **Focus search filters:** `FocusSearchFilter` (`data/focus_filters.rs` + `rules/focus_search_filters.rs`) — `common/decisions/search_filters` / focus `search_filter` blocks are validated, completed, and semantically highlighted as keywords. `HOM5010` flags unknown filters unless a `GFX_<name>` sprite exists; `HOM5011` flags focus `cost` above the engine maximum.
- **On-actions scope stack:** `Scope::OnActions` + `Scope::on_action_scope(key)` — `common/on_actions/*.txt` is `on_actions = { on_*.txt { ... } }`; each `on_*` block scopes to its documented runtime scope (Country/State/Character/Unit/Global). The scope stack only pushes an `on_*` scope when the URI is under `common/on_actions/` and the key is a direct child of the `on_actions` wrapper.
- **Technology scanner:** `common/technology_tags/*.txt` (categories + folders) and `common/technologies/*.txt` (technologies + doctrines) are scanned into `technologies`/`technology_tags` + `tech_dep_graph`. Initial scopes are `TechnologyTags` / `Technologies` (not Global), so trigger/effect completions are correctly filtered at the file top-level.
- **Equipment scanner:** `common/equipment/*.txt` equipment definitions are scanned into `equipments` (with a file index) and resolved by goto-definition, find-references, rename, hover and completion in `equipment_bonus`, `has_equipment`, `send_equipment`, `add_equipment_to_stockpile`, `create_equipment_variant`. Both equipment schemas are documented in the data tables.
- **Reserved country tags (`HOM4005`):** `RED`/`NOT`/`AND`/`TAG` etc. are valid country tags when defined in `common/country_tags/*.txt` — the scanner indexes them (previously dropped at scan time), `invalid_loc_scope` and `Scope::from_str` recognise them when defined, and `HOM4005` warns at the definition site in `common/country_tags` / `history/countries` instead of silently hiding the tag. Fixes false-positive `[RED.GetFlag]` in `mcc2e.d` style loc.
- **Unit type LSP integration:** `common/units/*.txt` sub-unit definitions resolve everywhere — go-to-definition, hover (group, combat width, support flag, categories), completion, workspace symbols, semantic highlighting. OOB template validation (HOM3005/HOM3007) already consumed the scanner; the editor surfaces now match.
- **Modifier misuse (`HOM3033`, `rules/modifier_usage.rs`):** `supply_factor` in a country modifier block (idea `modifier`/`targeted_modifier`, decision `modifier`/`targeted_modifier`, country leader trait, ideology `modifiers`/`faction_modifiers`). Static RE of the v1.20.2.1 binary: `FUN_00e5e7e0` (file offset 0xd5e7e0, `CalcMod for <country>`) checks `mask & 2` → `FUN_00e52280` rebuilds the country modifier aggregate at `this+0x5b0` (`country.calc_modifier`) → `GetModifierValue(+0x5b0, 0x236)` non-zero logs the warning with the aggregate's source breakdown. The check is on the aggregate, not the source (ideas, decisions and missions all feed it via `MODIFIER_*_PREFIX`); it runs only on a full recalculation (mask bit 0x2, the `0xfffffff` callers), and state modifier pools never pass through it. The visitor tracks the enclosing block-key path rather than the scope stack (every modifier container resolves to `ModifierBag`); `common/dynamic_modifiers`, `common/modifiers` and `common/unit_leader` are excluded. A quick fix renames `supply_factor` to `supply_consumption_factor` and negates the value, plus a file-wide "Replace all supply_factor with supply_consumption_factor in this file" action (offered only when more than one occurrence exists).
- **V2 scope validation (`rules/v2_scope.rs`):** structured `hoi4_data.json` per-entity `parameters` (schema v3, additive, not filtering — 34% of vanilla child keys are undocumented) drives `HOM004` scope-mismatch checks. `definitions` block schemas describe declarative definition blocks (positional contracts: file type, depth, parent) separately from invocable triggers/effects/modifiers (scope contracts). `ModifierBag` scopes skip checks. Must remain additive or the suppression hides real errors.
- **Incremental derived-cache invalidation:** `entity_token_context`, `token_keywords`, and the lazy completion-entity cache are derived from scanner data. Any `update_scanner_data_*` mutation (`handler.rs` did_change / did_save / watched-file paths) must refresh them; otherwise renamed/new definitions stay uncoloured until a save + watcher rescan (no diagnostic test can see this — the output is a missing token).
- **Workspace root = `Backend::client_workspace_roots`, not CWD.** The server is spawned with the extension host's CWD (`$HOME` for a normal VS Code launch); never use `.` / `current_dir()` as the workspace root. `workspace_roots` is lowest-priority-first (game path → dependency mods → workspace), so a first-hit file resolver must walk `roots.iter().rev()` — otherwise it returns the vanilla copy of every name a mod also defines. Directory walks must use `fs_util::WalkedDirs` (dev/ino cycle guard) — `path.is_dir()` follows symlinks and a mod linking `map` / a Wine bottle `dosdevices/z:` can loop forever.

## Architecture Decisions

### Module organization

Top-level modules (`data/`, `lsp/`, `parser/`, `scanner/`, `scope/`, `rules/`, `validation/`, `utils/`) with `mod.rs` re-exports. Each module has a single concern — `rules/` houses the validation rule trait + visitor + implementations, `scanner/` houses all ~44 entity scanners + graphs/orchestration, etc.

### ScannerData + Config context objects

**Scope:** Scanner data (116 fields: DashMap/DashSet/ArcSwap registries + per-path reverse indexes + event/tech dep graphs) lives in `ScannerData` struct (`data/scanner_data.rs`). Config fields live in `Config` struct (`config.rs`) + `LogLevel` (`log_level.rs`). `Backend` holds both plus `compute_pool` (Rayon), `workspace_roots` / `client_workspace_roots` (ArcSwap), and the split state owners: `doc_store` (`DocumentStore`: documents/AST/loc caches/cancel tokens), `diagnostics` (`DiagnosticsService`: workspace_problem_uris + publish/clear transitions), `semantic` (`SemanticContext`: token keywords, entity token context, completion entity cache).

**Mutation:** `ScannerData` exposes `set_*` methods per field. `Config` uses a `config_field!` macro for consistent `ArcSwap` accessors + `set_` methods. Underlying fields are not `pub` — callers go through the methods. Config also has `AtomicBool` fields (`workspace_scan_enabled`, `styling_enabled`, `cosmetic_loc_indent`, `scope_validation_enabled`), `AtomicU8` (`log_level`), and regex-vec fields (`ignored_loc_regex`, `ignored_files_regex`).

**Depth of grouping:** Flat struct, no sub-grouping. Both are single flat structs. If a handler emerges that only ever touches a subset, sub-grouping can be revisited.

### EntityLookup adapter

**Scope:** `EntityLookup` (`data/entity_lookup.rs`) wraps `&ScannerData` with query methods: `new`, `find_definition`, `entity_at`, `entity_names`, `find_symbols`. Handlers (`goto_definition`, `prepare_rename`, `find_symbol_at_position`, `semantic_tokens_full`) no longer iterate scanner data directly. `EntityKind` is a closed enum mapping all scanner entity types (56 variants incl. Equipment, Technology, TechnologyTag, UnitType, OobDivisionTemplate, OobFleet) — adding a new scanner means one file change.

**Not on the interface:** `hover_handler` composes with `find_definition` but keeps display logic local. `workspace_symbols` has its own display logic.

**Mutation:** None. `EntityLookup` is read-only; it borrows `ScannerData` which is mutated only during scan orchestration.

### VFS Layering with LayeredValue

`LayeredValue<T>` (`data/layered_value.rs`) replaces plain `DashMap<K, V>` for overlay-able registries. It preserves ALL layers — vanilla first, then mod, then submods — in a priority-ordered `SmallVec<[T; 1]>`. Derefs to the highest-priority layer automatically, so existing code like `building.max_level` works transparently. When a mod file is deleted, `remove_path!` only removes that file's layer, keeping lower-priority vanilla entries intact. Maps with zero layers are dead and removed by callers checking `is_empty()`. Using `SmallVec` instead of `Vec` avoids heap allocation for the common single-layer case. `FileOverlay` (`scanner/file_overlay.rs`) implements file-level override semantics on top of this. Incremental update paths must insert through `LayeredValue`'s layer-insert index (not `push`, which promotes a rescan above the workspace).

### Centralized AST Visitor

`rules/visitor.rs` introduces an `AstVisitor` trait with `enter_assignment`, `exit_assignment`, and `after_walk` hooks. `walk_script()` performs a single AST traversal, calling visitor hooks + `ValidationRule::check_assignment` for every assignment. This replaces the old per-rule recursive `check_block` pattern. The walker is allocation-light: it resolves scope per assignment via `ScopeCtx` (Option maps — no empty `DashMap` per node) and inspects idea-promotion via the scope-stack slice rather than a per-key `Vec`. A bounded `compute_pool` (Rayon) runs validation off the tokio thread so the editor stays responsive during workspace scans.

### String interning pattern

`InternedStr` (`Arc<str>`) used for all DashMap keys across all scanners. The `Interner` struct provides deduplication with a fast-path for already-interned strings. A companion file-path index pattern (`retain_path!` macro) enables O(K) incremental updates when rescans discover stale entries. The interner includes a garbage collector that can be triggered to release strings no longer referenced.

### ValidationRule trait + AstVisitor

Validation is split into individual `ValidationRule` implementations in `rules/` (receive `ValidationContext` with all scanner data refs, registered in `rules::registry::semantic_registry`). Newer rules implement `AstVisitor` instead, getting centralized traversal. Old empty stub impls were removed in the registry migration; a family's two hooks share one `RuleSpec` entry. Both coexist during the single `walk_script()` call: visitors get `enter_assignment`/`exit_assignment`, and rules get `check_assignment`. Diagnostic range goes through `ctx.range()` (RangeMapper).

### LineIndex for O(1) UTF-16 ↔ byte offset

`utils/line_index.rs` provides a `LineIndex` struct that precomputes UTF-16 code unit boundaries for each line. Both `byte_to_utf16()` and `utf16_to_byte()` are O(1) array lookups (with a binary-search edge case for multi-byte chars). This is the preferred approach over the O(n) functions in `main.rs` when doing many position conversions within the same string — used by `lsp_convert.rs` and the semantic token provider.

### RangeMapper — byte→UTF-16 at the LSP boundary

`ast::Range` stores `start_col`/`end_col` as per-line **byte** offsets (the parser works in bytes). LSP `Position.character` is **UTF-16** code units. For pure-ASCII they coincide, but any multi-byte char (§, accents, emoji) before a token shifts the byte column right of the true UTF-16 column — passing byte columns straight through (`ast_range_to_lsp`) silently misplaced diagnostics/hover/symbols on such lines.

`utils/lsp_convert.rs::RangeMapper` is the single correct converter. It is built **once per document** (`RangeMapper::new(text)`, O(n)) and answers conversions in O(1) by pairing a `LineIndex` (global byte→UTF-16) with the byte offset of each line start: a line's byte column maps to a UTF-16 column as the difference of two global positions.

- `ValidationContext` carries a `range_mapper` and exposes `ctx.range(&ast::Range) -> lsp_types::Range`. **All rule diagnostics must go through `ctx.range()`.** `ValidationContext` also carries `loc`, scanner maps, `variables`/`arrays`/`event_targets`, `range_mapper`, etc. (42 fields).
- LSP handlers (rename, call_hierarchy, hover, code_action, document/workspace symbols, inlay hints, backend) build a `RangeMapper` per document/method from the source they already have.
- The legacy byte-based `ast_range_to_lsp` / `ast_related_info_to_lsp` remain only as plumbing for the always-empty `related_information` path — do not use them for new code.

### ScopeCtx optional maps (no empty-DashMap allocation)

`ScopeCtx`'s three scanner maps (`event_targets`, `characters`, `achievements`) are `Option<&DashMap<…>>`. Callers that lack a map pass `None` (the lookup is skipped) instead of allocating an empty `DashMap` to satisfy a non-Optional field. The central validation walker (`rules/visitor.rs`) passes its real maps and `None` for achievements; callers without a map pass `None` explicitly rather than allocating a scratch `DashMap`. This eliminated `DashMap::new()` per assignment in the walk loop.

### AST cancellation + debounce

The `Backend` struct includes a `document_cancellation_tokens: DashMap<String, CancellationToken>` field. On each `did_change`, any in-flight AST parse for that document is cancelled via its token and a new delayed parse is scheduled. Combined with debouncing, this prevents wasted parsing of intermediate edits — only the final state after the user stops typing is parsed.

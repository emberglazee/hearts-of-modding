use crate::data::entity_lookup::EntityKind;
use crate::utils::line_index::LineIndex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tower_lsp_server::ls_types::{SemanticToken, SemanticTokens, SemanticTokensResult};

/// Indices into the LSP semantic token legend registered in lsp_handler.rs.
/// Must match the order of token_types in the legend vec.
#[repr(u32)]
enum TokenType {
    Keyword = 0,
    Variable = 1,
    String = 2,
    Number = 3,
    Operator = 4,
    Comment = 5,
    Type = 6,
    Event = 7,
    Function = 8,
    Enum = 9,
    EnumMember = 10,
    Struct = 11,
    Class = 12,
    Property = 13,
    EscapeCharacter = 14,
    Parameter = 15,
    Boolean = 16,
    MetaScope = 17,
}

/// Check if a string is one of the 4 HOI4 meta-scopes (case-insensitive).
/// These are NOT ordinary keywords — they refer to runtime scopes on the
/// scope stack and deserve distinct highlighting.
fn is_meta_scope(s: &str) -> bool {
    ["ROOT", "THIS", "PREV", "FROM"]
        .iter()
        .any(|ms| ms.eq_ignore_ascii_case(s))
}

/// Fields whose values are always localization keys, not entity references.
/// Values under these keys skip entity-type semantic highlighting.
const LOCALIZATION_VALUE_FIELDS: [&str; 4] = ["name", "desc", "custom_description", "text"];

/// Context struct that replaces the 18-parameter threading pattern.
/// Carries all data needed to resolve token types for a document.
pub struct SemanticTokenContext {
    pub keywords: Arc<HashSet<String>>,
    pub entity_names: Arc<HashMap<String, EntityKind>>,
    /// `FileCategory` names for the document being tokenized; empty when the
    /// caller has no file context (unit tests, ad-hoc calls).
    ///
    /// Some blocks carry no schema of their own: a decision/mission instance is
    /// arbitrarily named (`core_bwc = { … }`), so no key routes to the
    /// `decision` schema and its parameters would tokenize as plain text. The
    /// file type is what identifies those bodies.
    pub file_categories: Vec<&'static str>,
    /// Equipment unit types (`armor`, `infantry`, `train`, `convoy`, ...),
    /// collected from the scanned equipment definitions.
    ///
    /// A unit type is not a definition, so it never enters `entity_names`:
    /// `equipment_bonus = { train = { … } }` keys an equipment group by the
    /// type string, which has no block of its own to resolve to.
    pub equipment_groups: Arc<HashSet<String>>,
}

impl SemanticTokenContext {
    pub fn new(
        keywords: Arc<HashSet<String>>,
        entity_names: Arc<HashMap<String, EntityKind>>,
    ) -> Self {
        SemanticTokenContext {
            keywords,
            entity_names,
            file_categories: Vec::new(),
            equipment_groups: Arc::new(HashSet::new()),
        }
    }

    /// Attach the equipment unit types (see [`Self::equipment_groups`]).
    #[must_use]
    pub fn with_equipment_groups(mut self, groups: Arc<HashSet<String>>) -> Self {
        self.equipment_groups = groups;
        self
    }

    /// Attach the document's file categories (see [`Self::file_categories`]).
    pub fn with_file_categories(mut self, categories: Vec<&'static str>) -> Self {
        self.file_categories = categories;
        self
    }
}

/// Map an entity kind to its semantic token type index.
/// Each entity kind gets a distinct type so the theme can color them differently.
fn entity_kind_to_token_type(kind: EntityKind) -> u32 {
    match kind {
        // Callable/behavioural constructs → Function
        EntityKind::ScriptedTrigger
        | EntityKind::ScriptedEffect
        | EntityKind::ScriptedLoc
        | EntityKind::Ability
        | EntityKind::AdjacencyRule => TokenType::Function as u32,

        // Named categories → Enum
        EntityKind::Ideology
        | EntityKind::SoundCategory
        | EntityKind::StateCategory
        | EntityKind::DecisionCategory
        | EntityKind::TechnologyTag => TokenType::Enum as u32,

        // Members of named categories → EnumMember
        EntityKind::SubIdeology | EntityKind::ColorCode | EntityKind::Resource => {
            TokenType::EnumMember as u32
        }

        // Data structures → Struct
        EntityKind::Trait
        | EntityKind::Character
        | EntityKind::Building
        | EntityKind::Equipment => TokenType::Struct as u32,

        // Named concept definitions → Class
        EntityKind::Idea
        | EntityKind::AiArea
        | EntityKind::AiStrategyPlan
        | EntityKind::Technology => TokenType::Class as u32,

        // Narrative / event-like → Event
        EntityKind::Event | EntityKind::Focus | EntityKind::Achievement => TokenType::Event as u32,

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
        | EntityKind::ModifierMapping => TokenType::Property as u32,

        // Identifiers → Type
        EntityKind::CountryTag
        | EntityKind::StrategicRegion
        | EntityKind::State
        | EntityKind::Province => TokenType::Type as u32,

        // Variables
        EntityKind::Variable | EntityKind::EventTarget => TokenType::Variable as u32,
        // Arrays — distinct from scalars: Type (teal) for `array = my_array`
        // vs Variable (blue) for `var = my_var`. Builtins and user arrays
        // both map here so `faction_members` etc. highlight correctly.
        EntityKind::Array => TokenType::Type as u32,

        // Localization entries → String
        EntityKind::Localization => TokenType::String as u32,

        // Unit type names (infantry, engineer, etc.) → Type (teal/green)
        EntityKind::OobDivisionTemplate | EntityKind::OobFleet | EntityKind::UnitType => {
            TokenType::Type as u32
        }

        // Intelligence operations → Class for the operation definition and
        // EnumMember for its phase/token members (like SubIdeology).
        EntityKind::Operation => TokenType::Class as u32,
        EntityKind::OperationPhase | EntityKind::OperationToken => TokenType::EnumMember as u32,

        // Fallback for any unexpected kind
        _ => TokenType::Type as u32,
    }
}

/// The resource id in a per-resource modifier name, when the key has that
/// shape. The engine builds these names from `common/resources/*.txt`, so they
/// never appear in the static modifier table. The shapes are `state_resource_`
/// plus the id, `temporary_state_resource_` plus the id (a dynamic modifier on a
/// state), `country_resource_` plus the id, and `local_resources_` plus the id
/// plus `_factor`.
fn resource_modifier_id(key: &str) -> Option<&str> {
    if let Some(rest) = key
        .strip_prefix("temporary_state_resource_")
        .or_else(|| key.strip_prefix("state_resource_"))
        .or_else(|| key.strip_prefix("country_resource_"))
    {
        return (!rest.is_empty()).then_some(rest);
    }
    key.strip_prefix("local_resources_")
        .and_then(|rest| rest.strip_suffix("_factor"))
        .filter(|rest| !rest.is_empty())
}

/// The sub-unit in a `modifier_army_sub_unit_<unit>_<stat>` key, when the key
/// has that shape and the unit is one the scanner found. The engine builds one
/// key per sub-unit and stat from `common/units/*.txt`, so a mod's own sub-units
/// (Hearts of Minecraft's `penal_battalion`) produce keys no table can list.
///
/// Unit ids contain underscores, so every split point is tried from the right
/// and the first whose left side is a sub-unit wins.
fn sub_unit_modifier_unit<'a>(ctx: &SemanticTokenContext, key: &'a str) -> Option<&'a str> {
    let rest = key.strip_prefix("modifier_army_sub_unit_")?;
    rest.match_indices('_')
        .rev()
        .map(|(i, _)| &rest[..i])
        .find(|unit| matches!(resolve_entity_kind(ctx, unit), Some(EntityKind::UnitType)))
}

/// Resolve an entity name to its `EntityKind`, handling scoped forms
/// like `ROOT.faction_members` / `global.stability` and case-insensitive
/// builtin matches. `entity_names` is keyed by base names (lowercase for
/// builtins, original case for user-defined). HOI4 is case-insensitive
/// and allows `scope.variable` prefixing, so we try:
/// 1. exact match
/// 2. base after last `.` (strips `ROOT.` / `THIS.` / `global.`)
/// 3. lowercased base (for `Faction_Members` etc.)
/// 4. lowercased full name (fallback)
fn resolve_entity_kind<'a>(ctx: &'a SemanticTokenContext, name: &str) -> Option<&'a EntityKind> {
    if let Some(k) = ctx.entity_names.get(name) {
        return Some(k);
    }
    if let Some(dot) = name.rfind('.') {
        let base = &name[dot + 1..];
        if let Some(k) = ctx.entity_names.get(base) {
            return Some(k);
        }
        let lower_base = base.to_ascii_lowercase();
        if lower_base != base {
            if let Some(k) = ctx.entity_names.get(&lower_base) {
                return Some(k);
            }
        }
        // Also try the base lowercased as `global.faction_members` etc.
        // already handled, but full lowercased might match a builtin that
        // was inserted lowercased while `name` had caps (`ROOT.FACTION_MEMBERS`).
        let lower_full = name.to_ascii_lowercase();
        if lower_full != name {
            if let Some(k) = ctx.entity_names.get(&lower_full) {
                return Some(k);
            }
            // And its base again
            if let Some(dot2) = lower_full.rfind('.') {
                let lb = &lower_full[dot2 + 1..];
                if let Some(k) = ctx.entity_names.get(lb) {
                    return Some(k);
                }
            }
        }
        return None;
    }
    let lower = name.to_ascii_lowercase();
    if lower != name {
        if let Some(k) = ctx.entity_names.get(&lower) {
            return Some(k);
        }
    }
    None
}

/// Does an idea `picture` value name a sprite the scanners actually saw?
///
/// The value is not a definition reference — the engine prepends
/// [`crate::rules::sprites::IDEA_PICTURE_PREFIX`] and loads the resulting
/// sprite, so the answer comes from the sprite registry, not from the idea
/// registry. Exact-name lookup only: the validator additionally accepts a
/// `GFX_idea_<name>_<graphical_culture_2d>` variant, and paying a full sprite
/// scan per value on every keystroke is not worth a case that leaves the value
/// a String token (the fallback colour is the same one an unresolved entity
/// gets).
fn resolve_idea_picture_sprite(ctx: &SemanticTokenContext, value: &str) -> bool {
    if value.contains('[') || value.contains(']') {
        return false;
    }
    let lookup = crate::rules::sprites::idea_picture_sprite_name(value);
    matches!(resolve_entity_kind(ctx, &lookup), Some(EntityKind::Sprite))
}

/// Collect the file-wide variables of one document — the `@name = <scalar>`
/// definitions.
///
/// `@name = value` binds a name that applies to the whole file (the engine's
/// file-local `@` operator; `documentation/script_concept_documentation.md`).
/// Locality is corpus-verified: none of the ~3,700 vanilla + Hearts of Minecraft
/// `.txt` files uses a `@name` its own file does not define, and every definition
/// in both corpora carries a scalar value (no `@name = { }` exists), so a block
/// value is not a definition. Definitions may be indented inside a block —
/// vanilla `common/technologies/electronic_mechanical_engineering.txt` defines
/// `@radio = -3` inside `technologies = { }` and uses it in nested `position`
/// blocks — so the whole entry tree is walked.
fn collect_file_variables(entries: &[Entry], source: &str, out: &mut HashSet<String>) {
    for entry in entries {
        match entry {
            Entry::Assignment(ass) => {
                if let Some(name) = ass.key_text(source).strip_prefix('@') {
                    if !name.is_empty()
                        && !matches!(ass.value.value, Value::Block(_) | Value::TaggedBlock(..))
                    {
                        out.insert(name.to_ascii_lowercase());
                    }
                }
                match &ass.value.value {
                    Value::Block(inner) => collect_file_variables(inner, source, out),
                    Value::TaggedBlock(_, inner, _) => collect_file_variables(inner, source, out),
                    _ => {}
                }
            }
            Entry::Value(val) => match &val.value {
                Value::Block(inner) => collect_file_variables(inner, source, out),
                Value::TaggedBlock(_, inner, _) => collect_file_variables(inner, source, out),
                _ => {}
            },
            Entry::Comment(..) => {}
        }
    }
}

/// The file-wide `@` variable names defined in a document (stored lowercased —
/// see `is_file_variable`).
fn file_variables(script: &Script) -> HashSet<String> {
    let mut file_vars = HashSet::new();
    collect_file_variables(&script.entries, &script.source, &mut file_vars);
    file_vars
}

/// True when `token` names a file-wide `@` variable — `@NAME` with NAME defined
/// in the same document. A name defined in another file does not count.
///
/// Not every `@` is one of these: `resource@iron` and `my_flag_@PREV` target a
/// variable/flag at a country, and the engine only accepts the target after the
/// first character — such tokens keep their ordinary highlighting.
///
/// Lookup is case-insensitive, mirroring `resolve_entity_kind`: HOI4 script
/// identifiers are case-insensitive, and the corpus never case-mismatches one of
/// these names, so the fallback only ever fires on a typo.
fn is_file_variable(file_vars: &HashSet<String>, token: &str) -> bool {
    let Some(name) = token.strip_prefix('@') else {
        return false;
    };
    if name.is_empty() {
        return false;
    }
    if file_vars.contains(name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower != name && file_vars.contains(&lower)
}

/// Precomputed line-start byte offsets + LineIndex for O(1) byte→UTF-16
/// column conversion. Used by script semantic tokens (where AST ranges store
/// byte columns) to produce LSP-compatible UTF-16 column values.
struct Utf16Index {
    line_starts: Vec<usize>,
    line_index: LineIndex,
    source_len_bytes: usize,
}

impl Utf16Index {
    fn new(source: &str) -> Self {
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self {
            line_starts,
            line_index: LineIndex::new(source),
            source_len_bytes: source.len(),
        }
    }

    /// Convert a byte column on a line to a UTF-16 code unit column.
    /// Clamps to source bounds — AST end_col may point past the line content.
    fn col_to_utf16(&self, line: u32, byte_col: u32) -> u32 {
        let line_start = self.line_starts[line as usize];
        let abs_byte = (line_start + byte_col as usize).min(self.source_len_bytes);
        self.line_index.byte_to_utf16(abs_byte) - self.line_index.byte_to_utf16(line_start)
    }

    /// Convert a byte range on a line to UTF-16 length in code units.
    fn range_len_utf16(&self, line: u32, start_byte: u32, end_byte: u32) -> u32 {
        let line_start = self.line_starts[line as usize];
        let abs_start = (line_start + start_byte as usize).min(self.source_len_bytes);
        let abs_end = (line_start + end_byte as usize).min(self.source_len_bytes);
        if abs_end <= abs_start {
            0
        } else {
            self.line_index.byte_to_utf16(abs_end) - self.line_index.byte_to_utf16(abs_start)
        }
    }
}

pub fn get_semantic_tokens(script: &Script, ctx: &SemanticTokenContext) -> SemanticTokensResult {
    let utf16 = Utf16Index::new(&script.source);
    let file_vars = file_variables(script);
    let mut tokens = Vec::new();
    for entry in &script.entries {
        push_entry_tokens(
            entry,
            &mut tokens,
            ctx,
            &file_vars,
            &script.source,
            None,
            &utf16,
            None,
        );
    }

    tokens_to_lsp(tokens)
}

/// Check whether an AST line/col range overlaps with an LSP range (line-only check).
/// Uses line comparison only — the client is typically requesting viewport-sized ranges
/// and columns would add complexity for negligible extra filtering.
fn ast_range_overlaps_lsp(
    ast_range: &Range,
    lsp_range: &tower_lsp_server::ls_types::Range,
) -> bool {
    !(ast_range.end_line < lsp_range.start.line || ast_range.start_line > lsp_range.end.line)
}

/// Get semantic tokens only for top-level entries that intersect with the requested range.
/// Non-overlapping entries are skipped entirely, avoiding unnecessary AST traversal.
/// This is the key optimization when VS Code requests tokens for the visible viewport
/// in a large file (e.g., 20,000-line events.txt).
pub fn get_semantic_tokens_range(
    script: &Script,
    ctx: &SemanticTokenContext,
    range: &tower_lsp_server::ls_types::Range,
) -> SemanticTokensResult {
    let utf16 = Utf16Index::new(&script.source);
    let file_vars = file_variables(script);
    let mut tokens = Vec::new();
    for entry in &script.entries {
        // Determine the full range of the entry (key + value tree)
        let entry_range = match entry {
            Entry::Assignment(ass) => &ass.value.range,
            Entry::Value(val) => &val.range,
            Entry::Comment(_, cr) => cr,
        };

        // Skip entries entirely outside the requested range
        if !ast_range_overlaps_lsp(entry_range, range) {
            continue;
        }

        push_entry_tokens(
            entry,
            &mut tokens,
            ctx,
            &file_vars,
            &script.source,
            None,
            &utf16,
            None,
        );
    }

    tokens_to_lsp(tokens)
}

/// Convert a sorted Vec<RawToken> into the LSP delta-encoded format.
fn tokens_to_lsp(tokens: Vec<RawToken>) -> SemanticTokensResult {
    if tokens.is_empty() {
        return SemanticTokensResult::Tokens(SemanticTokens {
            result_id: None,
            data: vec![],
        });
    }

    let mut sorted = tokens;
    sorted.sort_by(|a, b| {
        if a.line != b.line {
            a.line.cmp(&b.line)
        } else {
            a.start.cmp(&b.start)
        }
    });

    let mut lsp_tokens = Vec::with_capacity(sorted.len());
    let mut last_line = 0;
    let mut last_start = 0;

    for token in sorted {
        let delta_line = token.line - last_line;
        let delta_start = if delta_line == 0 {
            token.start - last_start
        } else {
            token.start
        };

        lsp_tokens.push(SemanticToken {
            delta_line,
            delta_start,
            length: token.length,
            token_type: token.token_type,
            token_modifiers_bitset: 0,
        });

        last_line = token.line;
        last_start = token.start;
    }

    SemanticTokensResult::Tokens(SemanticTokens {
        result_id: None,
        data: lsp_tokens,
    })
}

// ── Locality patterns for .yml localization file highlighting ──

// All sub-string pattern scanning uses manual byte iteration below (10-50x faster than regex).

/// Valid language header prefixes in HOI4 localization files.
const LOC_LANGUAGE_PREFIXES: [&str; 10] = [
    "l_english",
    "l_braz_por",
    "l_french",
    "l_german",
    "l_polish",
    "l_russian",
    "l_spanish",
    "l_japanese",
    "l_simp_chinese",
    "l_korean",
];

/// Produce semantic tokens for a .yml HOI4 localization file.
///
/// Highlights:
/// - Language header (`l_english:`) → Keyword + Operator
/// - Comments → Comment
/// - Localization keys → Type
/// - Version numbers → Number
/// - Colons and delimiters → Operator
/// - Quote characters → String
/// - Plain text values → String
/// - Color codes (§G, §R, §! etc.) → Operator (rendered by decorations)
/// - Scope references ([ROOT.GetName]) → Function
/// - Nested key refs ($key$) → Variable
/// - Escape sequences (\n, \") → EscapeCharacter
pub fn loc_semantic_tokens(content: &str) -> SemanticTokensResult {
    loc_semantic_tokens_impl(content, None)
}

pub fn loc_semantic_tokens_range(
    content: &str,
    range: &tower_lsp_server::ls_types::Range,
) -> SemanticTokensResult {
    loc_semantic_tokens_impl(content, Some((range.start.line, range.end.line)))
}

fn loc_semantic_tokens_impl(content: &str, line_range: Option<(u32, u32)>) -> SemanticTokensResult {
    let mut tokens = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        let line_u32 = line_idx as u32;
        if let Some((start, end)) = line_range {
            if line_u32 < start || line_u32 > end {
                continue;
            }
        }
        // UTF-16 index for this line: every column emitted below must be in
        // UTF-16 code units (LSP convention), never raw bytes.
        let utf16 = LineIndex::new(line);

        if line.is_empty() {
            continue;
        }

        let trimmed_start = line.trim_start();
        let trim_col = utf16.byte_to_utf16(line.len() - trimmed_start.len());

        // ── Comment lines ──
        if trimmed_start.starts_with('#') {
            let hash_col = utf16.byte_to_utf16(line.find('#').unwrap());
            let line_len_u16 = utf16.byte_to_utf16(line.len());
            tokens.push(RawToken {
                line: line_u32,
                start: hash_col,
                length: line_len_u16 - hash_col,
                token_type: TokenType::Comment as u32,
            });
            continue;
        }

        // ── Language header (e.g. "l_english:") ──
        if LOC_LANGUAGE_PREFIXES
            .iter()
            .any(|p| trimmed_start.starts_with(p))
            && trimmed_start.contains(':')
        {
            let colon_col = utf16.byte_to_utf16(line.find(':').unwrap());
            tokens.push(RawToken {
                line: line_u32,
                start: trim_col,
                length: colon_col - trim_col,
                token_type: TokenType::Keyword as u32,
            });
            tokens.push(RawToken {
                line: line_u32,
                start: colon_col,
                length: 1,
                token_type: TokenType::Operator as u32,
            });
            continue;
        }

        // ── Localization entry: <key>:<version> "<value>" ──
        // Find the first colon to split key from the rest
        if let Some(first_colon) = line.find(':') {
            let first_colon_byte = first_colon;
            let first_colon_u = utf16.byte_to_utf16(first_colon_byte);

            // Key token (from first non-whitespace to colon)
            let key_start_byte = line.find(|c: char| !c.is_whitespace()).unwrap_or(0);
            let key_start = utf16.byte_to_utf16(key_start_byte);
            if first_colon_byte as u32 > key_start_byte as u32 && first_colon_u > key_start {
                tokens.push(RawToken {
                    line: line_u32,
                    start: key_start,
                    length: first_colon_u - key_start,
                    token_type: TokenType::Type as u32,
                });
            }

            // First colon operator
            tokens.push(RawToken {
                line: line_u32,
                start: first_colon_u,
                length: 1,
                token_type: TokenType::Operator as u32,
            });

            // Parse version (digits after first colon)
            let after_colon = &line[first_colon + 1..];
            let digit_end = after_colon
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(after_colon.len());

            if digit_end > 0 {
                tokens.push(RawToken {
                    line: line_u32,
                    start: first_colon_u + 1,
                    length: digit_end as u32,
                    token_type: TokenType::Number as u32,
                });
            }

            // Find the opening quote of the value
            let after_digits = &after_colon[digit_end..];
            let quote_offset = after_digits.find('"');
            let second_colon_pos = after_digits.find(':');

            // Handle optional second colon before the value (some editors add it)
            // e.g. "KEY:0: \"value\"" instead of "KEY:0 \"value\""
            let value_colon_offset = if let (Some(sc), Some(qo)) = (second_colon_pos, quote_offset)
            {
                if sc < qo {
                    // There's a colon before the quote, emit it as operator
                    let colon_abs = first_colon_u + 1u32 + digit_end as u32 + sc as u32;
                    tokens.push(RawToken {
                        line: line_u32,
                        start: colon_abs,
                        length: 1,
                        token_type: TokenType::Operator as u32,
                    });
                    Some(sc)
                } else {
                    None
                }
            } else {
                None
            };

            // Determine where the quoted value starts
            let search_start = if let Some(sc) = value_colon_offset {
                digit_end + sc + 1
            } else {
                digit_end
            };

            let remaining = &after_colon[search_start..];
            let quote_start = remaining.find('"');

            if let Some(qs) = quote_start {
                let abs_quote_byte = first_colon_byte + 1usize + search_start + qs;
                let abs_quote_col = utf16.byte_to_utf16(abs_quote_byte);

                // Opening quote
                tokens.push(RawToken {
                    line: line_u32,
                    start: abs_quote_col,
                    length: 1,
                    token_type: TokenType::String as u32,
                });

                // Find closing quote (not escaped by backslash)
                // Track BYTE offset, not char offset — multibyte chars like §
                // would otherwise cause off-by-one errors.
                let value_start_byte = abs_quote_byte + 1;
                let rest_after_open = &line[value_start_byte..];
                let mut closing_rel = None;
                let mut byte_offset = 0;
                for c in rest_after_open.chars() {
                    if c == '"' {
                        // Check if escaped
                        if byte_offset > 0 && rest_after_open[..byte_offset].ends_with('\\') {
                            byte_offset += c.len_utf8();
                            continue;
                        }
                        closing_rel = Some(byte_offset);
                        break;
                    }
                    byte_offset += c.len_utf8();
                }

                if let Some(cq) = closing_rel {
                    let value_end_byte = value_start_byte + cq;

                    // Emit sub-tokens for the value content between quotes.
                    // All positions in the value region MUST be converted from
                    // byte offsets to UTF-16 code unit columns, because LSP
                    // uses UTF-16 (§ is 2 bytes but 1 code unit, etc.).
                    let value_content = &line[value_start_byte..value_end_byte];

                    // Convert a byte offset within value_content to a
                    // UTF-16 column in the full line via a zero-allocation
                    // char walk.  Lines in localisation files are short, and
                    // this avoids allocating a Vec<u32> per line (10,000 Vecs
                    // in a 10K-line file on every keystroke).
                    let byte_to_col = |rel_byte: usize| -> u32 {
                        line[..(value_start_byte + rel_byte)]
                            .chars()
                            .map(|c| c.len_utf16() as u32)
                            .sum()
                    };

                    // Collect all interesting ranges (color codes, scopes, nested keys)
                    // sorted by start position
                    let mut ranges: Vec<(usize, usize, u32)> = Vec::new();

                    // Color codes: § followed by [a-zA-Z0-9!] → scan for § (0xC2 0xA7 in UTF-8)
                    {
                        let bytes = value_content.as_bytes();
                        let mut i = 0;
                        while i + 2 < bytes.len() {
                            if bytes[i] == 0xC2 && bytes[i + 1] == 0xA7 {
                                let flag = bytes[i + 2];
                                if flag.is_ascii_alphanumeric() || flag == b'!' {
                                    ranges.push((i, i + 3, TokenType::Operator as u32));
                                }
                                i += 2;
                            } else {
                                i += 1;
                            }
                        }
                    }

                    // Scope references [...] → scan for '[' and find matching ']'
                    {
                        let mut search_start = 0;
                        while let Some(open) = value_content[search_start..].find('[') {
                            let open_abs = search_start + open;
                            if let Some(close_rel) = value_content[open_abs + 1..].find(']') {
                                let close_abs = open_abs + 1 + close_rel;
                                ranges.push((open_abs, open_abs + 1, TokenType::Operator as u32));
                                if close_abs > open_abs + 1 {
                                    ranges.push((
                                        open_abs + 1,
                                        close_abs,
                                        TokenType::Function as u32,
                                    ));
                                }
                                ranges.push((close_abs, close_abs + 1, TokenType::Operator as u32));
                                search_start = close_abs + 1;
                            } else {
                                search_start = open_abs + 1;
                            }
                        }
                    }

                    // Nested key refs $...$ → scan for '$' and find closing '$'
                    {
                        let mut search_start = 0;
                        while let Some(dollar) = value_content[search_start..].find('$') {
                            let open_abs = search_start + dollar;
                            if let Some(close_rel) = value_content[open_abs + 1..].find('$') {
                                let close_abs = open_abs + 1 + close_rel;
                                ranges.push((open_abs, open_abs + 1, TokenType::Operator as u32));
                                if close_abs > open_abs + 1 {
                                    ranges.push((
                                        open_abs + 1,
                                        close_abs,
                                        TokenType::Variable as u32,
                                    ));
                                }
                                ranges.push((close_abs, close_abs + 1, TokenType::Operator as u32));
                                search_start = close_abs + 1;
                            } else {
                                search_start = open_abs + 1;
                            }
                        }
                    }

                    // Escape sequences (\n, \") → scan for backslash
                    {
                        let bytes = value_content.as_bytes();
                        let mut i = 0;
                        while i + 1 < bytes.len() {
                            if bytes[i] == b'\\' {
                                let next = bytes[i + 1];
                                if next == b'n' || next == b'"' {
                                    ranges.push((i, i + 2, TokenType::EscapeCharacter as u32));
                                    i += 2;
                                    continue;
                                }
                            }
                            i += 1;
                        }
                    }

                    // Sort by start position
                    ranges.sort_by_key(|r| r.0);

                    // Fill gaps between ranges with String tokens
                    let mut pos = 0;
                    for (start, end, ttype) in &ranges {
                        if *start > pos {
                            tokens.push(RawToken {
                                line: line_u32,
                                start: byte_to_col(pos),
                                length: byte_to_col(*start) - byte_to_col(pos),
                                token_type: TokenType::String as u32,
                            });
                        }
                        tokens.push(RawToken {
                            line: line_u32,
                            start: byte_to_col(*start),
                            length: byte_to_col(*end) - byte_to_col(*start),
                            token_type: *ttype,
                        });
                        pos = *end;
                    }

                    // Trailing plain text after last special range
                    if pos < value_content.len() {
                        tokens.push(RawToken {
                            line: line_u32,
                            start: byte_to_col(pos),
                            length: byte_to_col(value_content.len()) - byte_to_col(pos),
                            token_type: TokenType::String as u32,
                        });
                    }

                    // Closing quote (byte_to_col handles the UTF-16 conversion)
                    tokens.push(RawToken {
                        line: line_u32,
                        start: byte_to_col(value_content.len()),
                        length: 1,
                        token_type: TokenType::String as u32,
                    });
                } else {
                    // No closing quote found — highlight as String from open to end
                    let line_len_u16 = utf16.byte_to_utf16(line.len());
                    tokens.push(RawToken {
                        line: line_u32,
                        start: abs_quote_col,
                        length: line_len_u16.saturating_sub(abs_quote_col),
                        token_type: TokenType::String as u32,
                    });
                }
            }
        }
    }

    tokens_to_lsp(tokens)
}

// ── AST-based token generation (for .txt script files) ──

fn push_entry_tokens(
    entry: &Entry,
    tokens: &mut Vec<RawToken>,
    ctx: &SemanticTokenContext,
    file_vars: &HashSet<String>,
    source: &str,
    parent_key: Option<&str>,
    utf16: &Utf16Index,
    param_anchor: Option<&str>,
) {
    match entry {
        Entry::Assignment(ass) => {
            let key_text = ass.key_text(source);
            let is_keyword = ctx.keywords.contains(key_text);

            // Precompute UTF-16 columns for the key range (byte→UTF-16)
            let key_line = ass.key_range.start_line;
            let key_start = utf16.col_to_utf16(key_line, ass.key_range.start_col);
            let key_len =
                utf16.range_len_utf16(key_line, ass.key_range.start_col, ass.key_range.end_col);

            // Event type keys (country_event, state_event, etc.) — highlight as Event
            let is_event_type = matches!(
                key_text,
                "country_event"
                    | "state_event"
                    | "news_event"
                    | "unit_leader_event"
                    | "operative_leader_event"
            );
            // `option` = { ... } defines a structured block — highlight as Struct
            let is_option_key = key_text == "option";

            // Meta-scope keys (ROOT, THIS, PREV, FROM) — these are not
            // ordinary keywords, they refer to runtime scopes and should
            // be highlighted distinctly.
            let is_meta = is_meta_scope(key_text);

            // Variable scope keys (`var:name`, `temp_var:name`) — scope
            // references into the variable store, mirroring the value-side
            // `var:` highlighting in push_value_tokens. Any prefixed key
            // qualifies (known or not); validity is validation's job.
            // Keys may be non-ASCII, so the prefix is matched on bytes.
            let is_var_key = crate::data::hoi4_data::strip_var_prefix(key_text).is_some();

            // File-wide `@` variables in key position — the definition
            // itself (`@SPE_BASE = 10`) and the rare `@name <op> value`
            // comparison. Highlighted like the uses so definition and use
            // read as one name.
            let is_file_var_key = is_file_variable(file_vars, key_text);

            // On-action keys (`on_*` inside `on_actions = { }`) — these are
            // engine hooks, not ordinary triggers/effects. Highlight them as
            // keywords even though they are not in the V2 data JSON.
            let is_on_actions_wrapper = key_text.eq_ignore_ascii_case("on_actions");
            let is_on_action_key = parent_key.is_some_and(|p| p.eq_ignore_ascii_case("on_actions"))
                && key_text.to_ascii_lowercase().starts_with("on_");

            // Documented parameter of the enclosing block (e.g. `days` inside
            // `add_timed_idea = { ... }`) or of a threaded param-container
            // ancestor (`ledger`/`doctrine` inside a `technology_folders`
            // sub-block). Context-aware: the same key is a plain keyword (or
            // nothing) outside its documented parent. Checked before the
            // global keyword set so block params win inside their own block.
            let param_owner = crate::data::hoi4_data::lookup_parameter_with_anchor(
                parent_key,
                param_anchor,
                key_text,
            )
            .map(|(owner, _)| owner);
            let is_block_param = param_owner.is_some();

            // Per-resource modifiers. The engine generates one key per entry in
            // `common/resources/*.txt` (`state_resource_<id>`,
            // `temporary_state_resource_<id>`, `country_resource_<id>`,
            // `local_resources_<id>_factor`), so the names cannot live in a
            // fixed table and a mod's own resources are legal. Classified as a
            // modifier when the id is a resource the scanner found.
            let is_resource_modifier = resource_modifier_id(key_text).is_some_and(|id| {
                matches!(resolve_entity_kind(ctx, id), Some(EntityKind::Resource))
            }) || sub_unit_modifier_unit(ctx, key_text).is_some();

            if is_event_type {
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: TokenType::Event as u32,
                });
            } else if is_option_key {
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: TokenType::Struct as u32,
                });
            } else if is_meta {
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: TokenType::MetaScope as u32,
                });
            } else if is_var_key || is_file_var_key {
                // `var:` / `temp_var:` scope keys and file-wide `@` variables
                // both name a value the script itself defines.
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: TokenType::Variable as u32,
                });
            } else if is_block_param {
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: TokenType::Property as u32,
                });
            } else if is_on_actions_wrapper || is_on_action_key {
                // `on_actions = { }` and its direct children `on_* = { }`
                // are structural containers. Highlight as Keyword so they stand
                // out even without an entry in the trigger/effect keyword set.
                // Using Keyword keeps them theme-consistent with other top-level
                // containers (`focus_tree`, `ideas`, etc.).
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: TokenType::Keyword as u32,
                });
            } else if is_resource_modifier || is_keyword {
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: TokenType::Keyword as u32,
                });
            } else if let Some(kind) = resolve_entity_kind(ctx, key_text) {
                tokens.push(RawToken {
                    line: key_line,
                    start: key_start,
                    length: key_len,
                    token_type: entity_kind_to_token_type(*kind),
                });
            } else {
                // Contextual checks based on parent key
                let is_idea_category =
                    parent_key.is_some_and(|p| p == "ideas" || p == "idea_categories");

                let is_portrait_category = parent_key.is_some_and(|p| p == "portraits")
                    && matches!(key_text, "civilian" | "army" | "navy");

                let is_portrait_size =
                    matches!(parent_key, Some("civilian") | Some("army") | Some("navy"))
                        && matches!(key_text, "large" | "small");

                let is_equipment_group =
                    matches!(parent_key, Some("equipment_bonus") | Some("bonus"))
                        && ctx.equipment_groups.contains(key_text);

                if is_equipment_group {
                    tokens.push(RawToken {
                        line: key_line,
                        start: key_start,
                        length: key_len,
                        token_type: TokenType::EnumMember as u32,
                    });
                } else if is_idea_category {
                    tokens.push(RawToken {
                        line: key_line,
                        start: key_start,
                        length: key_len,
                        token_type: TokenType::Type as u32,
                    });
                } else if is_portrait_category || is_portrait_size {
                    tokens.push(RawToken {
                        line: key_line,
                        start: key_start,
                        length: key_len,
                        token_type: TokenType::Keyword as u32,
                    });
                } else if matches!(key_text, "x" | "y") {
                    // Coordinate/position parameters used in division templates,
                    // .gui, .gfx, and other placement contexts
                    tokens.push(RawToken {
                        line: key_line,
                        start: key_start,
                        length: key_len,
                        token_type: TokenType::Parameter as u32,
                    });
                } else if parent_key.is_none() {
                    // Top-level unclassified assignment keys (containers, mod-defined
                    // roots, scanner-less family entries) get baseline Property
                    // highlighting instead of being left plain. Deeper unknown keys
                    // stay uncolored to avoid misclassifying data values/params in
                    // contexts with specific semantics (e.g. clear_array bodies,
                    // decision-category blocks).
                    tokens.push(RawToken {
                        line: key_line,
                        start: key_start,
                        length: key_len,
                        token_type: TokenType::Property as u32,
                    });
                }
            }

            // Always emit operator token
            let op_line = ass.operator_range.start_line;
            let op_start = utf16.col_to_utf16(op_line, ass.operator_range.start_col);
            let op_len = utf16.range_len_utf16(
                op_line,
                ass.operator_range.start_col,
                ass.operator_range.end_col,
            );
            tokens.push(RawToken {
                line: op_line,
                start: op_start,
                length: op_len,
                token_type: TokenType::Operator as u32,
            });

            // Compute the anchor for entries INSIDE this block before
            // descending. Rules: a documented param-container anchors itself;
            // the direct children of the current anchor keep it (folder
            // instances hold the container's params one level down); anything
            // deeper consumes it (a folder's `available` body must not inherit
            // folder params).
            //
            // Decision and mission instances are the exception with no key to
            // hang on: they are arbitrarily named (`core_bwc = { … }` inside a
            // category), so nothing in the chain routes to the `decision`
            // schema. The file category identifies them, and the body anchors
            // to that schema, which puts `cancel_if_not_visible` on the same
            // footing as `fire_only_once` and `icon` instead of leaving the
            // ones missing from the static keyword set uncoloured.
            let child_anchor = if crate::data::hoi4_data::is_param_container(key_text) {
                Some(key_text)
            } else if param_anchor.is_some() && parent_key == param_anchor {
                param_anchor
            } else if let Some(schema) = parent_key.and_then(|parent| {
                crate::data::hoi4_data::is_instance_scoped_body_keys(
                    key_text,
                    parent,
                    &ctx.file_categories,
                )
            }) {
                Some(schema)
            } else if parent_key.is_some_and(|parent| {
                crate::data::hoi4_data::is_trait_definition_body_keys(
                    key_text,
                    parent,
                    &ctx.file_categories,
                )
            }) {
                Some("leader_trait")
            } else if parent_key.is_some_and(|parent| {
                crate::data::hoi4_data::is_equipment_body_keys(key_text, parent)
            }) {
                Some("equipment")
            } else if parent_key.is_some_and(|parent| {
                crate::data::hoi4_data::is_equipment_bonus_group_keys(key_text, parent)
            }) {
                Some("equipment_bonus_group")
            } else {
                None
            };

            push_value_tokens(
                &ass.value,
                tokens,
                ctx,
                file_vars,
                source,
                Some(key_text),
                utf16,
                child_anchor,
            );
        }
        Entry::Value(val) => {
            push_value_tokens(
                val,
                tokens,
                ctx,
                file_vars,
                source,
                parent_key,
                utf16,
                param_anchor,
            );
        }
        Entry::Comment(_, range) => {
            let com_line = range.start_line;
            let com_start = utf16.col_to_utf16(com_line, range.start_col);
            let com_len = utf16.range_len_utf16(com_line, range.start_col, range.end_col);
            tokens.push(RawToken {
                line: com_line,
                start: com_start,
                length: com_len,
                token_type: TokenType::Comment as u32,
            });
        }
    }
}

fn push_value_tokens(
    val: &NodeedValue,
    tokens: &mut Vec<RawToken>,
    ctx: &SemanticTokenContext,
    file_vars: &HashSet<String>,
    source: &str,
    parent_key: Option<&str>,
    utf16: &Utf16Index,
    param_anchor: Option<&str>,
) {
    // Precompute UTF-16 columns for the value range
    let val_line = val.range.start_line;
    let val_start = utf16.col_to_utf16(val_line, val.range.start_col);
    let val_len = utf16.range_len_utf16(val_line, val.range.start_col, val.range.end_col);

    match &val.value {
        Value::String(span) => {
            let s = span.resolve(source);

            // File-wide `@` variable use (`base = @SPE_BASE`) — Variable
            // whatever the enclosing key is.
            if is_file_variable(file_vars, s) {
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: TokenType::Variable as u32,
                });
                return;
            }

            let is_localization_value =
                parent_key.is_some_and(|k| LOCALIZATION_VALUE_FIELDS.contains(&k));

            if is_meta_scope(s) {
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: TokenType::MetaScope as u32,
                });
            } else if parent_key.is_some_and(|p| p == "technology_categories")
                && ctx.entity_names.get(s) == Some(&EntityKind::TechnologyTag)
            {
                // Bare category identifiers inside `technology_categories` —
                // the scanner knows them, so they render as their entity kind
                // even when the name collides with a trigger/effect keyword
                // (e.g. vanilla `armor`). The declared container wins over
                // the global keyword set.
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: entity_kind_to_token_type(EntityKind::TechnologyTag),
                });
            } else if parent_key.is_some_and(|p| p.eq_ignore_ascii_case("search_filters")) {
                // Focus search filters (`search_filters = { FOCUS_FILTER_X }`
                // inside focus/shared_focus): bare identifiers are filter
                // references, not triggers/effects — highlight as EnumMember
                // regardless of keyword collisions. Validity is the rule's
                // job; highlighting is structural (the container decides).
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: TokenType::EnumMember as u32,
                });
            } else if parent_key.is_some_and(|p| p.eq_ignore_ascii_case("picture"))
                && ctx
                    .file_categories
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case("Ideas"))
                && resolve_idea_picture_sprite(ctx, s)
            {
                // An idea's `picture = <name>` is a SPRITE reference, not an
                // entity reference: the engine resolves it through the prefix
                // rule in `rules::sprites` and loads that sprite. Falling
                // through to the entity lookup made the colour depend on
                // whether some *other* definition happened to share the name:
                // `picture = FKE_command_office` coloured as the idea of that
                // id, while a name that resolves only to a sprite stayed a
                // plain String. The container decides, so in an ideas file a
                // `picture` value gets the asset token once the sprite exists.
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: TokenType::Property as u32,
                });
            } else if ctx.keywords.contains(s) {
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: TokenType::Keyword as u32,
                });
            } else if parent_key == Some("date") {
                // Date values like "1936.1.1.12" or "1937.1.1" are stored as
                // strings (f64 can't handle multiple dots), but should be
                // highlighted as numbers like any other date/time literal.
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: TokenType::Number as u32,
                });
            } else {
                // Check entities and var: refs (skip for known
                // localization-key fields like name/desc/text).
                let is_loc = is_localization_value;
                if !is_loc {
                    if let Some(kind) = resolve_entity_kind(ctx, s) {
                        tokens.push(RawToken {
                            line: val_line,
                            start: val_start,
                            length: val_len,
                            token_type: entity_kind_to_token_type(*kind),
                        });
                        return;
                    } else if s.starts_with("var:") || s.starts_with("temp_var:") {
                        tokens.push(RawToken {
                            line: val_line,
                            start: val_start,
                            length: val_len,
                            token_type: TokenType::Variable as u32,
                        });
                        return;
                    }
                }
                // Event ID pattern: `id = namespace.integer` — when the
                // parent key is `id` and the value contains a dot, it's
                // almost certainly an event reference even if the scanner
                // hasn't indexed it yet (e.g. a newly written event).
                if parent_key == Some("id") && s.contains('.') {
                    tokens.push(RawToken {
                        line: val_line,
                        start: val_start,
                        length: val_len,
                        token_type: TokenType::Event as u32,
                    });
                    return;
                }
                // Fallback: highlight as String for visibility — catches
                // event IDs not yet in scanner data, option names, idea
                // names, desc keys, and any other unquoted string value
                // that doesn't match a keyword or entity.
                tokens.push(RawToken {
                    line: val_line,
                    start: val_start,
                    length: val_len,
                    token_type: TokenType::String as u32,
                });
            }
        }
        Value::Number(_) => {
            tokens.push(RawToken {
                line: val_line,
                start: val_start,
                length: val_len,
                token_type: TokenType::Number as u32,
            });
        }
        Value::Boolean(_) => {
            tokens.push(RawToken {
                line: val_line,
                start: val_start,
                length: val_len,
                token_type: TokenType::Boolean as u32,
            });
        }
        Value::Block(entries) => {
            for entry in entries {
                push_entry_tokens(
                    entry,
                    tokens,
                    ctx,
                    file_vars,
                    source,
                    parent_key,
                    utf16,
                    param_anchor,
                );
            }
        }
        Value::TaggedBlock(tag, entries, _) => {
            let tag_line = val.range.start_line;
            let tag_start = utf16.col_to_utf16(tag_line, val.range.start_col);
            let tag_len = utf16.range_len_utf16(
                tag_line,
                val.range.start_col,
                tag.len() as u32 + val.range.start_col,
            );
            tokens.push(RawToken {
                line: tag_line,
                start: tag_start,
                length: tag_len,
                token_type: TokenType::Keyword as u32,
            });
            for entry in entries {
                push_entry_tokens(
                    entry,
                    tokens,
                    ctx,
                    file_vars,
                    source,
                    parent_key,
                    utf16,
                    param_anchor,
                );
            }
        }
        Value::QuotedString(_) => {
            // Quoted string literals get String token type
            tokens.push(RawToken {
                line: val_line,
                start: val_start,
                length: val_len,
                token_type: TokenType::String as u32,
            });
        }
    }
}

// ── CSV file highlighting (definition.csv, adjacencies.csv) ──

/// Token type for a column in definition.csv (8‑column format).
/// Columns: Province ID;R;G;B;Type(land/sea/lake);Coastal(true/false);Terrain;Continent
fn definition_csv_col(col_idx: u32) -> u32 {
    match col_idx {
        0 | 1 | 2 | 3 | 7 => TokenType::Number as u32, // ID, R, G, B, continent
        4 | 5 => TokenType::Keyword as u32,            // type, coastal status
        6 => TokenType::Type as u32,                   // terrain
        _ => TokenType::String as u32,
    }
}

/// Token type for a column in adjacencies.csv (10‑column format).
/// Columns: From;To;Type;Through;start_x;start_y;stop_x;stop_y;adjacency_rule_name;comment
fn adjacency_csv_col(col_idx: u32) -> u32 {
    match col_idx {
        0 | 1 => TokenType::Number as u32, // start/end province IDs
        2 => TokenType::Keyword as u32,    // adjacency type
        3..=7 => TokenType::Number as u32, // through, x/y positions
        8 => TokenType::String as u32,     // adjacency rule name
        _ => TokenType::String as u32,
    }
}

/// Produce semantic tokens for a `.csv` HOI4 map file.
///
/// Two formats are recognised by column count:
/// - **8 columns** → `definition.csv` (province definitions)
/// - **10 columns** → `adjacencies.csv` (adjacency relations)
///
/// Comment lines (`# …`) are highlighted as Comment. Headers (first line
/// starting with `Province` / `From`) are fully Keyword. Data columns
/// are coloured positionally: numbers, keywords (type/coastal), and
/// terrain names (Type).
pub fn csv_semantic_tokens(content: &str) -> Option<SemanticTokensResult> {
    csv_semantic_tokens_impl(content, None)
}

pub fn csv_semantic_tokens_range(
    content: &str,
    range: &tower_lsp_server::ls_types::Range,
) -> Option<SemanticTokensResult> {
    csv_semantic_tokens_impl(content, Some((range.start.line, range.end.line)))
}

fn csv_semantic_tokens_impl(
    content: &str,
    line_range: Option<(u32, u32)>,
) -> Option<SemanticTokensResult> {
    let mut tokens = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        let line_u32 = line_idx as u32;
        if let Some((start, end)) = line_range {
            if line_u32 < start || line_u32 > end {
                continue;
            }
        }
        let utf16 = crate::utils::line_index::LineIndex::new(line);
        let trimmed = line.trim();

        // Skip empty lines
        if trimmed.is_empty() {
            continue;
        }

        // Comment lines starting with `#`
        if trimmed.starts_with('#') {
            if let Some(hash_pos) = line.find('#') {
                let hash_u16 = utf16.byte_to_utf16(hash_pos);
                let line_len_u16 = utf16.byte_to_utf16(line.len());
                tokens.push(RawToken {
                    line: line_u32,
                    start: hash_u16,
                    length: line_len_u16 - hash_u16,
                    token_type: TokenType::Comment as u32,
                });
            }
            continue;
        }

        // Detect header from the first column of the raw (untrimmed) line
        let is_header = {
            let first_semi = line.find(';');
            let first_col = match first_semi {
                Some(pos) => line[..pos].trim(),
                None => line.trim(),
            };
            let lowered = first_col.to_lowercase();
            lowered == "province" || lowered == "from"
        };

        // Count semicolons IN THE ORIGINAL LINE to determine column count.
        // This is the only reliable way to detect format (8-col vs 10-col)
        // because whitespace or leading/trailing semicolons affect trimming
        // but not the logical column structure.
        let semicolon_count = line.matches(';').count();

        // Minimum 1 semicolon (= 2 columns) to be a data line
        if semicolon_count == 0 {
            continue;
        }

        let is_adjacencies = semicolon_count >= 9; // 10 columns = 9 semicolons

        // Scan for semicolons in the *original* line to compute correct
        // column byte-offsets, so whitespace padding is handled correctly.
        let mut col_start = 0usize;
        let mut col_idx = 0u32;

        for (byte_pos, ch) in line.char_indices() {
            if ch != ';' {
                continue;
            }
            // Emit a token for the column that ends at this semicolon
            if col_start < byte_pos {
                if let Some(col_content) = line.get(col_start..byte_pos) {
                    let trimmed_val = col_content.trim();
                    if !trimmed_val.is_empty() {
                        let indent = col_content.len() - col_content.trim_start().len();
                        let content_start = col_start + indent;

                        let token_type = if is_header {
                            TokenType::Keyword as u32
                        } else if is_adjacencies {
                            adjacency_csv_col(col_idx)
                        } else {
                            definition_csv_col(col_idx)
                        };

                        let col_start_u16 = utf16.byte_to_utf16(content_start);
                        let col_end_u16 = utf16.byte_to_utf16(content_start + trimmed_val.len());
                        tokens.push(RawToken {
                            line: line_u32,
                            start: col_start_u16,
                            length: col_end_u16 - col_start_u16,
                            token_type,
                        });
                    }
                }
            }
            col_start = byte_pos + 1;
            col_idx += 1;
        }

        // Last column (after the final semicolon)
        if col_start < line.len() {
            if let Some(col_content) = line.get(col_start..) {
                let trimmed_val = col_content.trim();
                if !trimmed_val.is_empty() {
                    let indent = col_content.len() - col_content.trim_start().len();
                    let content_start = col_start + indent;

                    let token_type = if is_header {
                        TokenType::Keyword as u32
                    } else if is_adjacencies {
                        adjacency_csv_col(col_idx)
                    } else {
                        definition_csv_col(col_idx)
                    };

                    let col_start_u16 = utf16.byte_to_utf16(content_start);
                    let col_end_u16 = utf16.byte_to_utf16(content_start + trimmed_val.len());
                    tokens.push(RawToken {
                        line: line_u32,
                        start: col_start_u16,
                        length: col_end_u16 - col_start_u16,
                        token_type,
                    });
                }
            }
        }
    }

    // No tokens → caller returns None so TextMate grammar isn't overridden
    if tokens.is_empty() {
        return None;
    }

    Some(tokens_to_lsp(tokens))
}

struct RawToken {
    line: u32,
    start: u32,
    length: u32,
    token_type: u32,
}

// ── Re-exports for backwards compatibility ──

/// The Script type referenced in get_semantic_tokens signature.
use crate::parser::ast::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: call loc_semantic_tokens and collect (line, start, length, token_type_str)
    fn collect_loc_tokens(content: &str) -> Vec<(u32, u32, u32, String)> {
        let result = loc_semantic_tokens(content);
        match result {
            SemanticTokensResult::Tokens(t) => {
                // Decode delta encoding back to absolute positions
                let legend = [
                    "keyword",
                    "variable",
                    "string",
                    "number",
                    "operator",
                    "comment",
                    "type",
                    "event",
                    "function",
                    "enum",
                    "enum_member",
                    "struct",
                    "class",
                    "property",
                ];
                let mut absolute: Vec<(u32, u32, u32, u32)> = Vec::new();
                let mut last_line = 0u32;
                let mut last_start = 0u32;
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    let start = if st.delta_line == 0 {
                        last_start + st.delta_start
                    } else {
                        st.delta_start
                    };
                    absolute.push((line, start, st.length, st.token_type));
                    last_line = line;
                    last_start = start;
                }
                absolute
                    .into_iter()
                    .map(|(l, s, len, tt)| {
                        let name = legend
                            .get(tt as usize)
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("unknown({})", tt));
                        (l, s, len, name)
                    })
                    .collect()
            }
            _ => panic!("expected Tokens result"),
        }
    }

    #[test]
    fn test_loc_basic_entry() {
        let content = "l_english:\n KEY:0 \"Hello world\"\n";
        let tokens = collect_loc_tokens(content);
        // l_english: → keyword + operator
        assert_eq!(
            tokens[0],
            (0, 0, 9, "keyword".to_string()),
            "header keyword"
        );
        assert_eq!(tokens[1], (0, 9, 1, "operator".to_string()), "header colon");
        // KEY:0 "Hello world" → type + operator + number + string + string + string
        assert_eq!(tokens[2], (1, 1, 3, "type".to_string()), "key");
        assert_eq!(tokens[3], (1, 4, 1, "operator".to_string()), "key colon");
        assert_eq!(tokens[4], (1, 5, 1, "number".to_string()), "version");
        assert_eq!(tokens[5], (1, 7, 1, "string".to_string()), "open quote");
        assert_eq!(tokens[6], (1, 8, 11, "string".to_string()), "value");
        assert_eq!(tokens[7], (1, 19, 1, "string".to_string()), "close quote");
    }

    #[test]
    fn test_loc_color_codes() {
        let content = "l_english:\n KEY:0 \"Hello §Gworld§!\"\n";
        let tokens = collect_loc_tokens(content);
        // Check that §G and §! are operator (color codes changed from enum_member)
        let operators: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "operator").collect();
        // line: " KEY:0 \"Hello §Gworld§!\""
        // pos:   KEY:0 \"Hello §Gworld§!\"
        // 0: space, 1:K, 2:E, 3:Y, 4::, 5:0, 6:space, 7:\", 8:H, 9:e, 10:l, 11:l, 12:o, 13:space, 14:§, 15:G, 16:w, 17:o, 18:r, 19:l, 20:d, 21:§, 22:!, 23:\"
        let color_ops: Vec<&&(u32, u32, u32, String)> =
            operators.iter().filter(|t| t.2 == 2).collect();
        assert_eq!(
            color_ops.len(),
            2,
            "§G and §! are operator tokens of length 2"
        );
        assert!(
            operators.iter().any(|t| t.1 == 14 && t.2 == 2),
            "§G at col 14"
        );
        assert!(
            operators.iter().any(|t| t.1 == 21 && t.2 == 2),
            "§! at col 21"
        );
    }

    #[test]
    fn test_loc_scope_ref() {
        let content = "l_english:\n KEY:0 \"Hello [ROOT.GetName]\"\n";
        let tokens = collect_loc_tokens(content);
        // [ROOT.GetName] should produce: operator([) + function(content) + operator(])
        // line: " KEY:0 \"Hello [ROOT.GetName]\""
        // pos: 0:_,1:K,2:E,3:Y,4::,5:0,6:_,7:\",8:H,9:e,10:l,11:l,12:o,13:_,14:[,15:R...
        let operators: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "operator").collect();
        // Should have: header colon, key colon, [, ]
        assert!(
            operators.iter().any(|t| t.2 == 1 && t.1 == 14),
            "opening bracket at col 14"
        );
        let functions: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "function").collect();
        assert_eq!(functions.len(), 1, "scope content is function");
        assert_eq!(functions[0].1, 15); // "ROOT.GetName" starts at col 15
        assert_eq!(functions[0].2, 12); // "ROOT.GetName" length
    }

    #[test]
    fn test_loc_nested_key() {
        let content = "l_english:\n KEY:0 \"Hello $OTHER$\"\n";
        let tokens = collect_loc_tokens(content);
        // $OTHER$ should produce: operator($) + variable(OTHER) + operator($)
        // line: " KEY:0 \"Hello $OTHER$\""
        // pos: 7:\",8:H,9:e,10:l,11:l,12:o,13:_,14:$,15:O,16:T,17:H,18:E,19:R,20:$,21:\"
        let variables: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "variable").collect();
        assert_eq!(variables.len(), 1, "nested key is variable");
        assert_eq!(variables[0].1, 15); // OTHER starts at col 15
        assert_eq!(variables[0].2, 5); // "OTHER" length
    }

    #[test]
    fn test_loc_comment() {
        let content = "l_english:\n# This is a comment\n";
        let tokens = collect_loc_tokens(content);
        let comments: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "comment").collect();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].0, 1); // line 1
        assert_eq!(comments[0].1, 0); // starts at col 0
    }

    #[test]
    fn test_loc_closing_quote_is_highlighted() {
        // Regression test: closing quote must have its own String token
        let content = "l_english:\n KEY:0 \"Hello\"\n";
        let tokens = collect_loc_tokens(content);
        // Tokens on line 1 should be: type, operator, number, string(open), string(value), string(close)
        let line1_tokens: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.0 == 1).collect();
        // Last token on line 1 should be the closing quote
        let last = line1_tokens.last().unwrap();
        assert_eq!(last.3, "string", "closing quote should be string");
        assert_eq!(last.2, 1, "closing quote should be length 1");
        // line: " KEY:0 \"Hello\""
        // pos: 7:\",8:H,9:e,10:l,11:l,12:o,13:\"
        assert_eq!(last.1, 13, "closing quote at col 13");
    }

    #[test]
    fn test_loc_mixed_content() {
        let content = "l_english:\n MY_KEY:0 \"§GHello§! from [ROOT.GetName] with $NESTED$\"\n";
        let tokens = collect_loc_tokens(content);
        let operators: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "operator").collect();
        let functions: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "function").collect();
        let variables: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "variable").collect();
        let color_ops: Vec<&&(u32, u32, u32, String)> = operators
            .iter()
            .filter(|t| t.2 == 2 && (t.1 == 11 || t.1 == 18))
            .collect();
        assert_eq!(color_ops.len(), 2, "§G and §! as operator");
        assert_eq!(functions.len(), 1, "one scope ref");
        assert_eq!(variables.len(), 1, "one nested key");
    }

    #[test]
    fn test_loc_non_ascii_key_positions() {
        // Non-ASCII key before the colon must be highlighted with UTF-16 columns.
        let content = "l_english:\n König:0 \"value\"\n";
        let tokens = collect_loc_tokens(content);
        // Find the type token (key) on line 1
        let key_tok = tokens
            .iter()
            .find(|t| t.0 == 1 && t.3 == "type")
            .expect("key token");
        // " König" -> key starts at UTF-16 col 1 (space) length 6? "König" = 6 chars but König is 6 UTF-16 (K ö n i g = 5? wait König = K-ö-n-i-g =5 chars) Actually "König" = 5 chars. Let's assert start=1, length=5.
        assert_eq!(key_tok.1, 1, "key start utf16");
        assert_eq!(key_tok.2, 5, "key length utf16");
        // colon operator at col 6
        let colon_tok = tokens
            .iter()
            .find(|t| t.0 == 1 && t.3 == "operator" && t.2 == 1)
            .unwrap();
        assert_eq!(colon_tok.1, 6, "colon col utf16");
        // value string open quote
        let open = tokens
            .iter()
            .find(|t| t.0 == 1 && t.3 == "string" && t.2 == 1)
            .unwrap();
        assert_eq!(open.1, 9, "open quote col utf16");
    }

    #[test]
    fn test_loc_range_skips_outside_lines() {
        let content = "l_english:\n A:0 \"a\"\n B:0 \"b\"\n C:0 \"c\"\n";
        let range = tower_lsp_server::ls_types::Range {
            start: tower_lsp_server::ls_types::Position {
                line: 2,
                character: 0,
            },
            end: tower_lsp_server::ls_types::Position {
                line: 2,
                character: 10,
            },
        };
        let res = loc_semantic_tokens_range(content, &range);
        match res {
            SemanticTokensResult::Tokens(t) => {
                // decode
                let mut abs: Vec<(u32, u32)> = Vec::new();
                let mut ll = 0u32;
                let mut ls = 0u32;
                for st in &t.data {
                    let l = ll + st.delta_line;
                    let c = if st.delta_line == 0 {
                        ls + st.delta_start
                    } else {
                        st.delta_start
                    };
                    abs.push((l, c));
                    ll = l;
                    ls = c;
                }
                assert!(
                    abs.iter().all(|(l, _)| *l == 2),
                    "only line 2 tokens: {:?}",
                    abs
                );
                assert!(!abs.is_empty());
            }
            _ => panic!("expected tokens"),
        }
    }
    #[test]
    fn test_loc_no_version() {
        // Format: KEY: "value" (no version number)
        let content = "l_english:\n KEY: \"Hello\"\n";
        let tokens = collect_loc_tokens(content);
        // " KEY: \"Hello\""
        // pos: 1:K,2:E,3:Y,4::,5:_,6:\",...
        let line1_tokens: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.0 == 1).collect();
        // type, operator, string(open), string(value), string(close)
        assert_eq!(line1_tokens.len(), 5);
        assert_eq!(line1_tokens[1].3, "operator"); // :
        assert_eq!(line1_tokens[2].3, "string"); // opening " at col 6
        assert_eq!(line1_tokens[2].1, 6); // opening " at col 6
    }

    // ── CSV helper ──

    /// Helper: call csv_semantic_tokens and decode delta encoding into
    /// (line, start, length, token_type_name) tuples.
    fn collect_csv_tokens(content: &str) -> Vec<(u32, u32, u32, String)> {
        let result = csv_semantic_tokens(content).unwrap_or_else(|| {
            panic!("csv_semantic_tokens returned None for test content");
        });
        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
        ];
        match result {
            SemanticTokensResult::Tokens(t) => {
                let mut absolute: Vec<(u32, u32, u32, u32)> = Vec::new();
                let mut last_line = 0u32;
                let mut last_start = 0u32;
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    let start = if st.delta_line == 0 {
                        last_start + st.delta_start
                    } else {
                        st.delta_start
                    };
                    absolute.push((line, start, st.length, st.token_type));
                    last_line = line;
                    last_start = start;
                }
                absolute
                    .into_iter()
                    .map(|(l, s, len, tt)| {
                        let name = legend
                            .get(tt as usize)
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("unknown({})", tt));
                        (l, s, len, name)
                    })
                    .collect()
            }
            _ => panic!("expected Tokens result"),
        }
    }

    #[test]
    fn test_csv_def_basic_entry() {
        // definition.csv: Province ID;R;G;B;Type;Coastal;Terrain;Continent
        let content = "7;212;179;179;sea;true;ocean;0\n";
        let tokens = collect_csv_tokens(content);
        assert_eq!(tokens.len(), 8, "all 8 columns should produce tokens");
        // Province ID: col 0
        assert_eq!(tokens[0].0, 0);
        assert_eq!(tokens[0].1, 0);
        assert_eq!(tokens[0].2, 1);
        assert_eq!(tokens[0].3, "number");
        // R value: col 1
        assert_eq!(tokens[1].1, 2);
        assert_eq!(tokens[1].2, 3);
        assert_eq!(tokens[1].3, "number");
        // B value: col 3
        assert_eq!(tokens[3].1, 10);
        assert_eq!(tokens[3].2, 3);
        assert_eq!(tokens[3].3, "number");
        // Type 'sea': col 4 → keyword
        assert_eq!(tokens[4].1, 14);
        assert_eq!(tokens[4].2, 3);
        assert_eq!(tokens[4].3, "keyword");
        // Coastal 'true': col 5 → keyword
        assert_eq!(tokens[5].1, 18);
        assert_eq!(tokens[5].2, 4);
        assert_eq!(tokens[5].3, "keyword");
        // Terrain 'ocean': col 6 → type
        assert_eq!(tokens[6].1, 23);
        assert_eq!(tokens[6].2, 5);
        assert_eq!(tokens[6].3, "type");
        // Continent '0': col 7 → number
        assert_eq!(tokens[7].1, 29);
        assert_eq!(tokens[7].2, 1);
        assert_eq!(tokens[7].3, "number");
    }

    #[test]
    fn test_csv_def_comment() {
        let content = "# This is a province definition\n";
        let tokens = collect_csv_tokens(content);
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].0, 0); // line 0
        assert_eq!(tokens[0].1, 0); // starts at col 0
        assert_eq!(tokens[0].3, "comment");
    }

    #[test]
    fn test_csv_def_header() {
        let content = "Province;R;G;B;Terrain;Coastal;Continent;ID\n";
        let tokens = collect_csv_tokens(content);
        // All columns are keyword (header)
        assert_eq!(tokens.len(), 8, "all 8 header columns keyword");
        for (i, tok) in tokens.iter().enumerate() {
            assert_eq!(
                tok.3, "keyword",
                "header col {} should be keyword, got {:?}",
                i, tok
            );
        }
    }

    #[test]
    fn test_csv_adj_basic_entry() {
        // adjacencies.csv: From;To;Type;Through;start_x;start_y;stop_x;stop_y;adjacency_rule_name;comment
        let content = "6891;3838;sea;5579;-1;-1;-1;-1;;Sardinia-Corsica\n";
        let tokens = collect_csv_tokens(content);
        // Expect 9 tokens (two empty columns aren't emitted: after ;; and last is text)
        // Columns: 6891(0), 3838(1), sea(2), 5579(3), -1(4), -1(5), -1(6), -1(7), (8 empty - skipped), Sardinia-Corsica(9)
        // Number: cols 0,1,3,4,5,6,7 → 7 number tokens
        assert!(
            tokens.len() >= 7,
            "at least 7 non-empty columns → {}",
            tokens.len()
        );
        // Check types
        let numbers: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "number").collect();
        let keywords: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "keyword").collect();
        let strings: Vec<&(u32, u32, u32, String)> =
            tokens.iter().filter(|t| t.3 == "string").collect();
        assert_eq!(numbers.len(), 7, "7 number columns");
        assert_eq!(keywords.len(), 1, "adjacency type 'sea'");
        assert_eq!(strings.len(), 1, "comment text");
        // Verify adjacency type
        assert_eq!(keywords[0].3, "keyword");
        assert_eq!(keywords[0].2, 3); // "sea" length 3
    }

    #[test]
    fn test_csv_adj_comment() {
        let content = "# Comment line for adjacencies\n";
        let tokens = collect_csv_tokens(content);
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].3, "comment");
    }

    #[test]
    fn test_csv_whitespace_padding() {
        // definition.csv with extra whitespace around columns
        let content = "  7  ;  212  ;  179  ;  179  ;  sea  ;  true  ;  ocean  ;  0  \n";
        let tokens = collect_csv_tokens(content);
        assert_eq!(tokens.len(), 8, "all 8 padded columns tokenised");
        // Province ID: starts after padding
        assert_eq!(tokens[0].1, 2, "padded ID starts at col 2");
        assert_eq!(tokens[0].2, 1, "padded ID length 1");
        // Terrain
        assert_eq!(tokens[6].3, "type", "terrain is type");
    }

    #[test]
    fn test_csv_empty_lines_skipped() {
        let content = "7;212;179;179;sea;true;ocean;0\n\n\n114;40;15;15;land;false;plains;1\n";
        let tokens = collect_csv_tokens(content);
        assert_eq!(tokens.len(), 16, "2 data lines × 8 columns each");
    }

    #[test]
    fn test_event_option_name_value_gets_string_token() {
        // Option `name = my_name` inside a country_event — the value
        // `my_name` should get a String token, not be invisible.
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};

        let input = "\
country_event = {
    id = my_event.1
    option = {
        name = my_option_name
    }
}
";
        let (script, _) = parse_script(input);
        let mut keywords = HashSet::new();
        keywords.insert("country_event".to_string());
        keywords.insert("id".to_string());
        keywords.insert("option".to_string());
        keywords.insert("name".to_string());

        let ctx = SemanticTokenContext::new(Arc::new(keywords), Arc::new(HashMap::new()));
        let result = get_semantic_tokens(&script, &ctx);

        // Decode delta-encoded tokens
        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
        ];
        let mut tokens = Vec::new();
        let mut last_line = 0u32;
        let mut last_start = 0u32;
        match result {
            SemanticTokensResult::Tokens(t) => {
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    let start = if st.delta_line == 0 {
                        last_start + st.delta_start
                    } else {
                        st.delta_start
                    };
                    let name = legend
                        .get(st.token_type as usize)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("tt({})", st.token_type));
                    tokens.push((line, start, st.length, name));
                    last_line = line;
                    last_start = start;
                }
            }
            _ => panic!("expected Tokens result"),
        }

        // Tokens should include: country_event Event, = Operator,
        //   id Keyword, = Operator, my_event.1 String,
        //   option Struct, = Operator,
        //   name Keyword, = Operator, my_option_name String

        // Find the token for `my_option_name`
        let my_name_tokens: Vec<_> = tokens
            .iter()
            .filter(|(_, _, len, name)| *len == 14 && *name == "string")
            .collect();
        assert!(
            !my_name_tokens.is_empty(),
            "Expected 'my_option_name' to get a String token, got tokens:\n{:#?}",
            tokens,
        );

        // `my_event.1` (id value) is an event reference — should get Event
        // token even though it's not in scanner data.
        let id_val_tokens: Vec<_> = tokens
            .iter()
            .filter(|(_, _, len, name)| *len == 10 && *name == "event")
            .collect();
        assert!(
            !id_val_tokens.is_empty(),
            "Expected 'my_event.1' (id value) to get an Event token, got tokens:\n{:#?}",
            tokens,
        );

        // Verify `country_event` gets Event (not Keyword)
        let ce_token = tokens.iter().find(|(_, _, len, _)| *len == 13);
        assert!(
            ce_token.is_some(),
            "Expected 'country_event' token (len 13), got:\n{:#?}",
            tokens,
        );
        assert_eq!(
            ce_token.unwrap().3,
            "event",
            "'country_event' should get Event token type",
        );
    }

    #[test]
    fn test_block_param_keys_get_property_token() {
        // Sub-keys documented as parameters of their parent block (days/idea
        // inside add_timed_idea) get Property tokens via the parent-param
        // lookup — even with an EMPTY global keyword set, proving the
        // classification comes from the data, not hardcoded keywords.
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};

        let input = "\
add_timed_idea = {
    idea = SPE_new_southern_worker_rights
    days = 180
    months = 2
}
add_political_power = 100
";
        let (script, _) = parse_script(input);
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(HashMap::new()));
        let result = get_semantic_tokens(&script, &ctx);

        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
            "escape_character",
            "parameter",
            "boolean",
            "meta_scope",
        ];
        let mut tokens = Vec::new();
        let mut last_line = 0u32;
        let mut last_start = 0u32;
        match result {
            SemanticTokensResult::Tokens(t) => {
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    let start = if st.delta_line == 0 {
                        last_start + st.delta_start
                    } else {
                        st.delta_start
                    };
                    let name = legend
                        .get(st.token_type as usize)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("tt({})", st.token_type));
                    tokens.push((line, start, st.length, name));
                    last_line = line;
                    last_start = start;
                }
            }
            _ => panic!("expected Tokens result"),
        }

        // idea/days/months inside add_timed_idea -> property tokens
        for (expect_line, expect_len) in [(1, 4), (2, 4), (3, 6)] {
            let found: Vec<_> = tokens
                .iter()
                .filter(|(l, _s, len, name)| {
                    *l == expect_line && *len == expect_len && name == "property"
                })
                .collect();
            assert!(
                !found.is_empty(),
                "line {} expected a property token (len {}), got:\n{:#?}",
                expect_line,
                expect_len,
                tokens,
            );
        }
        // `days` must NOT be keyword anywhere — the empty keyword set proves
        // the parent-param path did the classification.
        assert!(
            tokens.iter().all(|(_, _, _, name)| name != "keyword"),
            "no keywords expected with an empty keyword set: {:#?}",
            tokens,
        );
    }

    #[test]
    fn test_var_scope_keys_get_variable_token() {
        // `var:` / `temp_var:` block keys are scope references into the
        // variable store — they highlight as Variable even with an empty
        // keyword/entity set (mirrors the value-side `var:` handling).
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};

        let input = "\
SPF_Invite_to_faction = {
\tavailable = {
\t\tvar:UNO_target = {
\t\t\thas_government = Villagism
\t\t}
\t\ttemp_var:scratch = {
\t\t\tset_variable = { x = 1 }
\t\t}
\t}
}
";
        let (script, _) = parse_script(input);
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(HashMap::new()));
        let result = get_semantic_tokens(&script, &ctx);

        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
            "escape_character",
            "parameter",
            "boolean",
            "meta_scope",
        ];
        let mut tokens = Vec::new();
        let mut last_line = 0u32;
        let mut last_start = 0u32;
        match result {
            SemanticTokensResult::Tokens(t) => {
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    let start = if st.delta_line == 0 {
                        last_start + st.delta_start
                    } else {
                        st.delta_start
                    };
                    let name = legend
                        .get(st.token_type as usize)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("tt({})", st.token_type));
                    tokens.push((line, start, st.length, name));
                    last_line = line;
                    last_start = start;
                }
            }
            _ => panic!("expected Tokens result"),
        }

        // `var:UNO_target` (line 2) and `temp_var:scratch` (line 5) keys
        // highlight as variable tokens covering the whole prefixed key.
        for (expect_line, expect_len) in [(2, 14), (5, 16)] {
            let found: Vec<_> = tokens
                .iter()
                .filter(|(l, _s, len, name)| {
                    *l == expect_line && *len == expect_len && name == "variable"
                })
                .collect();
            assert!(
                !found.is_empty(),
                "line {} expected a variable token (len {}), got:\n{:#?}",
                expect_line,
                expect_len,
                tokens,
            );
        }
    }

    #[test]
    fn test_non_ascii_var_scope_keys_do_not_panic() {
        // Regression: the key-side `var:` / `temp_var:` prefix test sliced
        // with a byte-length guard (`key[..9]`), which panics whenever the
        // index lands inside a multi-byte char. Keys may be non-ASCII
        // (`is_identifier_char` accepts them), and the test is computed for
        // EVERY assignment key, so `var:aééé` (10 bytes) and `temp_varé`
        // (10 bytes) each took the LSP connection down.
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};

        let input = "\
test_trigger = {
\tvar:aééé = { always = yes }
\ttemp_varé = { always = yes }
\tvar:ascii_ok = { always = yes }
}
";
        let (script, _) = parse_script(input);
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(HashMap::new()));
        let result = get_semantic_tokens(&script, &ctx);

        let mut variable_lines = Vec::new();
        let mut last_line = 0u32;
        match result {
            SemanticTokensResult::Tokens(t) => {
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    if st.token_type == TokenType::Variable as u32 {
                        variable_lines.push(line);
                    }
                    last_line = line;
                }
            }
            _ => panic!("expected Tokens result"),
        }

        // `var:aééé` (line 1) keeps its Variable token; `var:ascii_ok` (line 3)
        // is the ASCII control; `temp_varé` (line 2) is not a var reference.
        assert!(
            variable_lines.contains(&1),
            "non-ASCII var key lost its Variable token: {variable_lines:?}"
        );
        assert!(
            variable_lines.contains(&3),
            "ASCII var key lost its Variable token: {variable_lines:?}"
        );
        assert!(
            !variable_lines.contains(&2),
            "`temp_varé` is not a var reference: {variable_lines:?}"
        );
    }

    #[test]
    fn test_loop_op_and_var_op_subkeys_get_property_token() {
        // Fixed structural sub-keys of variable/array ops (`array` inside
        // for_each_scope_loop, `var`/`value` inside set_variable) resolve as
        // documented block params → Property — even with an empty keyword /
        // entity set, proving the classification comes from parameters data.
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};

        let input = "SPF_test = {\n\tcomplete_effect = {\n\t\tfor_each_scope_loop = {\n\t\t\tarray = core_countries\n\t\t}\n\t\tset_variable = {\n\t\t\tvar = my_var\n\t\t\tvalue = 5\n\t\t}\n\t}\n}\n";
        let (script, _) = parse_script(input);
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(HashMap::new()));
        let result = get_semantic_tokens(&script, &ctx);

        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
            "escape_character",
            "parameter",
            "boolean",
            "meta_scope",
        ];
        let mut tokens = Vec::new();
        let mut last_line = 0u32;
        let mut last_start = 0u32;
        match result {
            SemanticTokensResult::Tokens(t) => {
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    let start = if st.delta_line == 0 {
                        last_start + st.delta_start
                    } else {
                        st.delta_start
                    };
                    let name = legend
                        .get(st.token_type as usize)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("tt({})", st.token_type));
                    tokens.push((line, start, st.length, name));
                    last_line = line;
                    last_start = start;
                }
            }
            _ => panic!("expected Tokens result"),
        }

        // `array` (line 3), `var` (line 6), `value` (line 7) → property.
        for (expect_line, expect_len) in [(3, 5), (6, 3), (7, 5)] {
            let found: Vec<_> = tokens
                .iter()
                .filter(|(l, _s, len, name)| {
                    *l == expect_line && *len == expect_len && name == "property"
                })
                .collect();
            assert!(
                !found.is_empty(),
                "line {} expected a property token (len {}), got:\n{:#?}",
                expect_line,
                expect_len,
                tokens,
            );
        }

        // Negative control: `array` under a parent with no documented params
        // (`clear_array` takes a bare value) must NOT resolve as property —
        // proving the above comes from per-parent parameters data.
        let ctrl = "X = {\n\tclear_array = {\n\t\tarray = foo\n\t}\n}\n";
        let (script, _) = parse_script(ctrl);
        let result = get_semantic_tokens(&script, &ctx);
        match result {
            SemanticTokensResult::Tokens(t) => {
                let mut last_line = 0u32;
                let mut last_start = 0u32;
                for st in &t.data {
                    let line = last_line + st.delta_line;
                    let start = if st.delta_line == 0 {
                        last_start + st.delta_start
                    } else {
                        st.delta_start
                    };
                    last_line = line;
                    last_start = start;
                    assert!(
                        !(line == 2
                            && st.length == 5
                            && legend.get(st.token_type as usize).map(|s| s.as_ref())
                                == Some("property")),
                        "`array` under param-less clear_array must not be property",
                    );
                }
            }
            _ => panic!("expected Tokens result"),
        }
    }

    #[test]
    fn test_csv_adj_header_detection() {
        let content = "From;To;Type;Through;start_x;start_y;stop_x;stop_y;adjacency_rule_name\n";
        let tokens = collect_csv_tokens(content);
        assert_eq!(tokens.len(), 9, "9 header columns");
        for tok in &tokens {
            assert_eq!(tok.3, "keyword", "header should be keyword");
        }
    }

    /// `armor` is BOTH a vanilla trigger (global keyword) and a technology
    /// category. Inside `technology_categories = { armor }` the declared
    /// container wins: the value must render as the TechnologyTag entity
    /// kind (enum), not as a keyword.
    #[test]
    fn test_technology_category_value_beats_keyword_collision() {
        use crate::parser::parser;
        use std::sync::Arc as StdArc;

        let source = "technology_categories = {\n\tlight_air\n\tarmor\n}\n";
        let (script, _) = parser::parse_script(source);

        // `armor` collides: it's a global keyword AND a scanned TechnologyTag.
        let mut keywords = HashSet::new();
        keywords.insert("armor".to_string());
        keywords.insert("technology_categories".to_string());
        let mut entity_names = HashMap::new();
        entity_names.insert(
            "light_air".to_string(),
            crate::data::entity_lookup::EntityKind::TechnologyTag,
        );
        entity_names.insert(
            "armor".to_string(),
            crate::data::entity_lookup::EntityKind::TechnologyTag,
        );
        let ctx = SemanticTokenContext {
            keywords: StdArc::new(keywords),
            entity_names: StdArc::new(entity_names),
            file_categories: Vec::new(),
            equipment_groups: StdArc::new(HashSet::new()),
        };

        let result = get_semantic_tokens(&script, &ctx);
        let SemanticTokensResult::Tokens(t) = result else {
            panic!("expected Tokens result")
        };

        // Decode deltas to absolute (line, start, len, type).
        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
        ];
        let mut abs: Vec<(u32, u32, u32, &str)> = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in &t.data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            abs.push((
                line,
                start,
                st.length,
                legend.get(st.token_type as usize).copied().unwrap_or("?"),
            ));
            last_line = line;
            last_start = start;
        }

        // Line 1 `light_air` → enum (TechnologyTag), length 9.
        assert!(
            abs.iter()
                .any(|&(l, s, len, tt)| l == 1 && s == 1 && len == 9 && tt == "enum"),
            "light_air should be enum: {:#?}",
            abs
        );
        // Line 2 `armor` → enum, NOT keyword — the container beats the
        // global trigger-name collision.
        assert!(
            abs.iter()
                .any(|&(l, s, len, tt)| l == 2 && s == 1 && len == 5 && tt == "enum"),
            "armor should be enum inside technology_categories: {:#?}",
            abs
        );
        assert!(
            !abs.iter().any(|&(l, _, _, tt)| l == 2 && tt == "keyword"),
            "armor must not render as keyword inside its container: {:#?}",
            abs
        );
    }

    /// `naval_base` is both a province building and an Order of Battle fleet
    /// key. Inside a state's `buildings` block it must colour as the building
    /// entity, exactly like `naval_headquarters`. The real static keyword set
    /// is used, so the guard bites if the name is ever put back into it.
    #[test]
    fn test_state_building_entries_share_one_token_type() {
        use crate::data::entity_lookup::EntityKind;
        use crate::parser::parser;
        use std::sync::Arc as StdArc;

        let source = concat!(
            "state = {\n",
            "\tid = 91\n",
            "\thistory = {\n",
            "\t\tbuildings = {\n",
            "\t\t\tinfrastructure = 4\n",
            "\t\t\t1553 = {\n",
            "\t\t\t\tnaval_base = 8\n",
            "\t\t\t\tnaval_headquarters = 1\n",
            "\t\t\t}\n",
            "\t\t}\n",
            "\t}\n",
            "}\n",
        );
        let (script, _) = parser::parse_script(source);

        let mut entity_names = HashMap::new();
        entity_names.insert("naval_base".to_string(), EntityKind::Building);
        entity_names.insert("naval_headquarters".to_string(), EntityKind::Building);
        let ctx = SemanticTokenContext {
            keywords: StdArc::new(crate::backend::build_static_semantic_keywords()),
            entity_names: StdArc::new(entity_names),
            file_categories: Vec::new(),
            equipment_groups: StdArc::new(HashSet::new()),
        };

        let SemanticTokensResult::Tokens(t) = get_semantic_tokens(&script, &ctx) else {
            panic!("expected Tokens result")
        };
        let toks = decode_script_tokens(source, &t.data);
        let base = toks
            .iter()
            .find(|(l, text, _)| *l == 6 && text == "naval_base");
        let hq = toks
            .iter()
            .find(|(l, text, _)| *l == 7 && text == "naval_headquarters");
        let (Some(base), Some(hq)) = (base, hq) else {
            panic!("expected both building keys tokenised: {:#?}", toks)
        };
        assert_eq!(
            base.2, "struct",
            "naval_base is a building entry, not a keyword: {:#?}",
            toks
        );
        assert_eq!(
            hq.2, base.2,
            "the two building entries must agree: {:#?}",
            toks
        );
    }

    /// The Order of Battle form resolves as a documented field of the `fleet`
    /// schema: `naval_base` names the fleet's home port province, so it renders
    /// as a parameter (with hover), not as a global keyword.
    #[test]
    fn test_oob_fleet_naval_base_is_a_fleet_field() {
        use crate::parser::parser;
        use std::sync::Arc as StdArc;

        let source = concat!(
            "units = {\n",
            "\tfleet = {\n",
            "\t\tname = \"Alexander's Fleet\"\n",
            "\t\tnaval_base = 1827\n",
            "\t}\n",
            "}\n",
        );
        let (script, _) = parser::parse_script(source);
        let ctx = SemanticTokenContext {
            keywords: StdArc::new(crate::backend::build_static_semantic_keywords()),
            entity_names: StdArc::new(HashMap::new()),
            file_categories: Vec::new(),
            equipment_groups: StdArc::new(HashSet::new()),
        };

        let SemanticTokensResult::Tokens(t) = get_semantic_tokens(&script, &ctx) else {
            panic!("expected Tokens result")
        };
        let toks = decode_script_tokens(source, &t.data);
        assert!(
            toks.iter()
                .any(|(l, text, ty)| *l == 3 && text == "naval_base" && ty == "property"),
            "naval_base under fleet must resolve as a fleet parameter: {:#?}",
            toks
        );
    }

    #[test]
    fn test_folder_params_highlight_as_property_via_container() {
        use crate::parser::parser;
        use std::sync::Arc as StdArc;

        // `ledger`/`doctrine` are documented parameters of the
        // `technology_folders` param-container, one level above the folder
        // instance blocks — the anchor threading must lift them to Property.
        let source = "technology_folders = {\n\tindustry_folder = {\n\t\tledger = civilian\n\t\tdoctrine = yes\n\t}\n}\n";
        let (script, _) = parser::parse_script(source);

        let ctx = SemanticTokenContext {
            keywords: StdArc::new(HashSet::new()),
            entity_names: StdArc::new(HashMap::new()),
            file_categories: Vec::new(),
            equipment_groups: StdArc::new(HashSet::new()),
        };

        let result = get_semantic_tokens(&script, &ctx);
        let SemanticTokensResult::Tokens(t) = result else {
            panic!("expected Tokens result")
        };

        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
        ];
        let mut abs: Vec<(u32, u32, u32, &str)> = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in &t.data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            abs.push((
                line,
                start,
                st.length,
                legend.get(st.token_type as usize).copied().unwrap_or("?"),
            ));
            last_line = line;
            last_start = start;
        }

        // Lines 2 and 3: `ledger` and `doctrine` keys → property.
        assert!(
            abs.iter()
                .any(|&(l, s, len, tt)| l == 2 && s == 2 && len == 6 && tt == "property"),
            "ledger should be property inside a folder block: {:#?}",
            abs
        );
        assert!(
            abs.iter()
                .any(|&(l, s, len, tt)| l == 3 && s == 2 && len == 8 && tt == "property"),
            "doctrine should be property inside a folder block: {:#?}",
            abs
        );
    }

    #[test]
    fn test_folder_param_anchor_does_not_leak_into_available() {
        use crate::parser::parser;
        use std::sync::Arc as StdArc;

        // A folder's `available` trigger body must NOT inherit the container's
        // parameter table: a vanilla trigger named like a param would
        // mis-highlight. (`available` itself is a documented param of
        // technology_folders, so IT still renders as property; whatever sits
        // inside its block must not.)
        let source = "technology_folders = {\n\tindustry_folder = {\n\t\tavailable = {\n\t\t\thas_war = no\n\t\t}\n\t}\n}\n";
        let (script, _) = parser::parse_script(source);

        // `has_war` is a real trigger → global keyword. If the anchor leaked,
        // it would render as property instead.
        let mut keywords = HashSet::new();
        keywords.insert("has_war".to_string());
        let ctx = SemanticTokenContext {
            keywords: StdArc::new(keywords),
            entity_names: StdArc::new(HashMap::new()),
            file_categories: Vec::new(),
            equipment_groups: StdArc::new(HashSet::new()),
        };

        let result = get_semantic_tokens(&script, &ctx);
        let SemanticTokensResult::Tokens(t) = result else {
            panic!("expected Tokens result")
        };

        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
        ];
        let mut abs: Vec<(u32, u32, u32, &str)> = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in &t.data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            abs.push((
                line,
                start,
                st.length,
                legend.get(st.token_type as usize).copied().unwrap_or("?"),
            ));
            last_line = line;
            last_start = start;
        }

        // Line 2: `available` IS a technology_folders param → property.
        assert!(
            abs.iter().any(|&(l, _, _, tt)| l == 2 && tt == "property"),
            "available should be property (documented folder param): {:#?}",
            abs
        );
        // Line 3: `has_war` stays keyword — anchor consumed by `available`.
        assert!(
            abs.iter().any(|&(l, _, _, tt)| l == 3 && tt == "keyword"),
            "has_war must stay keyword inside available: {:#?}",
            abs
        );
        assert!(
            !abs.iter().any(|&(l, _, _, tt)| l == 3 && tt == "property"),
            "anchor must not leak into the available block: {:#?}",
            abs
        );
    }

    /// Focus search filters highlight as enum_member regardless of keyword
    /// collisions (`FOCUS_FILTER_INDUSTRY` contains no keyword, but a mod
    /// filter could collide; the container decides, validity is the rule's).
    #[test]
    fn test_search_filter_values_highlight_as_enum_member() {
        use crate::parser::parser;
        use std::sync::Arc as StdArc;

        let source =
            "focus = {\n\tid = TAG_f\n\tsearch_filters = {\n\t\tFOCUS_FILTER_POLITICAL\n\t}\n}\n";
        let (script, _) = parser::parse_script(source);

        // `FOCUS_FILTER_POLITICAL` is NOT in the keyword set — but even if a
        // mod filter collided with one, the container arm must win. Simulate
        // the collision by putting the whole name into keywords.
        let mut keywords = HashSet::new();
        keywords.insert("FOCUS_FILTER_POLITICAL".to_string());
        let ctx = SemanticTokenContext {
            keywords: StdArc::new(keywords),
            entity_names: StdArc::new(HashMap::new()),
            file_categories: Vec::new(),
            equipment_groups: StdArc::new(HashSet::new()),
        };

        let result = get_semantic_tokens(&script, &ctx);
        let SemanticTokensResult::Tokens(t) = result else {
            panic!("expected Tokens result")
        };

        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
        ];
        let mut abs: Vec<(u32, u32, u32, &str)> = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in &t.data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            abs.push((
                line,
                start,
                st.length,
                legend.get(st.token_type as usize).copied().unwrap_or("?"),
            ));
            last_line = line;
            last_start = start;
        }

        // Line 3 `FOCUS_FILTER_POLITICAL` → enum_member, NOT keyword.
        assert!(
            abs.iter().any(|&(l, _, len, tt)| l == 3
                && tt == "enum_member"
                && len == "FOCUS_FILTER_POLITICAL".len() as u32),
            "search filter value must be enum_member: {:#?}",
            abs
        );
        assert!(
            !abs.iter().any(|&(l, _, _, tt)| l == 3 && tt == "keyword"),
            "filter value must not render as keyword inside search_filters: {:#?}",
            abs
        );
    }

    #[test]
    fn test_builtin_variable_and_array_distinct_tokens() {
        use crate::data::entity_lookup::EntityKind;
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;

        // Script with builtin scalar `stability` (Variable → variable, 1)
        // and builtin array `faction_members` (Array → type, 6) plus a typo
        // that must stay String (2).
        let content = r#"any_of_scopes = { array = faction_members value = { is_target = THIS } }
check_variable = { var = stability value = 0.5 }
any_of_scopes = { array = faction_memebers value = { is_target = THIS } }
"#;
        let (script, _) = parse_script(content);

        // Entity names as Backend::update_entity_token_context builds them:
        // user-defined empty + builtins from hoi4_data.
        let mut entity_names: HashMap<String, EntityKind> = HashMap::new();
        for (k, v) in crate::data::hoi4_data::get_dynamic_variables() {
            let kind = if v.is_array {
                EntityKind::Array
            } else {
                EntityKind::Variable
            };
            entity_names.entry(k.clone()).or_insert(kind);
        }
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(entity_names));
        let result = get_semantic_tokens(&script, &ctx);
        let SemanticTokensResult::Tokens(t) = result else {
            panic!("expected tokens");
        };
        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
            "escape",
            "parameter",
            "boolean",
            "meta_scope",
        ];
        let mut abs: Vec<(u32, u32, u32, String, &str)> = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in &t.data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            let line_str = content.lines().nth(line as usize).unwrap_or("");
            let byte_start = crate::utf16_to_byte_offset(line_str, start as usize);
            let text = line_str[byte_start..][..st.length as usize].to_string();
            // But lines are byte-based? Simpler: just collect token type.
            abs.push((
                line,
                start,
                st.length,
                text,
                legend.get(st.token_type as usize).copied().unwrap_or("?"),
            ));
            last_line = line;
            last_start = start;
        }
        // `faction_members` on line 0 should be type (Array), not string/variable
        assert!(
            abs.iter()
                .any(|(l, _, _, txt, tt)| *l == 0 && txt == "faction_members" && *tt == "type"),
            "builtin array `faction_members` must highlight as type (Array), got {:#?}",
            abs
        );
        // `stability` on line 1 should be variable
        assert!(
            abs.iter()
                .any(|(l, _, _, txt, tt)| *l == 1 && txt == "stability" && *tt == "variable"),
            "builtin scalar `stability` must highlight as variable, got {:#?}",
            abs
        );
        // Typo on line 2 must NOT be variable/type — stays string
        assert!(
            abs.iter()
                .any(|(l, _, _, txt, tt)| *l == 2 && txt == "faction_memebers" && *tt == "string"),
            "typo `faction_memebers` must stay string, got {:#?}",
            abs
        );
        assert!(
            !abs.iter().any(|(l, _, _, txt, tt)| *l == 2
                && txt == "faction_memebers"
                && (*tt == "variable" || *tt == "type")),
            "typo must not highlight as variable/type {:#?}",
            abs
        );
    }

    #[test]
    fn test_user_variable_vs_array_distinct_tokens() {
        use crate::data::entity_lookup::EntityKind;
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;

        let content = r#"set_variable = { var = my_var value = 1 }
add_to_array = { array = my_array value = 2 }
check_variable = { var = my_var value = 1 }
any_of_scopes = { array = my_array value = { is_target = THIS } }
"#;
        let (script, _) = parse_script(content);
        let mut entity_names: HashMap<String, EntityKind> = HashMap::new();
        entity_names.insert("my_var".to_string(), EntityKind::Variable);
        entity_names.insert("my_array".to_string(), EntityKind::Array);
        // Also need builtins so they don't interfere
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(entity_names));
        let result = get_semantic_tokens(&script, &ctx);
        let SemanticTokensResult::Tokens(t) = result else {
            panic!("expected tokens");
        };
        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
            "escape",
            "parameter",
            "boolean",
            "meta_scope",
        ];
        let mut abs: Vec<(u32, String, &str)> = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in &t.data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            let line_str = content.lines().nth(line as usize).unwrap_or("");
            // Extract token text via byte offset (lines are ASCII here)
            let byte_start = crate::utf16_to_byte_offset(line_str, start as usize);
            let txt = line_str[byte_start..][..st.length as usize].to_string();
            abs.push((
                line,
                txt,
                legend.get(st.token_type as usize).copied().unwrap_or("?"),
            ));
            last_line = line;
            last_start = start;
        }
        // `my_var` as value on line 2 (`check_variable`) should be variable
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 2 && txt == "my_var" && *tt == "variable"),
            "user variable `my_var` must be variable, got {:#?}",
            abs
        );
        // `my_array` on line 3 should be type (Array)
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 3 && txt == "my_array" && *tt == "type"),
            "user array `my_array` must be type (Array), got {:#?}",
            abs
        );
    }

    #[test]
    fn test_scoped_and_case_insensitive_builtin_highlighting() {
        use crate::data::entity_lookup::EntityKind;
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;

        let content = r#"any_of_scopes = { array = ROOT.faction_members value = { is_target = THIS } }
any_of_scopes = { array = Faction_Members value = { is_target = THIS } }
check_variable = { var = ROOT.stability value = 0.5 }
check_variable = { var = STABILITY value = 0.5 }
is_in_array = { array = global.countries value = 42 }
is_in_array = { faction_members = THIS }
"#;
        let (script, _) = parse_script(content);
        let mut entity_names: HashMap<String, EntityKind> = HashMap::new();
        for (k, v) in crate::data::hoi4_data::get_dynamic_variables() {
            let kind = if v.is_array {
                EntityKind::Array
            } else {
                EntityKind::Variable
            };
            entity_names.entry(k.clone()).or_insert(kind);
        }
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(entity_names));
        let result = get_semantic_tokens(&script, &ctx);
        let SemanticTokensResult::Tokens(t) = result else {
            panic!("expected tokens");
        };
        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
            "escape",
            "parameter",
            "boolean",
            "meta_scope",
        ];
        let mut abs: Vec<(u32, String, &str)> = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in &t.data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            let line_str = content.lines().nth(line as usize).unwrap_or("");
            let byte_start = crate::utf16_to_byte_offset(line_str, start as usize);
            let txt = line_str[byte_start..][..st.length as usize].to_string();
            abs.push((
                line,
                txt,
                legend.get(st.token_type as usize).copied().unwrap_or("?"),
            ));
            last_line = line;
            last_start = start;
        }
        // Line 0: ROOT.faction_members → type (Array) via base stripping
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 0 && txt == "ROOT.faction_members" && *tt == "type"),
            "ROOT.faction_members must be type, got {:#?}",
            abs
        );
        // Line 1: Faction_Members (caps) → type via case-insensitive
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 1 && txt == "Faction_Members" && *tt == "type"),
            "Faction_Members caps must be type, got {:#?}",
            abs
        );
        // Line 2: ROOT.stability → variable
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 2 && txt == "ROOT.stability" && *tt == "variable"),
            "ROOT.stability must be variable, got {:#?}",
            abs
        );
        // Line 3: STABILITY caps → variable
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 3 && txt == "STABILITY" && *tt == "variable"),
            "STABILITY caps must be variable, got {:#?}",
            abs
        );
        // Line 4: global.countries → type (Array, Global scope)
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 4 && txt == "global.countries" && *tt == "type"),
            "global.countries must be type, got {:#?}",
            abs
        );
        // Line 5: shorthand `faction_members = THIS` key should be type
        assert!(
            abs.iter()
                .any(|(l, txt, tt)| *l == 5 && txt == "faction_members" && *tt == "type"),
            "shorthand faction_members key must be type, got {:#?}",
            abs
        );
    }

    /// Helper: decode a token stream into `(line, token_text, token_type_name)`
    /// using the real legend order.
    fn decode_script_tokens(content: &str, data: &[SemanticToken]) -> Vec<(u32, String, String)> {
        let legend = [
            "keyword",
            "variable",
            "string",
            "number",
            "operator",
            "comment",
            "type",
            "event",
            "function",
            "enum",
            "enum_member",
            "struct",
            "class",
            "property",
            "escape",
            "parameter",
            "boolean",
            "meta_scope",
        ];
        let mut out = Vec::new();
        let (mut last_line, mut last_start) = (0u32, 0u32);
        for st in data {
            let line = last_line + st.delta_line;
            let start = if st.delta_line == 0 {
                last_start + st.delta_start
            } else {
                st.delta_start
            };
            let line_str = content.lines().nth(line as usize).unwrap_or("");
            let byte_start = crate::utf16_to_byte_offset(line_str, start as usize);
            let txt = line_str
                .get(byte_start..)
                .and_then(|s| s.get(..st.length as usize))
                .unwrap_or("")
                .to_string();
            let ty = legend.get(st.token_type as usize).copied().unwrap_or("?");
            out.push((line, txt, ty.to_string()));
            last_line = line;
            last_start = start;
        }
        out
    }

    /// Helper: parse `content` and collect its script semantic tokens.
    fn collect_script_tokens(content: &str) -> Vec<(u32, String, String)> {
        use crate::parser::parser::parse_script;
        let (script, _) = parse_script(content);
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(HashMap::new()));
        let SemanticTokensResult::Tokens(t) = get_semantic_tokens(&script, &ctx) else {
            panic!("expected tokens");
        };
        decode_script_tokens(content, &t.data)
    }

    /// Helper: like [`collect_script_tokens`], with the document's file
    /// categories attached. Some block schemas are identified by file type
    /// alone (decision instances), so they are invisible without this.
    fn collect_script_tokens_in(
        content: &str,
        cats: &[&'static str],
    ) -> Vec<(u32, String, String)> {
        use crate::parser::parser::parse_script;
        let (script, _) = parse_script(content);
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(HashMap::new()))
            .with_file_categories(cats.to_vec());
        let SemanticTokensResult::Tokens(t) = get_semantic_tokens(&script, &ctx) else {
            panic!("expected tokens");
        };
        decode_script_tokens(content, &t.data)
    }

    /// Helper: like [`collect_script_tokens`], with entity names pre-seeded.
    ///
    /// Sprites live in `entity_names` under their `GFX_` name as
    /// `EntityKind::Sprite` — the same map `update_entity_token_context`
    /// builds from the scanners.
    fn collect_script_tokens_with_entities(
        content: &str,
        cats: &[&'static str],
        entities: &[(&str, crate::data::entity_lookup::EntityKind)],
    ) -> Vec<(u32, String, String)> {
        use crate::parser::parser::parse_script;
        let (script, _) = parse_script(content);
        let names: HashMap<String, crate::data::entity_lookup::EntityKind> =
            entities.iter().map(|(n, k)| (n.to_string(), *k)).collect();
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(names))
            .with_file_categories(cats.to_vec());
        let SemanticTokensResult::Tokens(t) = get_semantic_tokens(&script, &ctx) else {
            panic!("expected tokens");
        };
        decode_script_tokens(content, &t.data)
    }

    #[test]
    fn test_idea_picture_value_highlights_as_sprite() {
        // An idea `picture` is a sprite reference resolved through
        // `GFX_idea_<value>`. Before this, `FKE_command_office` coloured as
        // the *idea* of that id (the name collides), while a value that only
        // names a sprite (`TWN_pic`, `FRA_scw_…_focus`) stayed plain String.
        use crate::data::entity_lookup::EntityKind;
        let content = "\
ideas = {
    country = {
        A = {
            picture = TWN_pic
        }
        B = {
            picture = FKE_command_office
        }
        C = {
            picture = FRA_scw_intervention_republicans_focus
        }
        D = {
            picture = THO_crusaders
        }
        E = {
            picture = GFX_idea_explicit_sprite
        }
    }
}
";
        let toks = collect_script_tokens_with_entities(
            content,
            &["Ideas"],
            &[
                ("GFX_idea_TWN_pic", EntityKind::Sprite),
                (
                    "GFX_idea_FRA_scw_intervention_republicans_focus",
                    EntityKind::Sprite,
                ),
                ("GFX_idea_explicit_sprite", EntityKind::Sprite),
                // The same name is also an idea: the sprite reference wins.
                ("FKE_command_office", EntityKind::Idea),
                ("GFX_idea_FKE_command_office", EntityKind::Sprite),
            ],
        );
        for (line, value) in [
            (3u32, "TWN_pic"),
            (6, "FKE_command_office"),
            (9, "FRA_scw_intervention_republicans_focus"),
            (15, "GFX_idea_explicit_sprite"),
        ] {
            assert!(
                toks.iter()
                    .any(|(l, t, ty)| *l == line && t == value && ty == "property"),
                "{value} must highlight as a sprite (property), got {toks:#?}"
            );
        }
        // A value with no sprite behind it keeps the fallback colour: the
        // highlighter must not claim an asset that does not exist.
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 12 && t == "THO_crusaders" && ty == "string"),
            "unresolved picture stays a string, got {toks:#?}"
        );
    }

    #[test]
    fn test_idea_picture_rule_is_scoped_to_ideas_files() {
        // Control: outside an ideas document `picture` has no idea semantics,
        // so the sprite registry is never consulted — the same value colours
        // as the entity it names.
        use crate::data::entity_lookup::EntityKind;
        let content = "\
some_block = {
    picture = FKE_command_office
}
";
        let toks = collect_script_tokens_with_entities(
            content,
            &[],
            &[
                ("FKE_command_office", EntityKind::Idea),
                ("GFX_idea_FKE_command_office", EntityKind::Sprite),
            ],
        );
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 1 && t == "FKE_command_office" && ty == "class"),
            "without the Ideas category the value must not be a sprite token, got {toks:#?}"
        );
    }

    #[test]
    fn test_dynamic_idea_picture_is_not_highlighted_as_sprite() {
        // A sprite name built from loc (`[GetX]`) cannot be resolved statically,
        // so it must not be claimed as an asset reference.
        use crate::data::entity_lookup::EntityKind;
        let content = "\
ideas = {
    country = {
        A = {
            picture = GFX_[GetPictureName]
        }
    }
}
";
        let toks = collect_script_tokens_with_entities(
            content,
            &["Ideas"],
            // The name the prefix rule would build if brackets were not
            // rejected — seeded so the guard is what the assertion measures.
            &[("GFX_idea_GFX_[GetPictureName]", EntityKind::Sprite)],
        );
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 3 && t == "GFX_[GetPictureName]" && ty == "string"),
            "dynamic picture name stays a string, got {toks:#?}"
        );
    }

    #[test]
    fn test_decision_instance_params_get_property_token() {
        // Decision instances are arbitrarily named, so no key in the chain
        // routes to the `decision` schema; the file category identifies the
        // body. Every documented parameter must tokenize like an event body's
        // parameters do, not just the ones that happen to sit in the static
        // keyword set (`fire_only_once` was keyword, `cancel_if_not_visible`
        // was nothing at all).
        let content = "\
bwc_cat = {
    core_bwc = {
        cancel_if_not_visible = yes
        fire_only_once = yes
        days_re_enable = 30
        available = {
            compliance > 50
        }
    }
}
";
        let toks = collect_script_tokens_in(content, &["Decisions"]);
        for (line, key) in [
            (2u32, "cancel_if_not_visible"),
            (3, "fire_only_once"),
            (4, "days_re_enable"),
            (5, "available"),
        ] {
            assert!(
                toks.iter()
                    .any(|(l, t, ty)| *l == line && t == key && ty == "property"),
                "{key} must be a property token inside a decision body, got {:#?}",
                toks
            );
        }
        // The anchor is consumed on descent: triggers inside `available` are
        // not decision parameters.
        assert!(
            !toks
                .iter()
                .any(|(l, t, ty)| *l == 6 && t == "compliance" && ty == "property"),
            "the decision anchor must not leak into `available`, got {:#?}",
            toks
        );

        // Control: the same text outside a Decisions file has no schema to
        // anchor to, so these keys stay uncoloured.
        let plain = collect_script_tokens(content);
        assert!(
            !plain.iter().any(|(_, t, _)| t == "cancel_if_not_visible"),
            "without the file category the key must not be tokenized, got {:#?}",
            plain
        );
    }

    #[test]
    fn test_decision_highlight_states_params_get_property_tokens() {
        // `highlight_states` is a nested block: nothing in the key chain carries
        // its parameters, so before the schema entry every key inside it was
        // plain text (`state` alone was coloured, as a keyword).
        let content = "\
bwc_cat = {
    dec = {
        highlight_states = {
            highlight_state_targets = {
                state = 724
            }
            highlight_states_trigger = {
                is_capital = yes
            }
            highlight_provinces = { 123 456 }
            highlight_only_provinces = yes
            highlight_color_while_active = 3
            highlight_color_before_active = 2
        }
    }
}
";
        let toks = collect_script_tokens_in(content, &["Decisions"]);
        for (line, key) in [
            (3u32, "highlight_state_targets"),
            (6, "highlight_states_trigger"),
            (9, "highlight_provinces"),
            (10, "highlight_only_provinces"),
            (11, "highlight_color_while_active"),
            (12, "highlight_color_before_active"),
        ] {
            assert!(
                toks.iter()
                    .any(|(l, t, ty)| *l == line && t == key && ty == "property"),
                "{key} must be a property token, got {:#?}",
                toks
            );
        }
    }

    #[test]
    fn test_decision_category_block_is_not_anchored_to_the_instance_schema() {
        // A category sits at the top level and has its own keys (`icon`,
        // `picture`, `visible`). Only instance bodies get the `decision`
        // schema, so category-level `icon` must stay uncoloured here.
        let content = "bwc_cat = {\n    icon = GFX_decision_category_generic\n}\n";
        let toks = collect_script_tokens_in(content, &["Decisions"]);
        assert!(
            !toks
                .iter()
                .any(|(l, t, ty)| *l == 1 && t == "icon" && ty == "property"),
            "category blocks must not resolve against the decision schema, got {:#?}",
            toks
        );
    }

    #[test]
    fn test_file_variable_definition_and_uses_highlight_as_variable() {
        // `@NAME = 10` defines a variable that applies to the whole file. The
        // definition and every use highlight as Variable; a name this file does
        // not define stays a plain string.
        let content = "@SPE_BASE = 10\nbase = @SPE_BASE\nfactor = @SPE_UNDEFINED\n";
        let toks = collect_script_tokens(content);
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 0 && t == "@SPE_BASE" && ty == "variable"),
            "file-variable definition must be variable, got {:#?}",
            toks
        );
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 1 && t == "@SPE_BASE" && ty == "variable"),
            "file-variable use must be variable, got {:#?}",
            toks
        );
        assert!(
            !toks
                .iter()
                .any(|(l, t, ty)| *l == 2 && t == "@SPE_UNDEFINED" && ty == "variable"),
            "a name undefined in this file must not be variable, got {:#?}",
            toks
        );
    }

    #[test]
    fn test_file_variable_targeted_suffixes_stay_strings() {
        // `name@TAG` targets a variable/flag at a country — the `@` there is not
        // a file variable, even when one of that name exists in the file.
        let content = "@iron = 5\nset_temp_variable = { t = resource@iron }\nset_country_flag = my_flag_@PREV\n";
        let toks = collect_script_tokens(content);
        for text in ["resource@iron", "my_flag_@PREV"] {
            assert!(
                toks.iter().any(|(_, t, ty)| t == text && ty == "string"),
                "{text} must stay a string, got {:#?}",
                toks
            );
            assert!(
                !toks.iter().any(|(_, t, ty)| t == text && ty == "variable"),
                "{text} must not be a file variable, got {:#?}",
                toks
            );
        }
    }

    #[test]
    fn test_file_variable_indented_definition_and_case_insensitive_use() {
        // Vanilla defines file variables indented inside a block
        // (common/technologies/electronic_mechanical_engineering.txt:
        // `technologies = { @radio = -3 ... }`), and uses match
        // case-insensitively like every other script name.
        let content = "technologies = {\n\t@radio = -3\n\tradio_tech = { position = { x = @radio } }\n}\nbase = @RADIO\n";
        let toks = collect_script_tokens(content);
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 1 && t == "@radio" && ty == "variable"),
            "indented file-variable definition must be variable, got {:#?}",
            toks
        );
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 2 && t == "@radio" && ty == "variable"),
            "file-variable use inside a nested block must be variable, got {:#?}",
            toks
        );
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 4 && t == "@RADIO" && ty == "variable"),
            "case-insensitive file-variable use must be variable, got {:#?}",
            toks
        );
    }

    #[test]
    fn test_file_variable_block_valued_key_is_not_a_definition() {
        // File variables are scalars — no `@name = { }` exists in the vanilla or
        // mod corpora, so a block-valued `@` key defines nothing and neither it
        // nor its uses highlight.
        let content = "@not_a_var = { x = 1 }\nbase = @not_a_var\n";
        let toks = collect_script_tokens(content);
        assert!(
            !toks.iter().any(|(_, _, ty)| ty == "variable"),
            "block-valued `@` key must not define a file variable, got {:#?}",
            toks
        );
    }

    #[test]
    fn test_file_variable_highlighted_via_range_request() {
        // The viewport (range) entry point must highlight file variables too —
        // the definition can be scrolled off-screen while the use is visible.
        use crate::parser::parser::parse_script;
        use tower_lsp_server::ls_types::{Position, Range as LspRange};
        let content = "@SPE_BASE = 10\nfiller = 1\nbase = @SPE_BASE\n";
        let (script, _) = parse_script(content);
        let ctx = SemanticTokenContext::new(Arc::new(HashSet::new()), Arc::new(HashMap::new()));
        let range = LspRange {
            start: Position {
                line: 2,
                character: 0,
            },
            end: Position {
                line: 2,
                character: 20,
            },
        };
        let SemanticTokensResult::Tokens(t) = get_semantic_tokens_range(&script, &ctx, &range)
        else {
            panic!("expected tokens");
        };
        let toks = decode_script_tokens(content, &t.data);
        assert!(
            toks.iter()
                .any(|(l, t, ty)| *l == 2 && t == "@SPE_BASE" && ty == "variable"),
            "file-variable use in a range request must be variable, got {:#?}",
            toks
        );
    }

    #[test]
    fn per_resource_modifiers_are_keywords() {
        use crate::data::entity_lookup::EntityKind;
        use crate::lsp::semantic_tokens::{SemanticTokenContext, get_semantic_tokens};
        use crate::parser::parser::parse_script;
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;

        // The engine generates one modifier per entry in `common/resources/*.txt`,
        // so a mod's own resources produce keys no table can list (Hearts of
        // Minecraft ships hom_coal, lazurite, redstone, gunpowder, wood, ...).
        let content = r#"sabotaged_resources = {
    remove_trigger = {
        always = no
    }
    temporary_state_resource_iron = 1
    temporary_state_resource_hom_coal = 2
    state_resource_iron = 3
    country_resource_iron = 4
    local_resources_iron_factor = 5
    modifier_army_sub_unit_penal_battalion_attack_factor = 6
    modifier_army_sub_unit_penal_battalion_defence_factor = 7
    temporary_state_resource_unobtainium = 8
    modifier_army_sub_unit_not_a_unit_attack_factor = 9
}
"#;
        let (script, _) = parse_script(content);
        let mut keywords: HashSet<String> = HashSet::new();
        keywords.insert("remove_trigger".to_string());
        let mut entity_names: HashMap<String, EntityKind> = HashMap::new();
        entity_names.insert("iron".to_string(), EntityKind::Resource);
        entity_names.insert("hom_coal".to_string(), EntityKind::Resource);
        entity_names.insert("penal_battalion".to_string(), EntityKind::UnitType);
        let ctx = SemanticTokenContext::new(Arc::new(keywords), Arc::new(entity_names));
        let SemanticTokensResult::Tokens(t) = get_semantic_tokens(&script, &ctx) else {
            panic!("expected tokens");
        };
        let toks = decode_script_tokens(content, &t.data);
        let ty = |text: &str| {
            toks.iter()
                .find(|(_, t, _)| t == text)
                .map(|(_, _, ty)| ty.clone())
        };
        for key in [
            "remove_trigger",
            "temporary_state_resource_iron",
            "temporary_state_resource_hom_coal",
            "state_resource_iron",
            "country_resource_iron",
            "local_resources_iron_factor",
            "modifier_army_sub_unit_penal_battalion_attack_factor",
            "modifier_army_sub_unit_penal_battalion_defence_factor",
        ] {
            assert_eq!(
                ty(key).as_deref(),
                Some("keyword"),
                "{key} must be a keyword, got {toks:#?}"
            );
        }
        for key in [
            "temporary_state_resource_unobtainium",
            "modifier_army_sub_unit_not_a_unit_attack_factor",
        ] {
            assert_eq!(
                ty(key),
                None,
                "{key} names no scanned resource or sub-unit and must stay uncoloured"
            );
        }
    }
}

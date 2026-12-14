use crate::data::interner::InternedStr;
use crate::parser::ast;
use crate::parser::parser;
use crate::scope::scope::{Scope, ScopeCtx, ScopeStack, is_array_scope_loop_key};
use std::collections::HashMap;
use std::path::PathBuf;
#[derive(Debug, Clone)]
pub struct Variable {
    #[allow(dead_code)]
    pub name: String,
    pub path: InternedStr,
    pub range: ast::Range,
    /// Statically inferred scope of the stored value (`Scope::Unknown` when
    /// the value is numeric, contextual (THIS/PREV/ROOT), or otherwise not a
    /// statically known scope reference). Used to resolve `var:name = { }`
    /// scope blocks. Only TAG-anchored values (`HAB`, `HAB.id`) infer
    /// `Country` — everything else stays `Unknown` (false negatives over
    /// false positives).
    pub scope: Scope,
}

#[derive(Debug, Clone)]
pub struct Array {
    #[allow(dead_code)]
    pub name: String,
    pub path: InternedStr,
    pub range: ast::Range,
    /// Set from `add_to_temp_array` (vs `add_to_array`). Kept because the
    /// temp/regular distinction is engine-semantic and deliberately computed
    /// at the scan site — no consumer reads it yet.
    #[allow(dead_code)]
    pub is_temp: bool,
    /// Statically inferred scope of the values appended to this array
    /// (`Scope::Unknown` when they cannot be resolved: numbers, chains,
    /// variables, or a `THIS` whose frame is polymorphic). Used to resolve the
    /// body scope of scope-changing array loops (`for_each_scope_loop`,
    /// `random_scope_in_array`, `any_of_scopes`, `all_of_scopes`).
    pub element_scope: Scope,
}

#[derive(Debug, Clone)]
pub struct EventTarget {
    #[allow(dead_code)]
    pub name: String,
    pub path: InternedStr,
    pub range: ast::Range,
    pub is_global: bool,
    pub scope: Scope,
}

pub struct ScanResult {
    pub variables: HashMap<String, Vec<Variable>>,
    pub arrays: HashMap<String, Vec<Array>>,
    pub event_targets: HashMap<String, Vec<EventTarget>>,
}

pub fn scan_variable_files<F>(files: &[PathBuf], filter: &F) -> ScanResult
where
    F: Fn(&std::path::Path) -> bool,
{
    let mut variables: HashMap<String, Vec<Variable>> = HashMap::new();
    let mut arrays: HashMap<String, Vec<Array>> = HashMap::new();
    let mut event_targets: HashMap<String, Vec<EventTarget>> = HashMap::new();

    crate::utils::fs_util::parse_winning_files(files, filter, |path, content| {
        let (script, _) = parser::parse_script(&content);
        scan_entries(
            &script.entries,
            &script.source,
            &path.to_string_lossy(),
            &mut variables,
            &mut arrays,
            &mut event_targets,
        );
    });

    ScanResult {
        variables,
        arrays,
        event_targets,
    }
}

pub(crate) fn scan_entries(
    entries: &[ast::Entry],
    source: &str,
    path: &str,
    variables: &mut HashMap<String, Vec<Variable>>,
    arrays: &mut HashMap<String, Vec<Array>>,
    event_targets: &mut HashMap<String, Vec<EventTarget>>,
) {
    let uri = path.replace('\\', "/");
    let initial = crate::scope::scope::initial_scope_for_uri(&uri);
    let sctx = ScopeCtx::new(&uri, None, None, None, None);
    let mut stack = ScopeStack::new(initial);
    scan_entries_scoped(
        entries,
        source,
        path,
        &mut stack,
        &sctx,
        variables,
        arrays,
        event_targets,
    );
}

/// Scope-tracking scan walk. Mirrors the push/pop rules of the validation
/// walker (`rules::visitor::walk_entries`) so an `add_to_array` inside an
/// iterator resolves the same scope HOM004 would assign to a trigger there.
#[allow(clippy::too_many_arguments)]
fn scan_entries_scoped(
    entries: &[ast::Entry],
    source: &str,
    path: &str,
    stack: &mut ScopeStack,
    sctx: &ScopeCtx,
    variables: &mut HashMap<String, Vec<Variable>>,
    arrays: &mut HashMap<String, Vec<Array>>,
    event_targets: &mut HashMap<String, Vec<EventTarget>>,
) {
    for entry in entries {
        match entry {
            ast::Entry::Assignment(ass) => {
                let key = ass.key_text(source);
                let mut pushed = false;
                if matches!(
                    &ass.value.value,
                    ast::Value::Block(_) | ast::Value::TaggedBlock(_, _, _)
                ) {
                    // The array registry is still being built during the scan,
                    // so a scope loop is conservatively Polymorphic here: an
                    // array populated inside a loop keeps its element scope
                    // Unknown instead of inheriting the loop's caller scope.
                    let (s, is_transparent) = if is_array_scope_loop_key(key) {
                        (Scope::Polymorphic, false)
                    } else {
                        stack.resolve_entry_scope(key, sctx)
                    };
                    if s != Scope::Unknown || key.contains(':') || key.contains('.') {
                        stack.push_with(s, is_transparent);
                        pushed = true;
                    }
                }
                match key {
                    "set_variable"
                    | "set_temp_variable"
                    | "set_local_variable"
                    | "change_variable"
                    | "multiply_variable"
                    | "multiply_temp_variable"
                    | "divide_variable"
                    | "divide_temp_variable"
                    | "add_to_variable"
                    | "add_to_temp_variable"
                    | "subtract_from_variable"
                    | "subtract_from_temp_variable"
                    | "clamp_variable"
                    | "clamp_temp_variable"
                    | "round_variable"
                    | "round_temp_variable"
                    | "modulo_variable"
                    | "modulo_temp_variable"
                    | "clear_variable"
                    | "has_variable"
                    | "check_variable"
                    | "set_variable_to_random"
                    | "set_temp_variable_to_random" => {
                        handle_variable_assignment(ass, source, path, variables);
                    }
                    "save_event_target_as" | "save_global_event_target_as" => {
                        handle_event_target_assignment(ass, source, path, event_targets);
                    }
                    "add_to_array" | "add_to_temp_array" => {
                        let is_temp = key.eq_ignore_ascii_case("add_to_temp_array");
                        handle_array_assignment(
                            ass, source, path, arrays, is_temp, stack, variables,
                        );
                    }
                    _ => {
                        // Recurse into blocks
                        match &ass.value.value {
                            ast::Value::Block(inner) => scan_entries_scoped(
                                inner,
                                source,
                                path,
                                stack,
                                sctx,
                                variables,
                                arrays,
                                event_targets,
                            ),
                            ast::Value::TaggedBlock(_, inner, _) => scan_entries_scoped(
                                inner,
                                source,
                                path,
                                stack,
                                sctx,
                                variables,
                                arrays,
                                event_targets,
                            ),
                            _ => {}
                        }
                    }
                }
                if pushed {
                    stack.pop();
                }
            }
            ast::Entry::Value(val) => match &val.value {
                ast::Value::Block(inner) => scan_entries_scoped(
                    inner,
                    source,
                    path,
                    stack,
                    sctx,
                    variables,
                    arrays,
                    event_targets,
                ),
                ast::Value::TaggedBlock(_, inner, _) => scan_entries_scoped(
                    inner,
                    source,
                    path,
                    stack,
                    sctx,
                    variables,
                    arrays,
                    event_targets,
                ),
                _ => {}
            },
            _ => {}
        }
    }
}

fn handle_variable_assignment(
    ass: &ast::Assignment,
    source: &str,
    path: &str,
    variables: &mut HashMap<String, Vec<Variable>>,
) {
    match &ass.value.value {
        ast::Value::String(name_span) => {
            let name = name_span.resolve(source).to_string();
            add_variable(variables, name, path, &ass.value.range, Scope::Unknown);
        }
        ast::Value::Block(inner) => {
            let mut found_var = false;
            let mut value_text: Option<String> = None;
            // Collect (name, value) pairs. A block normally holds one
            // variable op; handle each `var=`-style entry so multi-entry
            // blocks don't silently drop definitions. `value` may come
            // before `var`, so insert only after the full scan.
            let mut pending: Vec<(String, ast::Range)> = Vec::new();
            for entry in inner {
                if let ast::Entry::Assignment(inner_ass) = entry {
                    let key = inner_ass.key_text(source);
                    if key == "var" || key == "variable" || key == "name" || key == "temp_var" {
                        if let Some(name) = inner_ass.value.value.as_str(source) {
                            pending.push((name.to_string(), inner_ass.value.range.clone()));
                            found_var = true;
                        }
                    } else if key.eq_ignore_ascii_case("value") {
                        if value_text.is_none() {
                            if let Some(v) = inner_ass.value.value.as_str(source) {
                                value_text = Some(v.to_string());
                            }
                        }
                    }
                }
            }
            for (name, range) in pending {
                let scope = value_text
                    .as_deref()
                    .map(infer_var_scope_from_value_text)
                    .unwrap_or(Scope::Unknown);
                add_variable(variables, name, path, &range, scope);
            }
            // Shorthand form: no explicit var/temp_var found, treat single-entry key as variable name
            if !found_var && inner.len() == 1 {
                if let ast::Entry::Assignment(inner_ass) = &inner[0] {
                    let var_name = inner_ass.key_text(source).to_string();
                    let scope = inner_ass
                        .value
                        .value
                        .as_str(source)
                        .map(infer_var_scope_from_value_text)
                        .unwrap_or(Scope::Unknown);
                    add_variable(variables, var_name, path, &inner_ass.key_range, scope);
                }
            }
        }
        _ => {}
    }
}

/// Infer the scope of a variable's stored value from its raw RHS text.
///
/// Only TAG-anchored references are certain: `HAB`, `VN6`, `HAB.id`,
/// `DEN.supporting_nation`-style values whose head segment is a
/// syntactically valid country tag resolve to `Country` (mirrors
/// `Scope::from_str`'s tag handling). Everything else — numerics,
/// contextual pointers (THIS/PREV/ROOT/FROM), game variables,
/// `token:` literals — is `Unknown`. Callers treat `Unknown` as
/// "can't resolve" and keep the current safe behaviour (skip HOM004).
fn infer_var_scope_from_value_text(val: &str) -> Scope {
    let head = val.split(['.', ':']).next().unwrap_or("").trim();
    // Strip a `var:`/`temp_var:` value wrapper (`set_variable = { x = var:y }`
    // stores whatever `y` holds — which we can't see here).
    let head_upper = head.to_ascii_uppercase();
    if head_upper.starts_with("VAR:") || head_upper.starts_with("TEMP_VAR:") {
        return Scope::Unknown;
    }
    if crate::scanner::country_scanner::is_valid_tag(head) {
        Scope::Country
    } else {
        Scope::Unknown
    }
}

fn handle_array_assignment(
    ass: &ast::Assignment,
    source: &str,
    path: &str,
    arrays: &mut HashMap<String, Vec<Array>>,
    is_temp: bool,
    stack: &ScopeStack,
    variables: &HashMap<String, Vec<Variable>>,
) {
    match &ass.value.value {
        ast::Value::String(name_span) => {
            let name = name_span.resolve(source).to_string();
            add_array(
                arrays,
                name,
                path,
                &ass.value.range,
                is_temp,
                Scope::Unknown,
            );
        }
        ast::Value::Block(inner) => {
            // `value = <expr>` is the element appended in the long form.
            let value_text: Option<&str> = inner.iter().find_map(|entry| match entry {
                ast::Entry::Assignment(inner_ass)
                    if inner_ass.key_text(source).eq_ignore_ascii_case("value") =>
                {
                    inner_ass.value.value.as_str(source)
                }
                _ => None,
            });
            let element_scope = value_text
                .map(|v| infer_array_element_scope(v, stack, variables))
                .unwrap_or(Scope::Unknown);
            let mut found = false;
            for entry in inner {
                if let ast::Entry::Assignment(inner_ass) = entry {
                    let key = inner_ass.key_text(source);
                    if key == "array" {
                        if let Some(name) = inner_ass.value.value.as_str(source) {
                            add_array(
                                arrays,
                                name.to_string(),
                                path,
                                &inner_ass.value.range,
                                is_temp,
                                element_scope,
                            );
                            found = true;
                        }
                    }
                }
            }
            // Shorthand form: add_to_array = { my_array = value } or { array_name = 5 }
            if !found && inner.len() == 1 {
                if let ast::Entry::Assignment(inner_ass) = &inner[0] {
                    let arr_name = inner_ass.key_text(source).to_string();
                    // Guard: ignore when the sole key is "array" but value wasn't a string (e.g. array = { complex })
                    // In that case we already tried and failed; don't treat "array" as name.
                    if !arr_name.eq_ignore_ascii_case("array") {
                        let element_scope = inner_ass
                            .value
                            .value
                            .as_str(source)
                            .map(|v| infer_array_element_scope(v, stack, variables))
                            .unwrap_or(Scope::Unknown);
                        add_array(
                            arrays,
                            arr_name,
                            path,
                            &inner_ass.key_range,
                            is_temp,
                            element_scope,
                        );
                    }
                }
            }
            // Also handle short-hand with two entries? e.g. add_to_array = { array = X value = Y } already handled above.
            // If block has `array = X` found, we already added. Nothing else.
        }
        _ => {}
    }
}

/// Infer the scope of an array element from the `add_to_array` value text.
///
/// Only certain forms resolve (false negatives over false positives):
/// `THIS` (the frame's runtime scope — but only when that frame is a concrete
/// runtime scope, never a polymorphic scripted-effect body), `ROOT`, `PREV` /
/// `PREVPREV`…, `FROM`, a bare 3-letter country tag, and `var:` wrapper names
/// whose inferred scope is known. Numbers, chains (`THIS.controller`),
/// event targets and plain names stay `Unknown`.
fn infer_array_element_scope(
    value_text: &str,
    stack: &ScopeStack,
    variables: &HashMap<String, Vec<Variable>>,
) -> Scope {
    let text = value_text.trim();
    if text.is_empty() {
        return Scope::Unknown;
    }
    let upper = text.to_ascii_uppercase();
    match upper.as_str() {
        "THIS" => return concrete_runtime_scope(stack.current()),
        "ROOT" => return concrete_runtime_scope(stack.resolve_pointer("ROOT")),
        "FROM" => return Scope::Country,
        _ => {}
    }
    if let Some(scope) = stack.resolve_meta_scope(text) {
        // PREV / PREVPREV / … (THIS and ROOT already handled above).
        return concrete_runtime_scope(scope);
    }
    if let Some(var_name) = crate::data::hoi4_data::strip_var_prefix(text) {
        if !var_name.is_empty() {
            let defs = variables
                .get(var_name)
                .or_else(|| variables.get(&var_name.to_ascii_lowercase()));
            if let Some(scope) = defs.and_then(|d| {
                d.iter()
                    .find(|v| v.scope != Scope::Unknown)
                    .map(|v| v.scope)
            }) {
                return concrete_runtime_scope(scope);
            }
        }
        return Scope::Unknown;
    }
    if crate::scanner::country_scanner::is_valid_tag(text) {
        return Scope::Country;
    }
    Scope::Unknown
}

/// The concrete runtime scope `scope` stands for when it is a value-bearing
/// object type. Polymorphic frames (`ScriptedEffect`/`ScriptedTrigger`), file
/// markers that are not runtime scopes (`Global`, `OnActions`, bags) and
/// non-object scopes (`Combatant`, `Ace`, …) resolve `Unknown`.
fn concrete_runtime_scope(scope: Scope) -> Scope {
    match scope {
        Scope::Country | Scope::State | Scope::Unit | Scope::Character => scope,
        Scope::Idea
        | Scope::HiddenIdeaCategory
        | Scope::NationalFocus
        | Scope::FocusTree
        | Scope::Technologies => Scope::Country,
        _ => Scope::Unknown,
    }
}

fn handle_event_target_assignment(
    ass: &ast::Assignment,
    source: &str,
    path: &str,
    event_targets: &mut HashMap<String, Vec<EventTarget>>,
) {
    if let Some(name) = ass.value.value.as_str(source) {
        let is_global = ass.key_text(source) == "save_global_event_target_as";
        add_event_target(
            event_targets,
            name.to_string(),
            path,
            &ass.value.range,
            is_global,
        );
    }
}

fn add_variable(
    variables: &mut HashMap<String, Vec<Variable>>,
    name: String,
    path: &str,
    range: &ast::Range,
    scope: Scope,
) {
    let entry = Variable {
        name: name.clone(),
        path: std::sync::Arc::from(path),
        range: range.clone(),
        scope,
    };
    variables.entry(name).or_default().push(entry);
}

fn add_array(
    arrays: &mut HashMap<String, Vec<Array>>,
    name: String,
    path: &str,
    range: &ast::Range,
    is_temp: bool,
    element_scope: Scope,
) {
    let entry = Array {
        name: name.clone(),
        path: std::sync::Arc::from(path),
        range: range.clone(),
        is_temp,
        element_scope,
    };
    arrays.entry(name).or_default().push(entry);
}

fn add_event_target(
    event_targets: &mut HashMap<String, Vec<EventTarget>>,
    name: String,
    path: &str,
    range: &ast::Range,
    is_global: bool,
) {
    let entry = EventTarget {
        name: name.clone(),
        path: std::sync::Arc::from(path),
        range: range.clone(),
        is_global,
        scope: Scope::Unknown,
    };
    event_targets.entry(name).or_default().push(entry);
}

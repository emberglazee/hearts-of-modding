use crate::data::operation_schema::{self, OperationFieldKind};
use crate::parser::ast;
use crate::rules::{ValidationContext, ValidationRule};
use crate::validation::advanced_validation::{
    INVALID_OPERATION_VALUE, OPERATION_MISSING_REQUIRED_FIELD, UNKNOWN_OPERATION_KEY,
    UNKNOWN_OPERATION_PHASE, UNKNOWN_OPERATION_TOKEN,
};
use tower_lsp_server::ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString};

/// Validates operation definitions in `common/operations/*.txt`.
///
/// Implemented as a file-level `check_block` rule: operation blocks are
/// top-level assignments with arbitrary ids, so there is no enclosing keyword
/// to hang a per-assignment rule on. Covers unknown keys, missing required
/// keys, value shape/type/range mistakes, and phase/token references against
/// the `common/operation_phases` / `common/operation_tokens` registries.
pub(crate) struct OperationDefinitionRule;

impl ValidationRule for OperationDefinitionRule {
    fn check_block(
        &self,
        entries: &[ast::Entry],
        ctx: &ValidationContext,
        diags: &mut Vec<Diagnostic>,
    ) {
        if !operation_schema::is_operations_uri(ctx.uri) {
            return;
        }
        for entry in entries {
            let ast::Entry::Assignment(ass) = entry else {
                continue;
            };
            let inner = match &ass.value.value {
                ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => inner,
                _ => continue,
            };
            validate_operation(ass, inner, ctx, diags);
        }
    }
}

fn validate_operation(
    operation: &ast::Assignment,
    entries: &[ast::Entry],
    ctx: &ValidationContext,
    diags: &mut Vec<Diagnostic>,
) {
    let source = ctx.source;
    let operation_name = operation.key_text(source);

    for entry in entries {
        let ast::Entry::Assignment(child) = entry else {
            continue;
        };
        let key = child.key_text(source);
        let Some(kind) = operation_schema::operation_key(key) else {
            operation_diag(
                ctx,
                diags,
                &child.key_range,
                UNKNOWN_OPERATION_KEY,
                format!(
                    "Unknown operation key '{}' in operation '{}'.",
                    key, operation_name
                ),
            );
            continue;
        };
        validate_value(child, key, kind, ctx, diags);
    }

    for required in operation_schema::REQUIRED_OPERATION_KEYS {
        let present = entries.iter().any(|entry| {
            matches!(
                entry,
                ast::Entry::Assignment(ass)
                    if ass.key_text(source).eq_ignore_ascii_case(required)
            )
        });
        if !present {
            operation_diag(
                ctx,
                diags,
                &operation.key_range,
                OPERATION_MISSING_REQUIRED_FIELD,
                format!(
                    "Operation '{}' is missing required key '{}'.",
                    operation_name, required
                ),
            );
        }
    }
}

fn validate_value(
    ass: &ast::Assignment,
    key: &str,
    kind: OperationFieldKind,
    ctx: &ValidationContext,
    diags: &mut Vec<Diagnostic>,
) {
    let source = ctx.source;
    let is_block = matches!(
        &ass.value.value,
        ast::Value::Block(_) | ast::Value::TaggedBlock(..)
    );
    match kind {
        OperationFieldKind::Int | OperationFieldKind::Float => {
            if is_block || !is_numeric_value(&ass.value.value, source) {
                operation_diag(
                    ctx,
                    diags,
                    &ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!("Operation key '{}' expects a number.", key),
                );
                return;
            }
            if let Some((min, max)) = operation_schema::numeric_bounds(key)
                && let Some(n) = numeric_literal(&ass.value.value, source)
                && (n < min || n > max)
            {
                operation_diag(
                    ctx,
                    diags,
                    &ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!(
                        "Operation key '{}' value {} is outside the valid range {}..={}.",
                        key, n, min, max
                    ),
                );
            }
        }
        OperationFieldKind::Bool => {
            if is_block || !is_boolean_value(&ass.value.value, source) {
                operation_diag(
                    ctx,
                    diags,
                    &ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!("Operation key '{}' expects yes or no.", key),
                );
            }
        }
        OperationFieldKind::Enum(values) => {
            let valid = !is_block
                && ass.value.value.as_str(source).is_some_and(|value| {
                    values
                        .iter()
                        .any(|allowed| allowed.eq_ignore_ascii_case(value))
                });
            if !valid {
                operation_diag(
                    ctx,
                    diags,
                    &ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!(
                        "Operation key '{}' expects one of: {}.",
                        key,
                        values.join(", ")
                    ),
                );
            }
        }
        OperationFieldKind::Sprite | OperationFieldKind::Loc => {}
        OperationFieldKind::Block => {
            if !is_block {
                operation_diag(
                    ctx,
                    diags,
                    &ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!("Operation key '{}' expects a block.", key),
                );
            }
        }
        OperationFieldKind::PhasesBlock => {
            if !is_block {
                operation_diag(
                    ctx,
                    diags,
                    &ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!("Operation key '{}' expects a block.", key),
                );
                return;
            }
            validate_phases(ass, ctx, diags);
        }
        OperationFieldKind::TokenList => {
            if !is_block {
                operation_diag(
                    ctx,
                    diags,
                    &ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!("Operation key '{}' expects a block.", key),
                );
                return;
            }
            validate_token_list(ass, ctx, diags);
        }
    }
}

fn validate_phases(ass: &ast::Assignment, ctx: &ValidationContext, diags: &mut Vec<Diagnostic>) {
    let source = ctx.source;
    let entries = match &ass.value.value {
        ast::Value::Block(entries) | ast::Value::TaggedBlock(_, entries, _) => entries,
        _ => return,
    };
    let phases_scanned = !ctx.operation_phases.is_empty();

    for entry in entries {
        let ast::Entry::Assignment(phase_ass) = entry else {
            continue;
        };
        let phase_name = phase_ass.key_text(source);
        if phases_scanned && !contains_phase(ctx, phase_name) {
            operation_diag(
                ctx,
                diags,
                &phase_ass.key_range,
                UNKNOWN_OPERATION_PHASE,
                format!(
                    "Unknown operation phase '{}'. Define it in common/operation_phases/*.txt.",
                    phase_name
                ),
            );
        }

        let phase_entries = match &phase_ass.value.value {
            ast::Value::Block(entries) | ast::Value::TaggedBlock(_, entries, _) => entries,
            _ => {
                operation_diag(
                    ctx,
                    diags,
                    &phase_ass.value.range,
                    INVALID_OPERATION_VALUE,
                    format!(
                        "Operation phase '{}' expects a block with `base` and/or `modifier`.",
                        phase_name
                    ),
                );
                continue;
            }
        };

        for phase_entry in phase_entries {
            let ast::Entry::Assignment(pe) = phase_entry else {
                continue;
            };
            let key = pe.key_text(source);
            match operation_schema::phase_entry_key(key) {
                None => operation_diag(
                    ctx,
                    diags,
                    &pe.key_range,
                    UNKNOWN_OPERATION_KEY,
                    format!(
                        "Unknown key '{}' in operation phase '{}'. Expected base or modifier.",
                        key, phase_name
                    ),
                ),
                Some(OperationFieldKind::Block) => {
                    if !matches!(
                        &pe.value.value,
                        ast::Value::Block(_) | ast::Value::TaggedBlock(..)
                    ) {
                        operation_diag(
                            ctx,
                            diags,
                            &pe.value.range,
                            INVALID_OPERATION_VALUE,
                            format!("Operation phase key '{}' expects a block.", key),
                        );
                    }
                }
                Some(_) => {
                    if !is_numeric_value(&pe.value.value, source) {
                        operation_diag(
                            ctx,
                            diags,
                            &pe.value.range,
                            INVALID_OPERATION_VALUE,
                            format!("Operation phase key '{}' expects a number.", key),
                        );
                    }
                }
            }
        }
    }
}

fn validate_token_list(
    ass: &ast::Assignment,
    ctx: &ValidationContext,
    diags: &mut Vec<Diagnostic>,
) {
    let source = ctx.source;
    let entries = match &ass.value.value {
        ast::Value::Block(entries) | ast::Value::TaggedBlock(_, entries, _) => entries,
        _ => return,
    };
    if ctx.operation_tokens.is_empty() {
        return;
    }

    for entry in entries {
        match entry {
            ast::Entry::Value(node) => {
                if let Some(name) = node.value.as_str(source)
                    && !contains_token(ctx, name)
                {
                    operation_diag(
                        ctx,
                        diags,
                        &node.range,
                        UNKNOWN_OPERATION_TOKEN,
                        format!(
                            "Unknown operation token '{}'. Define it in common/operation_tokens/*.txt.",
                            name
                        ),
                    );
                }
            }
            ast::Entry::Assignment(inner) => {
                let name = inner.key_text(source);
                if !contains_token(ctx, name) {
                    operation_diag(
                        ctx,
                        diags,
                        &inner.key_range,
                        UNKNOWN_OPERATION_TOKEN,
                        format!(
                            "Unknown operation token '{}'. Define it in common/operation_tokens/*.txt.",
                            name
                        ),
                    );
                }
            }
            ast::Entry::Comment(..) => {}
        }
    }
}

fn contains_phase(ctx: &ValidationContext, name: &str) -> bool {
    ctx.operation_phases.contains_key(name)
        || ctx
            .operation_phases
            .iter()
            .any(|entry| entry.key().eq_ignore_ascii_case(name))
}

fn contains_token(ctx: &ValidationContext, name: &str) -> bool {
    ctx.operation_tokens.contains_key(name)
        || ctx
            .operation_tokens
            .iter()
            .any(|entry| entry.key().eq_ignore_ascii_case(name))
}

fn is_boolean_value(value: &ast::Value, source: &str) -> bool {
    match value {
        ast::Value::Boolean(_) => true,
        ast::Value::String(span) => {
            let text = span.resolve(source);
            text.eq_ignore_ascii_case("yes") || text.eq_ignore_ascii_case("no")
        }
        _ => false,
    }
}

fn is_numeric_value(value: &ast::Value, source: &str) -> bool {
    match value {
        ast::Value::Number(_) => true,
        ast::Value::String(span) => {
            let text = span.resolve(source);
            text.parse::<f64>().is_ok() || text.starts_with("var:") || text.contains('@')
        }
        _ => false,
    }
}

fn numeric_literal(value: &ast::Value, source: &str) -> Option<f64> {
    match value {
        ast::Value::Number(n) => Some(*n),
        ast::Value::String(span) => span.resolve(source).parse::<f64>().ok(),
        _ => None,
    }
}

fn operation_diag(
    ctx: &ValidationContext,
    diags: &mut Vec<Diagnostic>,
    range: &ast::Range,
    code: &str,
    message: String,
) {
    diags.push(Diagnostic {
        range: ctx.range(range),
        severity: Some(DiagnosticSeverity::WARNING),
        message,
        code: Some(NumberOrString::String(code.to_string())),
        source: Some("Hearts of Modding".to_string()),
        ..Default::default()
    });
}

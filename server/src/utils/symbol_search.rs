use crate::parser::ast;
use crate::scope::scope;
use crate::utils::lsp_convert::is_pos_in_range;
use tower_lsp_server::ls_types::Position;

pub fn find_identifier_at(
    script: &ast::Script,
    pos: Position,
    scope_stack: &mut scope::ScopeStack,
    sctx: &scope::ScopeCtx,
) -> Option<(
    String,
    Vec<scope::Scope>,
    Option<ast::Value>,
    Option<String>,
)> {
    // Client position is UTF-16; the AST ranges are byte columns. Convert once
    // here so `is_pos_in_range`/slicing match on multi-byte lines too.
    let pos = crate::utils::lsp_convert::to_byte_position(&script.source, pos);
    for entry in &script.entries {
        if let Some(res) = find_in_entry(entry, pos, scope_stack, sctx, None, None, &script.source)
        {
            return Some(res);
        }
    }
    None
}

/// Rewrite `context_key` to the param-container anchor when the anchor's
/// parameter table documents the identifier but the immediate parent does
/// not (e.g. `doctrine` inside `technology_folders > land_doctrine_folder`).
/// Direct-parent parameters keep their own context — the rewrite only fills
/// the gap the parent can't explain.
fn rewrite_to_anchor(id: &mut str, context_key: &mut Option<String>, anchor: Option<&str>) {
    let Some(anchor) = anchor else { return };
    if context_key.as_deref() == Some(anchor) {
        return;
    }
    let claimed = crate::data::hoi4_data::lookup_parameter_with_anchor(
        context_key.as_deref(),
        Some(anchor),
        id,
    )
    .is_some_and(|(owner, _)| owner == anchor);
    if claimed {
        *context_key = Some(anchor.to_string());
    }
}

pub fn find_in_entry(
    entry: &ast::Entry,
    pos: Position,
    scope_stack: &mut scope::ScopeStack,
    sctx: &scope::ScopeCtx,
    context_key: Option<String>,
    param_anchor: Option<&str>,
    source: &str,
) -> Option<(
    String,
    Vec<scope::Scope>,
    Option<ast::Value>,
    Option<String>,
)> {
    match entry {
        ast::Entry::Assignment(ass) => {
            if is_pos_in_range(pos, &ass.key_range) {
                let mut id = ass.key_text(source).to_string();
                let mut ck = context_key;
                rewrite_to_anchor(&mut id, &mut ck, param_anchor);
                return Some((
                    id,
                    scope_stack
                        .nodes()
                        .iter()
                        .filter(|n| !n.is_transparent)
                        .map(|n| n.scope_type)
                        .collect(),
                    Some(ass.value.value.clone()),
                    ck,
                ));
            }

            let mut pushed_scope: Option<scope::Scope> = None;
            if let ast::Value::Block(_) | ast::Value::TaggedBlock(_, _, _) = &ass.value.value {
                let key_text = ass.key_text(source);
                // Unified resolution — the SAME path the validation walker
                // uses (file-type initial scope + full ScopeCtx maps), so
                // hover never diverges from HOM004 scope inference.
                let (mut s, is_transparent) = match &ass.value.value {
                    ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                        scope_stack.resolve_block_entry_scope(key_text, inner, source, sctx)
                    }
                    _ => scope_stack.resolve_entry_scope(key_text, sctx),
                };
                // Idea promotion (mirrors rules::visitor::walk_entries)
                if s == scope::Scope::Unknown {
                    let nodes = scope_stack.nodes();
                    if nodes.iter().any(|n| n.scope_type == scope::Scope::Idea)
                        && (nodes.len() == 2 || nodes.len() == 3)
                        && !crate::rules::visitor::is_idea_structure_key(key_text)
                    {
                        s = scope::Scope::Idea;
                    }
                }
                if s != scope::Scope::Unknown || key_text.contains(':') || key_text.contains('.') {
                    scope_stack.push_with(s, is_transparent);
                    pushed_scope = Some(s);
                }
            }

            // Anchor threading mirrors the semantic-token walker: a
            // documented param-container anchors itself; direct children of
            // the current anchor keep it; deeper blocks consume it.
            let child_anchor = if crate::data::hoi4_data::is_param_container(ass.key_text(source)) {
                Some(ass.key_text(source) as &str)
            } else if param_anchor.is_some() && context_key.as_deref() == param_anchor {
                param_anchor
            } else {
                None
            };

            // Mirror the validation walker's block context before descending:
            // keys inside `random_list`/`random_events` are weights, not state
            // ids, and `FROM` inside a `state_target` decision is the target
            // state. Without this every hover/goto/reference on a weight key
            // resolved as State and FROM resolved as the country.
            let child_sctx = match &ass.value.value {
                ast::Value::Block(inner) | ast::Value::TaggedBlock(_, inner, _) => {
                    let (in_random_list, state_targeted) = scope::child_flags(
                        ass.key_text(source),
                        inner,
                        source,
                        sctx.state_targeted,
                    );
                    sctx.with_flags(in_random_list, state_targeted)
                        .with_parent_key(ass.key_text(source))
                }
                _ => *sctx,
            };

            let mut res = find_in_value(
                &ass.value,
                pos,
                scope_stack,
                &child_sctx,
                Some(ass.key_text(source).to_string()),
                child_anchor,
                source,
            );

            if let Some((ref mut id, _, ref mut val_opt, ref mut ck)) = res {
                if let ast::Value::Number(_) | ast::Value::Boolean(_) = &ass.value.value {
                    *id = ass.key_text(source).to_string();
                    *val_opt = Some(ass.value.value.clone());
                    // Re-run the anchor rewrite AFTER the key-text swap so
                    // hovering `doctrine = yes` on the `yes` also reports the
                    // container parameter context.
                    rewrite_to_anchor(id, ck, child_anchor);
                }
            }

            if pushed_scope.is_some() {
                scope_stack.pop();
            }
            res
        }
        ast::Entry::Value(val) => find_in_value(
            val,
            pos,
            scope_stack,
            sctx,
            context_key,
            param_anchor,
            source,
        ),
        _ => None,
    }
}

pub fn find_in_value(
    val: &ast::NodeedValue,
    pos: Position,
    scope_stack: &mut scope::ScopeStack,
    sctx: &scope::ScopeCtx,
    context_key: Option<String>,
    param_anchor: Option<&str>,
    source: &str,
) -> Option<(
    String,
    Vec<scope::Scope>,
    Option<ast::Value>,
    Option<String>,
)> {
    match &val.value {
        ast::Value::String(span) => {
            let s = span.resolve(source);
            if is_pos_in_range(pos, &val.range) {
                if pos.line == val.range.start_line {
                    let char_offset = pos.character.saturating_sub(val.range.start_col);
                    let is_quoted = val.range.end_col - val.range.start_col > s.len() as u32;
                    let adj_offset = if is_quoted {
                        char_offset.saturating_sub(1)
                    } else {
                        char_offset
                    } as usize;

                    let mut start_search = 0;
                    while let Some(open) = s[start_search..].find('[') {
                        let abs_open = start_search + open;
                        if let Some(close) = s[abs_open..].find(']') {
                            let abs_close = abs_open + close;
                            if adj_offset > abs_open && adj_offset <= abs_close {
                                let inner = &s[abs_open + 1..abs_close];
                                let mut current_part_start = 0;
                                for part in inner.split('.') {
                                    let part_abs_start = abs_open + 1 + current_part_start;
                                    let part_abs_end = part_abs_start + part.len();
                                    if adj_offset >= part_abs_start && adj_offset < part_abs_end {
                                        return Some((
                                            part.to_string(),
                                            scope_stack
                                                .nodes()
                                                .iter()
                                                .filter(|n| !n.is_transparent)
                                                .map(|n| n.scope_type)
                                                .collect(),
                                            None,
                                            context_key,
                                        ));
                                    }
                                    current_part_start += part.len() + 1;
                                }
                                return Some((
                                    inner.to_string(),
                                    scope_stack
                                        .nodes()
                                        .iter()
                                        .filter(|n| !n.is_transparent)
                                        .map(|n| n.scope_type)
                                        .collect(),
                                    None,
                                    context_key,
                                ));
                            }
                            start_search = abs_close + 1;
                        } else {
                            break;
                        }
                    }
                }
                return Some((
                    s.to_string(),
                    scope_stack
                        .nodes()
                        .iter()
                        .filter(|n| !n.is_transparent)
                        .map(|n| n.scope_type)
                        .collect(),
                    None,
                    context_key,
                ));
            }
            None
        }
        ast::Value::Number(n) => {
            if is_pos_in_range(pos, &val.range) {
                return Some((
                    n.to_string(),
                    scope_stack
                        .nodes()
                        .iter()
                        .filter(|n| !n.is_transparent)
                        .map(|n| n.scope_type)
                        .collect(),
                    Some(ast::Value::Number(*n)),
                    context_key,
                ));
            }
            None
        }
        ast::Value::Boolean(b) => {
            if is_pos_in_range(pos, &val.range) {
                return Some((
                    (if *b { "yes" } else { "no" }).to_string(),
                    scope_stack
                        .nodes()
                        .iter()
                        .filter(|n| !n.is_transparent)
                        .map(|n| n.scope_type)
                        .collect(),
                    Some(ast::Value::Boolean(*b)),
                    context_key,
                ));
            }
            None
        }
        ast::Value::Block(entries) => {
            for entry in entries {
                if let Some(res) = find_in_entry(
                    entry,
                    pos,
                    scope_stack,
                    sctx,
                    context_key.clone(),
                    param_anchor,
                    source,
                ) {
                    return Some(res);
                }
            }
            None
        }
        ast::Value::TaggedBlock(_, entries, _) => {
            for entry in entries {
                if let Some(res) = find_in_entry(
                    entry,
                    pos,
                    scope_stack,
                    sctx,
                    context_key.clone(),
                    param_anchor,
                    source,
                ) {
                    return Some(res);
                }
            }
            None
        }
        ast::Value::QuotedString(s) => {
            if is_pos_in_range(pos, &val.range) {
                return Some((
                    s.clone(),
                    scope_stack
                        .nodes()
                        .iter()
                        .filter(|n| !n.is_transparent)
                        .map(|n| n.scope_type)
                        .collect(),
                    None,
                    context_key,
                ));
            }
            None
        }
    }
}

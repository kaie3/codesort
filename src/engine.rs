mod collections;
mod graph;

use collections::collections;
use std::path::Path;
use tree_sitter::{Node, Parser};

fn nodes(n: Node<'_>) -> Vec<Node<'_>> {
    n.named_children(&mut n.walk()).collect()
}
fn slice<'a>(n: Node<'_>, s: &'a str) -> &'a str {
    &s[n.byte_range()]
}

fn python_fn(n: Node<'_>) -> bool {
    n.kind() == "function_definition"
        && n.child_by_field_name("return_type").is_none()
        && n.child_by_field_name("parameters").is_some_and(|p| {
            nodes(p).iter().all(|p| {
                matches!(
                    p.kind(),
                    "identifier" | "positional_separator" | "keyword_separator"
                )
            })
        })
}

fn standard_comment(n: Node<'_>) -> bool {
    matches!(n.kind(), "comment" | "line_comment" | "block_comment")
}

fn plain_python_class(n: Node<'_>) -> bool {
    n.kind() == "class_definition"
        && n.child_by_field_name("superclasses").is_none()
        && n.child_by_field_name("type_parameters").is_none()
        && n.child_by_field_name("body").is_some_and(|b| {
            nodes(b)
                .iter()
                .all(|&c| python_fn(c) || standard_comment(c) || c.kind() == "pass_statement")
        })
}

fn simple_ts_method(n: Node<'_>, s: &str) -> bool {
    n.kind() == "method_definition"
        && n.child_by_field_name("name")
            .is_some_and(|a| a.kind() == "property_identifier" && slice(a, s) != "constructor")
        && !nodes(n).iter().any(|a| a.kind() == "decorator")
        && !n.child_by_field_name("parameters").is_some_and(|params| {
            nodes(params)
                .into_iter()
                .any(|param| nodes(param).iter().any(|c| c.kind() == "decorator"))
        })
        && !slice(n, s)
            .split('(')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .any(|w| matches!(w, "get" | "set" | "static"))
}

fn declaration<'a>(n: Node<'_>, s: &'a str, lang: &str) -> Option<&'a str> {
    let k = n.kind();
    if matches!(lang, "ts" | "tsx")
        && k == "export_statement"
        && !slice(n, s).trim_start().starts_with("export default")
    {
        return n
            .child_by_field_name("declaration")
            .and_then(|inner| declaration(inner, s, lang));
    }
    let eligible = match lang {
        "py" => python_fn(n) || plain_python_class(n),
        "rs" => matches!(
            k,
            "function_item" | "struct_item" | "type_item" | "trait_item"
        ),
        _ => {
            matches!(
                k,
                "function_declaration" | "interface_declaration" | "type_alias_declaration"
            ) || simple_ts_method(n, s)
        }
    };
    if !eligible
        || nodes(n)
            .iter()
            .any(|a| matches!(a.kind(), "attribute_item" | "decorator"))
    {
        return None;
    }
    let name = n.child_by_field_name("name")?;
    (!name.is_missing()).then(|| slice(name, s))
}

fn overload_signature(n: Node<'_>) -> bool {
    matches!(
        n.kind(),
        "function_signature" | "method_signature" | "abstract_method_signature"
    ) || n.kind() == "export_statement" && nodes(n).into_iter().any(overload_signature)
}

fn declarations(root: Node<'_>, src: &str, lang: &str, edits: &mut Vec<(usize, usize, String)>) {
    let ns = nodes(root);
    // Only physical standalone declarations; do not detach a preceding comment or attribute.
    let mut i = 0;
    while i < ns.len() {
        let mut j = i;
        let mut names = Vec::new();
        while j < ns.len() {
            let n = ns[j];
            let lead = src[..n.start_byte()].rsplit('\n').next().unwrap_or("");
            let tail = src[n.end_byte()..].split('\n').next().unwrap_or("");
            if !lead.trim().is_empty() || !tail.trim().is_empty() {
                break;
            }
            if j > 0 && (overload_signature(ns[j - 1]) || ns[j - 1].kind() == "decorator") {
                break;
            }
            if j > 0
                && matches!(
                    ns[j - 1].kind(),
                    "comment"
                        | "line_comment"
                        | "block_comment"
                        | "attribute_item"
                        | "inner_attribute_item"
                        | "function_signature"
                        | "method_signature"
                        | "abstract_method_signature"
                )
            {
                break;
            }
            let Some(name) = declaration(n, src, lang) else {
                break;
            };
            names.push(name);
            j += 1;
        }
        if j - i > 1 {
            let group = &ns[i..j];
            let Some(permutation) = graph::order(group, &names, src, lang) else {
                i = j;
                continue;
            };
            if permutation.iter().copied().ne(0..group.len()) {
                let mut replacement = String::new();
                for (slot, index) in permutation.into_iter().enumerate() {
                    if slot > 0 {
                        replacement
                            .push_str(&src[group[slot - 1].end_byte()..group[slot].start_byte()]);
                    }
                    replacement.push_str(slice(group[index], src));
                }
                edits.push((
                    group[0].start_byte(),
                    group.last().unwrap().end_byte(),
                    replacement,
                ));
            }
        }
        i = j.max(i + 1);
    }
}

fn attributed_impl(item: Node<'_>) -> bool {
    if item.child_by_field_name("body").is_some_and(|body| {
        nodes(body)
            .iter()
            .any(|c| c.kind() == "inner_attribute_item")
    }) {
        return true;
    }
    let mut previous = item.prev_named_sibling();
    while let Some(node) = previous {
        if !standard_comment(node) {
            return node.kind() == "attribute_item";
        }
        previous = node.prev_named_sibling();
    }
    false
}

fn apply(mut out: String, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|e| e.0);

    for (a, b, s) in edits.into_iter().rev() {
        out.replace_range(a..b, &s);
    }
    out
}

pub fn transform(
    path: &Path,
    input: &str,
    sequences: bool,
) -> Result<(String, Vec<String>), String> {
    let ext = path.extension().and_then(|a| a.to_str()).unwrap_or("");
    let lang = match ext {
        "mts" | "cts" => "ts",
        "pyi" => "py",
        e => e,
    };
    let grammar = match lang {
        "py" => tree_sitter_python::LANGUAGE,
        "rs" => tree_sitter_rust::LANGUAGE,
        "ts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX,
        _ => return Err("unsupported extension".into()),
    };
    let mut p = Parser::new();
    p.set_language(&grammar.into()).map_err(|e| e.to_string())?;
    let mut t = p.parse(input, None).ok_or("failed to parse input")?;
    if t.root_node().has_error() {
        return Err("input contains syntax errors".into());
    }
    let mut warnings = Vec::new();
    let mut edits = Vec::new();
    collections(
        t.root_node(),
        input,
        lang,
        sequences,
        &mut edits,
        &mut warnings,
    );
    let mut mid = input.to_owned();
    if !edits.is_empty() {
        mid = apply(mid, std::mem::take(&mut edits));
        t = p.parse(&mid, None).ok_or("failed to reparse collections")?;
        if t.root_node().has_error() {
            return Err("collection edits produce syntax errors".into());
        }
    }
    declarations(t.root_node(), &mid, lang, &mut edits);
    let outer_changed = !edits.is_empty();
    if outer_changed {
        mid = apply(mid, std::mem::take(&mut edits));
        t = p
            .parse(&mid, None)
            .ok_or("failed to reparse declarations")?;
        if t.root_node().has_error() {
            return Err("declaration edits produce syntax errors".into());
        }
    }
    for item in nodes(t.root_node()) {
        let is_class = match lang {
            "rs" => item.kind() == "impl_item" && !attributed_impl(item),
            "py" => plain_python_class(item),
            _ => {
                item.kind() == "class_declaration"
                    && !nodes(item).iter().any(|n| n.kind() == "decorator")
            }
        };
        if is_class {
            if let Some(body) = item.child_by_field_name("body") {
                declarations(body, &mid, lang, &mut edits);
            }
        }
    }
    if outer_changed || !edits.is_empty() {
        warnings.push("declaration order relies on static references; review reflection and dynamic dependencies".into());
    }
    if edits.is_empty() {
        return Ok((mid, warnings));
    }
    let out = apply(mid, edits);
    if p.parse(&out, None)
        .ok_or("failed to reparse output")?
        .root_node()
        .has_error()
    {
        return Err("edits produce syntax errors".into());
    }
    Ok((out, warnings))
}

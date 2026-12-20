use crate::language::Language;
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

fn declaration<'a>(n: Node<'_>, s: &'a str, lang: Language) -> Option<&'a str> {
    let n = if n.kind() == "export_statement" {
        if slice(n, s).trim_start().starts_with("export default") {
            return None;
        }
        n.child_by_field_name("declaration")?
    } else {
        n
    };
    let k = n.kind();
    let eligible = match lang {
        Language::Python => python_fn(n) || plain_python_class(n),
        Language::Rust => matches!(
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
    let signature = |n: Node<'_>| {
        matches!(
            n.kind(),
            "function_signature" | "method_signature" | "abstract_method_signature"
        )
    };
    signature(n) || n.kind() == "export_statement" && nodes(n).into_iter().any(signature)
}

fn indentation(src: &str, start: usize) -> &str {
    src[..start].rsplit('\n').next().unwrap_or("")
}

fn movable_comment(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let text = lower.trim();
    // Leave file headers, region markers and tool directives in place.
    !text.starts_with("#!")
        && !text.starts_with("//!")
        && !text.starts_with("/*!")
        && !text.starts_with("/// <reference")
        && ![
            "copyright",
            "license",
            "spdx",
            "coding:",
            "coding=",
            "encoding:",
            "@ts-",
            "@flow",
            "eslint",
            "prettier",
            "noqa",
            "pylint",
            "type:",
            "fmt:",
            "ruff:",
            "region",
            "rustfmt",
            "codesort:",
            "@file",
            "@module",
            "@package",
            "@preserve",
            "@jsx",
            "@vitest",
        ]
        .iter()
        .any(|s| text.contains(s))
}

// An attached block must occupy consecutive, equally indented lines.
// Any ambiguous comment or preceding attribute pins the declaration.
fn attached_start(ns: &[Node<'_>], i: usize, src: &str) -> Option<usize> {
    let node = ns[i];
    let indent = indentation(src, node.start_byte());
    if !indent.trim().is_empty() || !src[node.end_byte()..].split('\n').next()?.trim().is_empty() {
        return None;
    }
    let mut start = node.start_byte();
    for &prev in ns[..i].iter().rev() {
        if !standard_comment(prev) {
            if overload_signature(prev)
                || matches!(
                    prev.kind(),
                    "decorator" | "attribute_item" | "inner_attribute_item"
                )
            {
                return None;
            }
            break;
        }
        let text = slice(prev, src);
        let end = prev.start_byte() + text.trim_end_matches(['\r', '\n']).len();
        let gap = &src[end..start];
        if indentation(src, prev.start_byte()) != indent
            || !gap.trim().is_empty()
            || gap.bytes().filter(|&b| b == b'\n').count() != 1
            || !movable_comment(text)
        {
            return None;
        }
        start = prev.start_byte();
    }
    Some(start)
}

struct Declaration<'tree, 'src> {
    node: Node<'tree>,
    name: &'src str,
    start: usize,
}

fn sort_group(group: &[Declaration<'_, '_>], src: &str, lang: Language, edits: &mut Edits) {
    if group.len() < 2 {
        return;
    }
    let Some(order) = graph::order(group, src, lang) else {
        return;
    };
    if order.iter().copied().eq(0..group.len()) {
        return;
    }
    let start = group[0].start;
    let end = group.last().unwrap().node.end_byte();
    let mut replacement = String::with_capacity(end - start);
    for (slot, index) in order.into_iter().enumerate() {
        if slot > 0 {
            replacement.push_str(&src[group[slot - 1].node.end_byte()..group[slot].start]);
        }
        let item = &group[index];
        replacement.push_str(&src[item.start..item.node.end_byte()]);
    }
    edits.push((start, end, replacement));
}

fn declarations(root: Node<'_>, src: &str, lang: Language, edits: &mut Edits) {
    // Python places comments before the first method outside the block node.
    let mut ns = nodes(root);
    if lang == Language::Python && root.kind() == "block" {
        let mut leading =
            std::iter::successors(root.prev_named_sibling(), |n| n.prev_named_sibling())
                .take_while(|n| standard_comment(*n))
                .collect::<Vec<_>>();
        if !leading.is_empty() {
            leading.reverse();
            leading.append(&mut ns);
            ns = leading;
        }
    }
    let mut group = Vec::new();
    for (i, &node) in ns.iter().enumerate() {
        if standard_comment(node) {
            continue;
        }
        if let Some((name, start)) = declaration(node, src, lang)
            .and_then(|name| attached_start(&ns, i, src).map(|start| (name, start)))
        {
            group.push(Declaration { node, name, start });
        } else {
            sort_group(&group, src, lang, edits);
            group.clear();
        }
    }
    sort_group(&group, src, lang, edits);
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

type Edits = Vec<(usize, usize, String)>;

struct Document {
    source: String,
    parser: Parser,
    tree: tree_sitter::Tree,
}

impl Document {
    fn parse(lang: Language, input: &str) -> Result<Self, String> {
        let mut parser = Parser::new();
        parser
            .set_language(&lang.grammar())
            .map_err(|e| e.to_string())?;
        let tree = parser.parse(input, None).ok_or("failed to parse input")?;
        if tree.root_node().has_error() {
            return Err("input contains syntax errors".into());
        }
        Ok(Self {
            parser,
            tree,
            source: input.to_owned(),
        })
    }

    // Apply from the end so all byte offsets stay valid until the next parse.
    fn apply(&mut self, edits: &mut Edits, stage: &str, invalid: &str) -> Result<bool, String> {
        if edits.is_empty() {
            return Ok(false);
        }
        edits.sort_by_key(|e| e.0);
        for (a, b, text) in edits.drain(..).rev() {
            self.source.replace_range(a..b, &text);
        }
        self.tree = self
            .parser
            .parse(&self.source, None)
            .ok_or_else(|| format!("failed to reparse {stage}"))?;
        if self.tree.root_node().has_error() {
            return Err(invalid.into());
        }
        Ok(true)
    }
}

pub fn transform(
    path: &Path,
    input: &str,
    sequences: bool,
) -> Result<(String, Vec<String>), String> {
    let lang = Language::from_path(path).ok_or("unsupported extension")?;
    let mut doc = Document::parse(lang, input)?;
    let mut warnings = Vec::new();
    let mut edits = Vec::new();
    collections(
        doc.tree.root_node(),
        input,
        lang,
        sequences,
        &mut edits,
        &mut warnings,
    );
    doc.apply(
        &mut edits,
        "collections",
        "collection edits produce syntax errors",
    )?;

    declarations(doc.tree.root_node(), &doc.source, lang, &mut edits);
    let outer_changed = doc.apply(
        &mut edits,
        "declarations",
        "declaration edits produce syntax errors",
    )?;
    for item in nodes(doc.tree.root_node()) {
        let is_class = match lang {
            Language::Rust => item.kind() == "impl_item" && !attributed_impl(item),
            Language::Python => plain_python_class(item),
            _ => {
                item.kind() == "class_declaration"
                    && !nodes(item).iter().any(|n| n.kind() == "decorator")
            }
        };
        if is_class {
            if let Some(body) = item.child_by_field_name("body") {
                declarations(body, &doc.source, lang, &mut edits);
            }
        }
    }
    if outer_changed || !edits.is_empty() {
        warnings.push("declaration order relies on static references; review reflection and dynamic dependencies".into());
    }
    doc.apply(&mut edits, "output", "edits produce syntax errors")?;
    Ok((doc.source, warnings))
}

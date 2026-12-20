use super::Edits;
use super::{attributed_impl, nodes, slice};
use crate::language::Language;
use tree_sitter::Node;
fn natural(mut a: &str, mut b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    while !a.is_empty() && !b.is_empty() {
        let x = a.as_bytes()[0];
        let y = b.as_bytes()[0];
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let ia = a.bytes().take_while(u8::is_ascii_digit).count();
            let ib = b.bytes().take_while(u8::is_ascii_digit).count();
            let sa = a[..ia].trim_start_matches('0');
            let sb = b[..ib].trim_start_matches('0');
            let cmp = sa.len().cmp(&sb.len()).then(sa.cmp(sb));
            if cmp != Equal {
                return cmp;
            }
            a = &a[ia..];
            b = &b[ib..];
        } else {
            let xa = a.chars().next().unwrap();
            let yb = b.chars().next().unwrap();
            if xa != yb {
                return xa.cmp(&yb);
            }
            a = &a[xa.len_utf8()..];
            b = &b[yb.len_utf8()..];
        }
    }
    a.len().cmp(&b.len())
}

pub(super) fn collections(
    n: Node<'_>,
    src: &str,
    lang: Language,
    sequences: bool,
    edits: &mut Edits,
    warnings: &mut Vec<String>,
) {
    let mut pending = vec![n];
    while let Some(n) = pending.pop() {
        if lang == Language::Rust && n.kind() == "impl_item" && attributed_impl(n) {
            continue;
        }
        if !sort_collection(n, src, lang, sequences, edits, warnings) {
            pending.extend(nodes(n).into_iter().rev());
        }
    }
}

// A handled literal contains no nested candidates.
fn sort_collection(
    n: Node<'_>,
    src: &str,
    lang: Language,
    sequences: bool,
    edits: &mut Edits,
    warnings: &mut Vec<String>,
) -> bool {
    if matches!(
        (lang, n.kind()),
        (Language::Python, "dictionary") | (Language::TypeScript | Language::Tsx, "object")
    ) {
        warnings.push(format!(
            "line {}: preserves observable dict/object insertion order",
            n.start_position().row + 1
        ));
    }
    if lang == Language::Rust && n.kind() == "field_initializer_list" {
        let ns = nodes(n);
        let keys: Option<Vec<_>> = ns
            .iter()
            .map(|&f| {
                if f.kind() != "field_initializer"
                    || nodes(f).iter().any(|a| a.kind() == "attribute_item")
                {
                    return None;
                }
                let field = f.child_by_field_name("field")?;
                let value = f.child_by_field_name("value")?;
                (field.kind() == "field_identifier"
                    && matches!(
                        value.kind(),
                        "boolean_literal"
                            | "integer_literal"
                            | "float_literal"
                            | "char_literal"
                            | "string_literal"
                            | "raw_string_literal"
                    ))
                .then(|| slice(field, src))
            })
            .collect();
        if let Some(keys) = keys {
            if !ns.is_empty()
                && src[n.start_byte()..ns[0].start_byte()].trim() == "{"
                && matches!(
                    src[ns.last().unwrap().end_byte()..n.end_byte()]
                        .split_whitespace()
                        .collect::<String>()
                        .as_str(),
                    "}" | ",}"
                )
                && ns
                    .windows(2)
                    .all(|p| src[p[0].end_byte()..p[1].start_byte()].trim() == ",")
                && keys.iter().enumerate().all(|(j, k)| !keys[..j].contains(k))
            {
                let mut order: Vec<_> = (0..ns.len()).collect();
                order.sort_by_key(|&j| keys[j]);
                for (slot, index) in order.into_iter().enumerate() {
                    if slot != index {
                        edits.push((
                            ns[slot].start_byte(),
                            ns[slot].end_byte(),
                            slice(ns[index], src).into(),
                        ));
                    }
                }
                return true;
            }
        }
    }
    let handle = matches!((lang, n.kind()), (Language::Python, "set"))
        || sequences
            && matches!(
                (lang, n.kind()),
                (Language::Python, "list" | "tuple")
                    | (Language::Rust, "array_expression" | "tuple_expression")
                    | (Language::TypeScript | Language::Tsx, "array")
            );
    if handle {
        let ns = nodes(n);
        let punctuation_ok = ns.first().zip(ns.last()).is_some_and(|(first, last)| {
            let prefix = src[n.start_byte()..first.start_byte()].trim();
            let suffix = src[last.end_byte()..n.end_byte()].trim();
            matches!(prefix, "[" | "(" | "{")
                && matches!(suffix, "]" | ")" | "}" | ",]" | ",)" | ",}")
        });
        if punctuation_ok
            && ns.len() > 1
            && ns
                .windows(2)
                .all(|p| src[p[0].end_byte()..p[1].start_byte()].trim() == ",")
        {
            let keys: Vec<_> = ns.iter().map(|&node| slice(node, src)).collect();
            let nums: Option<Vec<_>> = ns
                .iter()
                .zip(&keys)
                .map(|(node, k)| {
                    if matches!(
                        node.kind(),
                        "integer" | "float" | "number" | "integer_literal" | "float_literal"
                    ) {
                        k.parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite() && (v.abs() <= 9_007_199_254_740_991.0))
                    } else {
                        None
                    }
                })
                .collect();
            let strings = ns.iter().zip(&keys).all(|(node, k)| {
                matches!(node.kind(), "string" | "string_literal")
                    && (k.starts_with('"') || k.starts_with('\''))
                    && !k.contains('\\')
                    && !nodes(*node)
                        .iter()
                        .any(|c| matches!(c.kind(), "interpolation" | "template_substitution"))
            });
            if nums.is_some() || strings {
                let mut sorted: Vec<_> = (0..ns.len()).collect();
                sorted.sort_by(|&i, &j| match &nums {
                    Some(a) => a[i].partial_cmp(&a[j]).unwrap(),
                    None => natural(
                        &keys[i][1..keys[i].len() - 1],
                        &keys[j][1..keys[j].len() - 1],
                    ),
                });
                if lang == Language::Python
                    && n.kind() == "set"
                    && sorted.iter().copied().ne(0..ns.len())
                {
                    warnings.push(format!(
                        "line {}: set iteration order may change",
                        n.start_position().row + 1
                    ));
                }
                for (slot, index) in sorted.into_iter().enumerate() {
                    if keys[slot] != keys[index] {
                        edits.push((
                            ns[slot].start_byte(),
                            ns[slot].end_byte(),
                            keys[index].into(),
                        ));
                    }
                }
                return true;
            }
        }
    }
    false
}

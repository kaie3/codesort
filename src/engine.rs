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

fn mentions(n: Node<'_>, s: &str, names: &[&str], edges: &mut [bool]) {
    if matches!(
        n.kind(),
        "identifier" | "type_identifier" | "property_identifier" | "field_identifier"
    ) {
        if let Some(i) = names.iter().position(|v| *v == slice(n, s)) {
            edges[i] = true;
        }
    } else {
        for c in nodes(n) {
            mentions(c, s, names, edges);
        }
    }
}

fn order(ns: &[Node<'_>], names: &[&str], src: &str) -> Vec<usize> {
    let n = ns.len();
    let mut g = vec![vec![false; n]; n];
    for (i, node) in ns.iter().enumerate() {
        for c in nodes(*node) {
            if Some(c) != node.child_by_field_name("name") {
                mentions(c, src, names, &mut g[i]);
            }
        }
        g[i][i] = false;
    }
    let mut sorted: Vec<_> = (0..n).collect();
    sorted.sort_by_key(|&i| names[i]);
    let mut unassigned = vec![true; n];
    let mut result = Vec::new();
    for seed in sorted.iter().copied() {
        if !unassigned[seed] {
            continue;
        }
        let mut set = vec![false; n];
        let mut pending = vec![seed];
        while let Some(i) = pending.pop() {
            if set[i] {
                continue;
            }
            set[i] = true;
            for j in 0..n {
                if !set[j] && (g[i][j] || g[j][i]) {
                    pending.push(j);
                }
            }
        }
        for i in sorted.iter().copied().filter(|&i| set[i]) {
            unassigned[i] = false;
        }
        let mut left = set;
        while left.iter().any(|v| *v) {
            let ready = sorted
                .iter()
                .copied()
                .filter(|&i| left[i])
                .find(|&i| !(0..n).any(|j| left[j] && g[j][i]));
            if let Some(next) = ready {
                left[next] = false;
                result.push(next);
                continue;
            }
            let reach = |seed: usize, reverse: bool| {
                let mut seen = vec![false; n];
                let mut todo = vec![seed];
                while let Some(i) = todo.pop() {
                    if seen[i] {
                        continue;
                    }
                    seen[i] = true;
                    for j in 0..n {
                        if left[j] && !seen[j] && (if reverse { g[j][i] } else { g[i][j] }) {
                            todo.push(j);
                        }
                    }
                }
                seen
            };
            let mut examined = vec![false; n];
            for seed in sorted.iter().copied() {
                if !left[seed] || examined[seed] {
                    continue;
                }
                let f = reach(seed, false);
                let b = reach(seed, true);
                let is_member = |i: usize| f[i] && b[i];
                for i in 0..n {
                    if is_member(i) {
                        examined[i] = true;
                    }
                }
                if (0..n).any(|i| b[i] && !f[i]) {
                    continue;
                }
                for i in sorted.iter().copied().filter(|&i| is_member(i)) {
                    result.push(i);
                    left[i] = false;
                }
                break;
            }
        }
    }
    result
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
        if j - i > 1
            && j - i <= 512
            && names
                .iter()
                .enumerate()
                .all(|(p, x)| !names[..p].contains(x))
        {
            let group = &ns[i..j];
            let permutation = order(group, &names, src);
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

fn collections(
    n: Node<'_>,
    src: &str,
    lang: &str,
    sequences: bool,
    edits: &mut Vec<(usize, usize, String)>,
    warnings: &mut Vec<String>,
) {
    if matches!(
        (lang, n.kind()),
        ("py", "dictionary") | ("ts" | "tsx", "object")
    ) {
        warnings.push(format!(
            "line {}: preserves observable dict/object insertion order",
            n.start_position().row + 1
        ));
    }
    if lang == "rs" && n.kind() == "field_initializer_list" {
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
                        .trim()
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
                return;
            }
        }
    }
    let handle = matches!((lang, n.kind()), ("py", "set"))
        || sequences
            && matches!(
                (lang, n.kind()),
                ("py", "list" | "tuple")
                    | ("rs", "array_expression" | "tuple_expression")
                    | ("ts" | "tsx", "array")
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
                if lang == "py" && n.kind() == "set" && sorted.iter().copied().ne(0..ns.len()) {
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
                return;
            }
        }
    }
    for c in nodes(n) {
        collections(c, src, lang, sequences, edits, warnings);
    }
}

fn apply(src: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|e| e.0);
    let mut out = src.to_owned();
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
    let t = p.parse(input, None).ok_or("failed to parse input")?;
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
    let mid = apply(input, edits);
    let t = p.parse(&mid, None).ok_or("failed to reparse collections")?;
    if t.root_node().has_error() {
        return Err("collection edits produce syntax errors".into());
    }
    let mut edits = Vec::new();
    declarations(t.root_node(), &mid, lang, &mut edits);
    let outer = std::mem::take(&mut edits);
    let outer_changed = !outer.is_empty();
    let mid = apply(&mid, outer);
    let t = p
        .parse(&mid, None)
        .ok_or("failed to reparse declarations")?;
    if t.root_node().has_error() {
        return Err("declaration edits produce syntax errors".into());
    }
    for item in nodes(t.root_node()) {
        let is_class = match lang {
            "rs" => item.kind() == "impl_item",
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
    let out = apply(&mid, edits);
    if p.parse(&out, None)
        .ok_or("failed to reparse output")?
        .root_node()
        .has_error()
    {
        return Err("edits produce syntax errors".into());
    }
    Ok((out, warnings))
}

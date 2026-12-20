use super::{nodes, slice};
use crate::language::Language;
use petgraph::{
    algo::kosaraju_scc,
    graph::{DiGraph, NodeIndex},
    unionfind::UnionFind,
};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};
use tree_sitter::Node;
use unicode_normalization::UnicodeNormalization;

fn key<'a>(name: &'a str, lang: Language) -> Cow<'a, str> {
    if lang == Language::Python && !name.is_ascii() {
        Cow::Owned(name.nfkc().collect())
    } else {
        Cow::Borrowed(name)
    }
}

// Resolve simple value bindings only. Keep type names and member references
// independent of locals with the same spelling.
fn references(
    root: Node<'_>,
    src: &str,
    lang: Language,
    index: &HashMap<Cow<'_, str>, NodeIndex>,
) -> HashSet<NodeIndex> {
    let mut targets = HashSet::new();
    let mut uses = Vec::new();
    let mut locals: HashMap<NodeIndex, Vec<std::ops::Range<usize>>> = HashMap::new();
    let mut globals = HashSet::new();
    let mut pending = vec![(root, root, root)];
    while let Some((n, mut function, mut block)) = pending.pop() {
        match n.kind() {
            "function_definition"
            | "function_item"
            | "function_declaration"
            | "method_definition"
            | "arrow_function"
            | "function_expression"
            | "lambda"
            | "closure_expression" => {
                function = n;
                block = n;
            }
            "block" | "statement_block" | "for_statement" | "for_in_statement" => block = n,
            "identifier" | "type_identifier" | "property_identifier" | "field_identifier" => {
                let Some(&target) = index.get(&key(slice(n, src), lang)) else {
                    continue;
                };
                let Some(parent) = n.parent() else { continue };
                let field = |name| parent.child_by_field_name(name) == Some(n);
                let binds_function = match parent.kind() {
                    "parameters" | "lambda_parameters" | "closure_parameters"
                    | "formal_parameters" => true,
                    "required_parameter" | "optional_parameter" | "parameter" => field("pattern"),
                    "arrow_function" => field("parameter"),
                    "assignment" | "for_statement" => lang == Language::Python && field("left"),
                    _ => false,
                };
                if binds_function {
                    locals
                        .entry(target)
                        .or_default()
                        .push(function.byte_range());
                    continue;
                }
                match parent.kind() {
                    "global_statement" => {
                        globals.insert((function.id(), target));
                    }
                    "variable_declarator" if field("name") => {
                        let scope = if parent
                            .parent()
                            .is_some_and(|p| p.kind() == "variable_declaration")
                        {
                            function
                        } else {
                            block
                        };
                        locals.entry(target).or_default().push(scope.byte_range());
                    }
                    "let_declaration" if field("pattern") => {
                        // Rust's initializer can still refer to the outer name.
                        locals
                            .entry(target)
                            .or_default()
                            .push(parent.end_byte()..block.end_byte());
                    }
                    "keyword_argument" if field("name") => {}
                    "attribute" if field("attribute") => {
                        targets.insert(target);
                    }
                    _ if n.kind() == "identifier" => {
                        uses.push((target, n.start_byte(), function.id()))
                    }
                    _ => {
                        targets.insert(target);
                    }
                }
                continue;
            }
            _ => {}
        }
        pending.extend(nodes(n).into_iter().map(|child| (child, function, block)));
    }
    for (target, at, owner) in uses {
        if globals.contains(&(owner, target))
            || !locals
                .get(&target)
                .is_some_and(|ranges| ranges.iter().any(|r| r.contains(&at)))
        {
            targets.insert(target);
        }
    }
    targets
}

// Duplicate bindings must retain their original order, including Python aliases.
pub(super) fn order(
    ns: &[super::Declaration<'_, '_>],
    src: &str,
    lang: Language,
) -> Option<Vec<usize>> {
    let mut graph = DiGraph::<_, ()>::new();
    let mut index = HashMap::new();
    for item in ns {
        let name = key(item.name, lang);
        if index.insert(name.clone(), graph.add_node(name)).is_some() {
            return None;
        }
    }
    let mut groups = UnionFind::new(ns.len());
    for (i, item) in ns.iter().enumerate() {
        for j in references(item.node, src, lang, &index) {
            if i != j.index() {
                graph.add_edge(NodeIndex::new(i), j, ());
                groups.union(i, j.index());
            }
        }
    }
    // Keep disconnected groups together, ordered by their smallest name.
    let mut first = HashMap::new();
    for v in graph.node_indices() {
        let name = graph[v].as_ref();
        let smallest = first.entry(groups.find(v.index())).or_insert(name);
        *smallest = (*smallest).min(name);
    }

    // Collapse cycles once, then consume the resulting DAG in caller-first order.
    let mut components = kosaraju_scc(&graph);
    let mut component = vec![0; ns.len()];
    for (id, members) in components.iter_mut().enumerate() {
        members.sort_unstable_by_key(|&v| &graph[v]);
        for v in members {
            component[v.index()] = id;
        }
    }
    let mut incoming = vec![0; components.len()];
    let mut outgoing = vec![Vec::new(); components.len()];
    for edge in graph.raw_edges() {
        let a = component[edge.source().index()];
        let b = component[edge.target().index()];
        if a != b {
            outgoing[a].push(b);
            incoming[b] += 1;
        }
    }
    let priority = |id: usize| {
        let members = &components[id];
        let v = members[0];
        (
            first[&groups.find(v.index())],
            members.len() > 1,
            &graph[v],
            id,
        )
    };
    let mut ready = BTreeSet::new();
    for (id, &degree) in incoming.iter().enumerate() {
        if degree == 0 {
            ready.insert(priority(id));
        }
    }
    let mut result = Vec::with_capacity(ns.len());
    while let Some((_, _, _, id)) = ready.pop_first() {
        result.extend(components[id].iter().map(|v| v.index()));
        for &next in &outgoing[id] {
            incoming[next] -= 1;
            if incoming[next] == 0 {
                ready.insert(priority(next));
            }
        }
    }
    debug_assert_eq!(result.len(), ns.len());
    Some(result)
}

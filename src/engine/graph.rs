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

// Duplicate bindings must retain their original order, including Python aliases.
pub(super) fn order(
    ns: &[Node<'_>],
    names: &[&str],
    src: &str,
    lang: Language,
) -> Option<Vec<usize>> {
    let mut graph = DiGraph::<_, ()>::new();
    let mut index = HashMap::new();
    for name in names {
        let name = key(name, lang);
        if index.insert(name.clone(), graph.add_node(name)).is_some() {
            return None;
        }
    }
    let mut groups = UnionFind::new(ns.len());
    let mut targets = HashSet::new();
    for (i, &node) in ns.iter().enumerate() {
        let mut pending = nodes(node);
        targets.clear();
        while let Some(c) = pending.pop() {
            if matches!(
                c.kind(),
                "identifier" | "type_identifier" | "property_identifier" | "field_identifier"
            ) {
                if let Some(&j) = index.get(&key(slice(c, src), lang)) {
                    if i != j.index() && targets.insert(j) {
                        graph.add_edge(NodeIndex::new(i), j, ());
                        groups.union(i, j.index());
                    }
                }
            } else {
                pending.extend(nodes(c));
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

//! The `acyclic` rule of a reference type: the declarations that lead back
//! to themselves, found in time proportional to the references and the
//! declarations they lead between.

use std::cmp::Reverse;
use std::collections::VecDeque;

use kdlith_model::SourceId;

/// Where a declaration a cycle may pass through stands: the document, the
/// offsets its node begins and ends at, and its position in the index.
pub(crate) type Extent = (SourceId, u32, u32, u32);

/// One reference between two declarations: the one that holds it, the one it
/// resolves to, and the position of the reference.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edge {
    pub(crate) from: u32,
    pub(crate) to: u32,
    pub(crate) reference: u32,
}

/// The innermost of the declarations each place stands in, by the order the
/// places are given in.
pub(crate) fn holders(mut extents: Vec<Extent>, places: &[(SourceId, u32)]) -> Vec<Option<u32>> {
    // What encloses another comes before it.
    extents.sort_unstable_by_key(|(source, start, end, at)| (*source, *start, Reverse(*end), *at));
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_unstable_by_key(|at| places[*at]);
    let mut held = vec![None; places.len()];
    let mut open: Vec<Extent> = Vec::new();
    let mut next = extents.into_iter().peekable();
    for at in order {
        let place = places[at];
        while let Some(extent) = next.next_if(|extent| (extent.0, extent.1) <= place) {
            close(&mut open, (extent.0, extent.1));
            open.push(extent);
        }
        close(&mut open, place);
        held[at] = open.last().map(|extent| extent.3);
    }
    held
}

/// Drop the extents that end before a place.
fn close(open: &mut Vec<Extent>, (source, start): (SourceId, u32)) {
    while (open.last()).is_some_and(|last| last.0 != source || last.2 <= start) {
        open.pop();
    }
}

/// One shortest cycle through the first declaration of each group whose
/// members all reach one another, `first` telling which comes before which.
/// `count` is how many declarations there are.
pub(crate) fn cycles<K: Ord>(
    mut edges: Vec<Edge>,
    count: usize,
    first: impl Fn(u32) -> K,
) -> Vec<Vec<Edge>> {
    edges.sort_by_key(|edge| edge.from);
    let mut starts = vec![0; count + 1];
    for edge in &edges {
        starts[edge.from as usize + 1] += 1;
    }
    for at in 0..count {
        starts[at + 1] += starts[at];
    }
    let graph = Graph { edges, starts };
    let mut group = vec![0; count];
    let mut heads: Vec<u32> = Vec::new();
    for (at, members) in graph.groups().iter().enumerate() {
        for member in members {
            group[*member as usize] = at;
        }
        heads.extend(members.iter().min_by_key(|member| first(**member)));
    }
    heads.sort_by_key(|head| first(*head));
    let mut came: Vec<Option<Edge>> = vec![None; count];
    heads
        .iter()
        .filter_map(|head| graph.shortest(*head, &group, &mut came))
        .collect()
}

struct Graph {
    /// By the declaration that holds them.
    edges: Vec<Edge>,
    /// Where the edges of each declaration begin.
    starts: Vec<usize>,
}

impl Graph {
    fn of(&self, at: u32) -> &[Edge] {
        let at = at as usize;
        &self.edges[self.starts[at]..self.starts[at + 1]]
    }

    /// The groups of declarations that reach one another (Tarjan), without
    /// the recursion a long chain would take. One of a declaration alone may
    /// hold no cycle.
    fn groups(&self) -> Vec<Vec<u32>> {
        const NEW: u32 = u32::MAX;
        let count = self.starts.len() - 1;
        let mut order = vec![NEW; count];
        let mut low = vec![NEW; count];
        let mut waits = vec![false; count];
        let mut waiting: Vec<u32> = Vec::new();
        let mut path: Vec<(u32, usize)> = Vec::new();
        let mut groups = Vec::new();
        let mut met = 0;
        for edge in &self.edges {
            if order[edge.from as usize] != NEW {
                continue;
            }
            path.push((edge.from, 0));
            while let Some((node, step)) = path.last_mut() {
                let (node, at) = (*node, *node as usize);
                if *step == 0 {
                    order[at] = met;
                    low[at] = met;
                    met += 1;
                    waits[at] = true;
                    waiting.push(node);
                }
                let next = self.of(node).get(*step);
                *step += 1;
                if let Some(next) = next {
                    let to = next.to as usize;
                    if order[to] == NEW {
                        path.push((next.to, 0));
                    } else if waits[to] {
                        low[at] = low[at].min(order[to]);
                    }
                    continue;
                }
                path.pop();
                if let Some((before, _)) = path.last() {
                    let before = *before as usize;
                    low[before] = low[before].min(low[at]);
                }
                if low[at] == order[at] {
                    let from = waiting.iter().rposition(|held| *held == node);
                    let members = waiting.split_off(from.unwrap_or(waiting.len()));
                    for member in &members {
                        waits[*member as usize] = false;
                    }
                    groups.push(members);
                }
            }
        }
        groups
    }

    /// The shortest way from a declaration back to itself, which stays in
    /// its group; `came` is clear before and after.
    fn shortest(&self, head: u32, group: &[usize], came: &mut [Option<Edge>]) -> Option<Vec<Edge>> {
        let within = |edge: &&Edge| group[edge.to as usize] == group[head as usize];
        let mut next = VecDeque::from([head]);
        let mut seen = Vec::new();
        'search: while let Some(at) = next.pop_front() {
            for edge in self.of(at).iter().filter(within) {
                if came[edge.to as usize].is_some() {
                    continue;
                }
                came[edge.to as usize] = Some(*edge);
                seen.push(edge.to);
                if edge.to == head {
                    break 'search;
                }
                next.push_back(edge.to);
            }
        }
        let mut path = Vec::new();
        let mut at = head;
        while let Some(edge) = came[at as usize] {
            path.push(edge);
            at = edge.from;
            if at == head {
                break;
            }
        }
        for at in seen {
            came[at as usize] = None;
        }
        path.reverse();
        (!path.is_empty()).then_some(path)
    }
}

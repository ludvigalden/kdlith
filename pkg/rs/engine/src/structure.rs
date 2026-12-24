//! Per-scope structural rules compiled to counters and a small state
//! machine, so each child is checked as it arrives and minimums at scope
//! completion.

use std::collections::BTreeMap;

use kdlith_diagnostic::Severity;
use kdlith_model::Value;

use crate::bindings::{ChildGroup, Condition, GroupKind, Judged, SequenceStep, WhenBranch};
use crate::names::{Names, Sym};

/// Occurrence bounds for one child name; `max: None` is unbounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Occurs {
    pub name: Sym,
    pub min: u64,
    pub max: Option<u64>,
}

/// The ordering rule of a document's root scope: the first active node
/// must be one of `first` when it is given; every later node must be one
/// of `following`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OrderRule {
    pub first: Option<Vec<Sym>>,
    pub following: Vec<Sym>,
}

/// A child group over a scope's counters.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScopeGroup {
    pub kind: GroupKind,
    /// The counters of its members, in written order.
    pub members: Vec<usize>,
    pub severity: Severity,
    /// What its breach is reported with, in the author's words.
    pub message: Option<String>,
}

impl ScopeGroup {
    /// Whether a second member is refused as it arrives. A group that
    /// only warns lets it bind and is judged when the scope closes.
    fn refuses(&self) -> bool {
        self.kind == GroupKind::ExactlyOne && self.severity == Severity::Error
    }
}

/// The compiled rules of one scope: a counter per permitted child name,
/// child groups over those counters, an optional order rule, the
/// ordered sequence immediate children must match, and occurrence bounds
/// over the owning node's whole subtree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopeRules {
    pub(crate) counters: Vec<Occurs>,
    pub(crate) by_name: BTreeMap<Sym, usize>,
    pub(crate) groups: Vec<ScopeGroup>,
    pub(crate) order: Option<OrderRule>,
    /// The ordered sequence; `None` when the scope declares none.
    pub(crate) sequence: Option<Vec<SequenceStep>>,
    /// Occurrence bounds over the owning node's subtree, checked when
    /// this scope completes against the subtree totals its closing
    /// children bubbled up.
    pub(crate) descendants: Vec<Occurs>,
    /// The when branches of conditional counters, by counter position.
    /// Their bounds depend on the owning node's bound values, so they are
    /// checked only once those are known.
    pub(crate) conditional: BTreeMap<usize, Vec<WhenBranch>>,
    /// What a breach of a counter's bounds is reported with, by counter
    /// position, where its rule says so.
    pub(crate) judged: BTreeMap<usize, Judged>,
}

/// The mutable state of one open scope: one count per counter, the
/// ordered sequence's position, and the subtree totals bubbled up from
/// closed child scopes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopeState {
    counts: Vec<u64>,
    admitted: u64,
    /// The ordered sequence's current step, and how often that step has
    /// matched so far.
    step: usize,
    step_count: u64,
    /// A child broke the sequence. That child is reported, and the
    /// sequence is not judged further: what follows would only repeat it.
    sequence_broken: bool,
    /// Occurrences seen anywhere below this scope, by name: this scope's
    /// own children plus everything its closed child scopes bubbled up.
    subtree: BTreeMap<Sym, u64>,
}

/// A structural rule a child or a completed scope broke.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Violation {
    /// No field binding consumes the child and no children rule names it.
    NotPermitted { child: Sym },
    TooMany {
        child: Sym,
        count: u64,
        max: u64,
        severity: Severity,
        /// The author's own message, its placeholders not filled yet.
        message: Option<String>,
    },
    TooFew {
        child: Sym,
        count: u64,
        min: u64,
        severity: Severity,
        /// As on [`Violation::TooMany`].
        message: Option<String>,
    },
    /// More than one member of an exactly-one group appeared.
    GroupRepeated {
        group: usize,
        child: Sym,
        count: u64,
        severity: Severity,
    },
    /// No member of an exactly-one group appeared.
    GroupMissing {
        group: usize,
        members: Vec<Sym>,
        severity: Severity,
    },
    /// No member of an at-least-one group appeared.
    GroupEmpty {
        group: usize,
        members: Vec<Sym>,
        severity: Severity,
    },
    /// The first node is not one the order rule lists.
    FirstNotAllowed { child: Sym },
    /// A node after the first is not one the order rule lists.
    NotFollowing { child: Sym },
    /// The scope completed without the node the order rule requires.
    FirstMissing,
    /// A child the ordered sequence names arrived where the compiled
    /// sequence does not admit it: its step is exhausted, or the child
    /// belongs to a later step and one before it has not met its minimum.
    SequenceRejected {
        child: Sym,
        step: usize,
        /// The nodes the step the sequence stands at takes.
        alternatives: Vec<Sym>,
    },
    /// The scope completed before the ordered sequence satisfied step
    /// `step`.
    SequenceIncomplete {
        step: usize,
        alternatives: Vec<Sym>,
        count: u64,
        min: u64,
    },
}

impl Violation {
    /// The registered diagnostic code a binder reports this under.
    pub fn code(&self) -> &'static str {
        match self {
            Violation::NotPermitted { .. }
            | Violation::FirstNotAllowed { .. }
            | Violation::NotFollowing { .. } => "KDLITH-BND001",
            _ => "KDLITH-BND002",
        }
    }

    /// What a cardinality breach says under `owner`: what occurs, how
    /// often, and how often it should; `None` for a node the scope does
    /// not take, which is reported as unknown there.
    pub(crate) fn counted(&self, names: &Names, owner: &str) -> Option<[String; 3]> {
        let under = |child: &Sym| format!("{} under {owner}", names.resolve(*child));
        let listed = |of: &[Sym], between: &str| {
            let of: Vec<&str> = of.iter().map(|name| names.resolve(*name)).collect();
            of.join(between)
        };
        let step = |step: &usize, of: &[Sym]| {
            format!("step {} ({}) of the sequence", step + 1, listed(of, " or "))
        };
        let (what, count, expected) = match self {
            Violation::NotPermitted { .. }
            | Violation::FirstNotAllowed { .. }
            | Violation::NotFollowing { .. } => return None,
            Violation::TooMany {
                child, count, max, ..
            } => (under(child), *count, format!("at most {max}")),
            Violation::TooFew {
                child, count, min, ..
            } => (under(child), *count, format!("at least {min}")),
            Violation::GroupRepeated { child, count, .. } => (
                format!("the exactly-one group of {}", under(child)),
                *count,
                "exactly 1".to_owned(),
            ),
            Violation::GroupEmpty { members, .. } if members.len() == 1 => {
                (under(&members[0]), 0, "at least 1".to_owned())
            }
            Violation::GroupEmpty { members, .. } => (
                format!(
                    "the at-least-one group of {} under {owner}",
                    listed(members, ", ")
                ),
                0,
                "at least 1".to_owned(),
            ),
            Violation::GroupMissing { members, .. } => (
                format!(
                    "the exactly-one group of {} under {owner}",
                    listed(members, ", ")
                ),
                0,
                "exactly 1".to_owned(),
            ),
            Violation::FirstMissing => (
                format!("the first node of {owner}"),
                0,
                "exactly 1".to_owned(),
            ),
            Violation::SequenceRejected {
                child,
                step: at,
                alternatives,
            } => (
                format!(
                    "{}, out of order at {},",
                    under(child),
                    step(at, alternatives)
                ),
                1,
                "none there".to_owned(),
            ),
            Violation::SequenceIncomplete {
                step: at,
                alternatives,
                count,
                min,
            } => (
                format!("{} under {owner}", step(at, alternatives)),
                *count,
                format!("at least {min}"),
            ),
        };
        Some([what, count.to_string(), expected])
    }

    /// The child group it breaks, by position.
    pub(crate) fn group(&self) -> Option<usize> {
        match self {
            Violation::GroupRepeated { group, .. }
            | Violation::GroupMissing { group, .. }
            | Violation::GroupEmpty { group, .. } => Some(*group),
            _ => None,
        }
    }

    /// The author's own message for a breach of a children rule, and the
    /// child counted.
    pub(crate) fn worded(&self) -> Option<(&str, Sym, u64)> {
        match self {
            Violation::TooMany {
                message: Some(message),
                child,
                count,
                ..
            }
            | Violation::TooFew {
                message: Some(message),
                child,
                count,
                ..
            } => Some((message, *child, *count)),
            _ => None,
        }
    }

    /// The severity it is reported with: a warning only where a children
    /// or a group rule declares one.
    pub fn severity(&self) -> Severity {
        match self {
            Violation::GroupRepeated { severity, .. }
            | Violation::GroupMissing { severity, .. }
            | Violation::GroupEmpty { severity, .. }
            | Violation::TooMany { severity, .. }
            | Violation::TooFew { severity, .. } => *severity,
            _ => Severity::Error,
        }
    }
}

impl ScopeRules {
    /// Permit a child name with its bounds; the caller permits each name
    /// once.
    pub(crate) fn permit(&mut self, occurs: Occurs) {
        self.by_name.insert(occurs.name, self.counters.len());
        self.counters.push(occurs);
    }

    /// Permit a child name whose bounds its when branches select per node
    /// instance; `occurs` carries the base bounds, which apply when no
    /// branch matches.
    pub(crate) fn permit_conditional(&mut self, occurs: Occurs, branches: Vec<WhenBranch>) {
        self.conditional.insert(self.counters.len(), branches);
        self.permit(occurs);
    }

    /// Report a breach of the bounds of the name permitted last as
    /// `judged` says.
    pub(crate) fn judge(&mut self, judged: Judged) {
        if let Some(last) = self.counters.len().checked_sub(1)
            && judged != Judged::default()
        {
            self.judged.insert(last, judged);
        }
    }

    /// Add a child group; returns the names that are not permitted.
    pub(crate) fn group(&mut self, group: &ChildGroup) -> Vec<Sym> {
        let mut counters = Vec::new();
        let mut missing = Vec::new();
        for member in &group.members {
            match self.by_name.get(member) {
                Some(&at) => counters.push(at),
                None => missing.push(*member),
            }
        }
        if missing.is_empty() {
            self.groups.push(ScopeGroup {
                kind: group.kind,
                members: counters,
                severity: group.severity,
                message: group.message.clone(),
            });
        }
        missing
    }

    pub(crate) fn order(&mut self, rule: OrderRule) {
        self.order = Some(rule);
    }

    /// Set the ordered sequence immediate children must match.
    pub(crate) fn set_sequence(&mut self, steps: Vec<SequenceStep>) {
        self.sequence = Some(steps);
    }

    /// Add an occurrence bound over the owning node's subtree.
    pub(crate) fn descendant(&mut self, occurs: Occurs) {
        self.descendants.push(occurs);
    }

    pub fn counters(&self) -> &[Occurs] {
        &self.counters
    }

    pub fn groups(&self) -> &[ScopeGroup] {
        &self.groups
    }

    pub fn order_rule(&self) -> Option<&OrderRule> {
        self.order.as_ref()
    }

    pub fn sequence(&self) -> Option<&[SequenceStep]> {
        self.sequence.as_deref()
    }

    pub fn descendants(&self) -> &[Occurs] {
        &self.descendants
    }

    /// Whether any counter's bounds come from when branches, which are
    /// checked only when the scope completes.
    pub fn has_conditional(&self) -> bool {
        !self.conditional.is_empty()
    }

    /// Whether any counter's bounds say what their breach is reported
    /// with: one that warns is checked only when the scope completes.
    pub fn has_judged(&self) -> bool {
        !self.judged.is_empty()
    }

    pub fn permits(&self, child: Sym) -> bool {
        self.by_name.contains_key(&child)
    }

    /// How many of the child `name` arrived.
    pub(crate) fn count(&self, state: &ScopeState, name: Sym) -> u64 {
        let at = self.by_name.get(&name);
        at.and_then(|at| state.counts.get(*at))
            .copied()
            .unwrap_or(0)
    }

    /// How many of the child `name` the scope asks for at least, or may
    /// where a branch asks for more.
    pub(crate) fn least(&self, name: Sym) -> u64 {
        let Some(at) = self.by_name.get(&name) else {
            return 0;
        };
        let branches = self.conditional.get(at).into_iter().flatten();
        let asked = branches.filter_map(|branch| branch.min).max();
        self.counters[*at].min.max(asked.unwrap_or(0))
    }

    /// Whether one of a child too many is judged once all are there: one that
    /// only warns is there, and what a message counts is how many there are.
    /// One that fills a field alone is refused where it stands.
    fn at_the_end(&self, at: usize) -> bool {
        self.judged.get(&at).is_some_and(|judged| {
            let counts = |message: &String| message.contains(".count}");
            let counted = judged.message.as_ref().is_some_and(counts);
            judged.many() != Severity::Error || (counted && !judged.single)
        })
    }

    /// A fresh state for a newly opened scope.
    pub fn start(&self) -> ScopeState {
        ScopeState {
            counts: vec![0; self.counters.len()],
            admitted: 0,
            step: 0,
            step_count: 0,
            sequence_broken: false,
            subtree: BTreeMap::new(),
        }
    }

    /// Count one arriving child. The first violation it causes is
    /// returned; the child is not counted then, unless it only stands out
    /// of the sequence's order, as it is there all the same.
    pub fn admit(&self, state: &mut ScopeState, child: Sym) -> Result<(), Violation> {
        if let Some(order) = &self.order {
            if state.admitted == 0 {
                if order
                    .first
                    .as_ref()
                    .is_some_and(|first| !first.contains(&child))
                {
                    return Err(Violation::FirstNotAllowed { child });
                }
            } else if !order.following.contains(&child) {
                return Err(Violation::NotFollowing { child });
            }
        }
        if let Some(steps) = &self.sequence
            && !state.sequence_broken
            && steps.iter().any(|step| step.alternatives.contains(&child))
        {
            match sequence_position(steps, state, child) {
                Some(at) if at == state.step => {
                    state.step_count = state.step_count.saturating_add(1);
                }
                Some(at) => {
                    state.step = at;
                    state.step_count = 1;
                }
                None => {
                    state.sequence_broken = true;
                    // Out of order it is there all the same, though what
                    // is refused here is not too many as well.
                    if let Some(&at) = self.by_name.get(&child)
                        && (self.at_the_end(at)
                            || (self.counters[at].max).is_none_or(|max| state.counts[at] < max))
                    {
                        state.counts[at] = state.counts[at].saturating_add(1);
                    }
                    // One more of a step's own node than it takes stands
                    // in order: it is one too many, where no other step
                    // takes the node.
                    let takers = steps
                        .iter()
                        .filter(|step| step.alternatives.contains(&child));
                    if let Some(here) = steps.get(state.step)
                        && here.alternatives == [child]
                        && let Some(max) = here.max.filter(|max| state.step_count >= *max)
                        && takers.count() == 1
                    {
                        let count = state.step_count.saturating_add(1);
                        return Err(refused_many(child, count, max));
                    }
                    return Err(Violation::SequenceRejected {
                        child,
                        step: state.step,
                        alternatives: steps
                            .get(state.step)
                            .map_or_else(Vec::new, |step| step.alternatives.clone()),
                    });
                }
            }
        }
        let Some(&at) = self.by_name.get(&child) else {
            return Err(Violation::NotPermitted { child });
        };
        let occurs = self.counters[at];
        let count = state.counts[at].saturating_add(1);
        if let Some(max) = occurs.max
            && count > max
            && !self.conditional.contains_key(&at)
        {
            let judged = self.judged.get(&at);
            if !self.at_the_end(at) {
                return Err(Violation::TooMany {
                    child,
                    count,
                    max,
                    severity: Severity::Error,
                    message: judged.and_then(|judged| judged.message.clone()),
                });
            }
        }
        for (group, rule) in self.groups.iter().enumerate() {
            if rule.refuses()
                && rule.members.contains(&at)
                && rule.members.iter().any(|m| state.counts[*m] > 0)
            {
                return Err(Violation::GroupRepeated {
                    group,
                    child,
                    count: 2,
                    severity: rule.severity,
                });
            }
        }
        state.counts[at] = count;
        let seen = state.subtree.get(&child).copied().unwrap_or(0);
        state.subtree.insert(child, seen.saturating_add(1));
        state.admitted = state.admitted.saturating_add(1);
        Ok(())
    }

    /// Check minimums, child groups, the required first node, and
    /// the ordered sequence and descendant bounds when the scope closes.
    pub fn complete(&self, state: &ScopeState) -> Vec<Violation> {
        let mut violations = Vec::new();
        if self.order.as_ref().is_some_and(|o| o.first.is_some()) && state.admitted == 0 {
            violations.push(Violation::FirstMissing);
        }
        for (at, occurs) in self.counters.iter().enumerate() {
            if self.conditional.contains_key(&at) {
                continue;
            }
            let judged = self.judged.get(&at);
            occurring(
                &mut violations,
                (occurs.name, state.counts[at]),
                (occurs.min, occurs.max),
                judged.unwrap_or(&Judged::default()),
            );
        }
        for (group, rule) in self.groups.iter().enumerate() {
            let severity = rule.severity;
            let members = || rule.members.iter().map(|m| self.counters[*m].name);
            let held = |m: &&usize| state.counts[**m] > 0;
            let count = rule
                .members
                .iter()
                .fold(0u64, |sum, m| sum.saturating_add(state.counts[*m]));
            match (rule.kind, rule.members.iter().rfind(held)) {
                (GroupKind::ExactlyOne, None) => {
                    violations.push(Violation::GroupMissing {
                        group,
                        members: members().collect(),
                        severity,
                    });
                }
                (GroupKind::ExactlyOne, Some(&last)) if count > 1 => {
                    violations.push(Violation::GroupRepeated {
                        group,
                        child: self.counters[last].name,
                        count,
                        severity,
                    });
                }
                (GroupKind::AtLeastOne, None) => violations.push(Violation::GroupEmpty {
                    group,
                    members: members().collect(),
                    severity,
                }),
                _ => {}
            }
        }
        if let Some(steps) = &self.sequence
            && !state.sequence_broken
        {
            // Walk the remaining steps from the current position: each
            // must have met its minimum, and none with a minimum may be
            // left unvisited.
            let steps = steps.iter().enumerate().skip(state.step);
            for (at, step) in steps {
                let count = if at == state.step {
                    state.step_count
                } else {
                    0
                };
                if count < step.min {
                    violations.push(Violation::SequenceIncomplete {
                        step: at,
                        alternatives: step.alternatives.clone(),
                        count,
                        min: step.min,
                    });
                }
            }
        }
        for occurs in &self.descendants {
            let count = state.subtree.get(&occurs.name).copied().unwrap_or(0);
            if let Some(max) = occurs.max
                && count > max
            {
                let count = max.saturating_add(1);
                violations.push(refused_many(occurs.name, count, max));
            }
            if count < occurs.min {
                violations.push(Violation::TooFew {
                    child: occurs.name,
                    count,
                    min: occurs.min,
                    severity: Severity::Error,
                    message: None,
                });
            }
        }
        violations
    }

    /// Check the conditional counters against the bounds their branches
    /// select from the owning node's bound values: the first matching
    /// branch's bounds replace the base bounds, a bound it leaves unspelled
    /// falling to min 0 or unbounded; no match keeps the base bounds. An
    /// absent value never matches, so `held` answers `None` for it.
    pub fn complete_conditional<'v>(
        &self,
        state: &ScopeState,
        held: impl Fn(Sym) -> Option<&'v Value>,
    ) -> Vec<Violation> {
        let mut violations = Vec::new();
        for (&at, branches) in &self.conditional {
            let occurs = self.counters[at];
            let matched = branches
                .iter()
                .find(|branch| holds(&branch.condition, &held));
            let bounds = matched.map_or((occurs.min, occurs.max), |branch| {
                (branch.min.unwrap_or(0), branch.max)
            });
            let judged = matched
                .and_then(|branch| branch.judged.as_ref())
                .or_else(|| self.judged.get(&at));
            occurring(
                &mut violations,
                (occurs.name, state.counts[at]),
                bounds,
                judged.unwrap_or(&Judged::default()),
            );
        }
        violations
    }

    /// The subtree totals a closing scope hands to its parent: its own
    /// children plus everything bubbled up from below.
    pub(crate) fn subtree(state: &ScopeState) -> &BTreeMap<Sym, u64> {
        &state.subtree
    }

    /// Merge a closed child scope's subtree totals into its parent's, so
    /// the declaring scope's completion sees occurrences from its whole
    /// subtree.
    pub(crate) fn bubble(parent: &mut ScopeState, child: &BTreeMap<Sym, u64>) {
        for (name, count) in child {
            let held = parent.subtree.get(name).copied().unwrap_or(0);
            parent.subtree.insert(*name, held + count);
        }
    }
}

/// One child more than `max` that is refused.
fn refused_many(child: Sym, count: u64, max: u64) -> Violation {
    Violation::TooMany {
        child,
        count,
        max,
        severity: Severity::Error,
        message: None,
    }
}

/// What a child that occurs `count` times breaks of its bounds, reported
/// as `judged` says.
fn occurring(
    violations: &mut Vec<Violation>,
    (child, count): (Sym, u64),
    (min, max): (u64, Option<u64>),
    judged: &Judged,
) {
    if let Some(max) = max
        && count > max
    {
        violations.push(Violation::TooMany {
            child,
            count,
            max,
            severity: judged.many(),
            message: judged.message.clone(),
        });
    }
    if count < min {
        violations.push(Violation::TooFew {
            child,
            count,
            min,
            severity: judged.severity,
            message: judged.message.clone(),
        });
    }
}

/// Whether `condition` holds over the bound values: a leaf compares its
/// property's value structurally, as the case dispatch does.
fn holds<'v>(condition: &Condition, held: &impl Fn(Sym) -> Option<&'v Value>) -> bool {
    match condition {
        Condition::Equals { property, equals } => held(*property) == Some(equals),
        Condition::All(members) => members.iter().all(|member| holds(member, held)),
        Condition::Any(members) => members.iter().any(|member| holds(member, held)),
    }
}

/// The step a sequenced child continues from: the current step while it
/// still admits the child, otherwise the next step that names it. Every
/// step left behind must have met its minimum: the current one by what it
/// has matched, the ones between by admitting nothing.
fn sequence_position(steps: &[SequenceStep], state: &ScopeState, child: Sym) -> Option<usize> {
    let current = steps.get(state.step)?;
    if current.alternatives.contains(&child) && current.max.is_none_or(|max| state.step_count < max)
    {
        return Some(state.step);
    }
    if state.step_count < current.min {
        return None;
    }
    let mut at = state.step + 1;
    loop {
        let step = steps.get(at)?;
        if step.alternatives.contains(&child) {
            return Some(at);
        }
        // A step the child does not name must be satisfiable empty
        // (min 0) for the child to belong to a later one; a step with a
        // minimum cannot be skipped.
        if step.min > 0 {
            return None;
        }
        at += 1;
    }
}

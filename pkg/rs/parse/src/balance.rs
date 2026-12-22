//! Where the braces of a document stop matching its indentation. A brace
//! too few or too many is found by the parser far from where it is
//! missing, often at the end; the indentation says where the writer meant
//! a block to end.

use kdlith_diagnostic::ByteSpan;

use crate::chars::is_newline;
use crate::error::{Construct, ErrorKind, offset};
use crate::event::Event;
use crate::parse::Parser;

/// The block at which braces and indentation part, in a document whose
/// braces do not balance.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unbalanced {
    pub fault: Fault,
    /// The node from which on every node is read in another block than its
    /// indentation says.
    pub node: ByteSpan,
    /// Whether the indentation is that of a writer who indents each block,
    /// and so tells it for certain; what follows is misread then.
    pub sure: bool,
}

/// What is wrong with the braces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fault {
    /// No `}` answers this `{`.
    Unclosed(ByteSpan),
    /// This `}` closes its block too early.
    Extra(ByteSpan),
    /// The node has no `{`, though the next one is a part of it.
    Unopened,
}

/// One node on the way down to where the parser stands.
struct Open {
    node: ByteSpan,
    /// The column of the node, where it is the first on its line.
    column: Option<usize>,
    brace: Option<ByteSpan>,
    /// The last node closed within it, where it is the first on its line.
    closed: Option<Closed>,
    /// Whether a node within it stands deeper than it does.
    deeper: bool,
    /// Where a node within it shows that its `}` is missing.
    late: Option<Unbalanced>,
    /// Where a node within it shows that a `}` before that is one too many.
    /// That node has this column.
    early: Option<(usize, Unbalanced)>,
}

/// A node before the one now read, in the same block.
struct Closed {
    column: usize,
    node: ByteSpan,
    /// The `}` of its block, where it has one.
    brace: Option<ByteSpan>,
}

/// The one of two places that is sure, or comes first.
fn first(one: Option<Unbalanced>, other: Option<Unbalanced>) -> Option<Unbalanced> {
    one.into_iter()
        .chain(other)
        .min_by_key(|found| (!found.sure, found.node.start))
}

/// Where the braces of `source` stop matching its indentation, where they
/// do not balance and the indentation tells. It parses `source` again, so
/// it is asked of a document that has an error.
pub fn unbalanced(source: &str) -> Option<Unbalanced> {
    let mut parser = Parser::new(source);
    let mut open = vec![Open {
        node: ByteSpan::new(0, 0),
        column: None,
        brace: None,
        closed: None,
        deeper: false,
        late: None,
        early: None,
    }];
    // What the blocks closed so far leave standing: one that ends where it
    // began was right, however the nodes in it are indented.
    let mut late: Option<Unbalanced> = None;
    let mut early: Option<Unbalanced> = None;
    // What one that ends where it began held against it, which tells more
    // than a block nobody indents.
    let mut doubt: Option<Unbalanced> = None;
    // A document written without indentation tells nothing by it.
    let mut indented = false;
    let kind = loop {
        let event = match parser.next_event() {
            Ok(Some(event)) => event,
            Ok(None) => return None,
            Err(error) => break error.kind(),
        };
        match event.item {
            Event::Node { .. } => {
                let column = column(source, event.span.start as usize);
                let within = open.last_mut()?;
                if within.brace.is_some() && column > within.column {
                    within.deeper = true;
                    indented = true;
                }
                // What a node before should hold ends before the next one
                // beside it.
                if let (Some(at), Some((beside, _))) = (column, &within.early)
                    && at <= *beside
                {
                    within.early = None;
                }
                if let (None, Some(at), Some(owner), Some(brace)) =
                    (&within.late, column, within.column, within.brace)
                    && at <= owner
                {
                    within.late = Some(Unbalanced {
                        fault: Fault::Unclosed(brace),
                        node: event.span,
                        sure: within.deeper,
                    });
                }
                if let (None, Some(at), Some(before)) = (&within.early, column, &within.closed)
                    && at > before.column
                {
                    let found = match before.brace {
                        Some(brace) => Unbalanced {
                            fault: Fault::Extra(brace),
                            node: event.span,
                            sure: self::column(source, brace.start as usize) != Some(before.column),
                        },
                        None => Unbalanced {
                            fault: Fault::Unopened,
                            node: before.node,
                            sure: true,
                        },
                    };
                    within.early = Some((before.column, found));
                }
                open.push(Open {
                    node: event.span,
                    column,
                    brace: None,
                    closed: None,
                    deeper: false,
                    late: None,
                    early: None,
                });
            }
            Event::Children => open.last_mut()?.brace = Some(event.span),
            Event::End => {
                let node = open.pop()?;
                let end = event.span.end as usize;
                let last = node.brace.and_then(|_| source.get(..end)?.rfind('}'));
                let close = last.and_then(|at| column(source, at));
                if close.is_some() && close != node.column {
                    late = first(late, node.late);
                    early = first(early, node.early.map(|(_, found)| found));
                } else if doubt.is_none() {
                    doubt = node
                        .late
                        .filter(|found| found.sure)
                        .map(|found| Unbalanced {
                            sure: false,
                            ..found
                        });
                }
                let within = open.last_mut()?;
                // A `}` that stands further out than its node is that of
                // another, unless that one has its own.
                if let (Some(brace), Some(at)) = (node.brace, last)
                    && within.late.is_none()
                    && close.is_some()
                    && close < node.column
                {
                    within.late = Some(Unbalanced {
                        fault: Fault::Unclosed(brace),
                        node: ByteSpan::new(offset(at), offset(at + 1)),
                        sure: node.deeper,
                    });
                }
                within.closed = node.column.map(|column| Closed {
                    column,
                    node: node.node,
                    brace: last.map(|at| ByteSpan::new(offset(at), offset(at + 1))),
                });
            }
            Event::Entry(_) => {}
        }
    };
    if kind == ErrorKind::BlockAsNode {
        let before = open.pop()?.closed?;
        return before.brace.is_none().then_some(Unbalanced {
            fault: Fault::Unopened,
            node: before.node,
            sure: true,
        });
    }
    for left in open {
        late = first(late, left.late);
        early = first(early, left.early.map(|(_, found)| found));
    }
    match kind {
        ErrorKind::Unterminated(Construct::Children) => match late {
            Some(found) if found.sure => Some(found),
            Some(found) => doubt.or(Some(found)).filter(|_| indented),
            // Nothing stands against the block the parser names.
            None => None,
        },
        ErrorKind::UnmatchedClose => early,
        _ => None,
    }
}

/// What to say of a `{` that [`runs_into_brace`].
pub const BRACE_IN_WORD: &str =
    "this { opens a block, right after a word: a value that holds a brace is written in quotes";

/// Whether a `{` after `before` stands right after a value written without
/// quotes, as it does where the value was meant to hold it. After the name
/// of a node it opens the block of that.
pub fn runs_into_brace(before: &str) -> bool {
    let mut line = before.chars().rev().take_while(|ch| !is_newline(*ch));
    let last = line.next();
    let word = last.is_some_and(|ch| !ch.is_whitespace() && !matches!(ch, '"' | '{' | '}' | ';'));
    word && line
        .skip_while(|ch| !ch.is_whitespace())
        .any(|ch| !ch.is_whitespace())
}

/// The column, in characters, of what stands at `at`, where nothing but
/// white space stands before it on its line.
fn column(source: &str, at: usize) -> Option<usize> {
    let mut before = source.get(..at)?.chars().rev();
    let mut margin = 0;
    loop {
        match before.next() {
            Some(ch) if is_newline(ch) => return Some(margin),
            Some('\u{feff}') => return Some(margin),
            Some(ch) if ch.is_whitespace() => margin += 1,
            Some(_) => return None,
            None => return Some(margin),
        }
    }
}

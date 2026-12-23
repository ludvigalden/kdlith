//! Streaming KDL v2 parser (pull events, coordinates, fail-closed
//! limits) and writer. The parser derives from just-kdl and kdlite
//! (MIT OR Apache-2.0); attribution in src/NOTICE.md. [`tree`] keeps
//! what the event stream drops (comments, blank lines, slashdashed
//! text, spellings), for a formatter.
mod balance;
mod chars;
mod coords;
mod error;
mod event;
mod limits;
mod line;
mod number;
mod parse;
mod scan;
pub mod tree;
mod write;

pub use balance::{BRACE_IN_WORD, Fault, Unbalanced, runs_into_brace, unbalanced};
pub use chars::{is_disallowed, is_newline, is_space};
pub use coords::{Locator, locate};
pub use error::{Construct, ErrorKind, Limit, ParseError};
pub use event::{Entry, Event, Number, NumberKind, Radix, Spanned, Value};
pub use limits::Limits;
pub use line::{Commented, commented_entries, comments_out, line_end, past_annotation, quoted_end};
pub use number::is_number;
pub use parse::{Parser, arguments_ahead};
pub use write::{
    WriteDocument, WriteNode, WriteValue, is_bare_string, write_name, write_string, write_value,
};

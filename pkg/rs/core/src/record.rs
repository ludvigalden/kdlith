//! What a load asked of the filesystem, and what it was told: the tape a
//! compiled-schema cache entry carries, played back to prove that the
//! files the definition was compiled from still read as they did.
//!
//! A load reads through its backings ([`HostFs`] and the trees it opens)
//! and nothing else, and compiling is a function of what it read, so a
//! definition compiled once stands for every later load whose questions
//! get the same answers. The recorder wraps the backings a load reads
//! through and writes down each distinct question with its first answer;
//! a question answered twice in one load, differently, makes the tape
//! unusable. Playing a tape back asks each question again through the
//! backings the later load would read through and compares: a single
//! difference (a file changed, appeared or went away, a listing grew, a
//! link moved) and the entry is stale.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use kdlith_runtime::{DirEntry, EntryKind, FsError, FsErrorKind, HostFs, NormPath, SourceFs};
use sha2::{Digest, Sha256};

/// Which backing a question went to: the one the load's options name, or
/// this thread's default, which a few engine paths read directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Host {
    Reading,
    Default,
}

/// One question a load asked.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Query {
    Locate(Host, String),
    ReadFile(Host, String),
    ReadPrefix(Host, String, u64),
    FileKind(Host, String),
    FileSize(Host, String),
    FollowLink(Host, String),
    WorkingDir(Host),
    /// A question to the tree the host opened at `String`.
    Tree(Host, String, TreeQuery),
}

/// One question to a tree, by the path under its root.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TreeQuery {
    Read(String),
    Kind(String),
    List(String),
    Identity(String),
    Display(String),
    Size(String),
}

/// The answer a question got: compared, never used as a file's content,
/// so a read is held by its digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Path(Result<Vec<u8>, Fault>),
    Bytes(Result<[u8; 32], Fault>),
    Kind(Result<u8, Fault>),
    Size(Option<u64>),
    List(Result<Vec<(String, u8, bool)>, Fault>),
    MaybePath(Option<Vec<u8>>),
}

/// A failed answer, as the backing worded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    pub(crate) kind: u8,
    pub(crate) message: String,
}

/// The questions of one load, in the order first asked, with their
/// answers.
#[derive(Debug, Default)]
pub(crate) struct Tape {
    pub(crate) entries: Vec<(Query, Answer)>,
    seen: HashMap<Query, usize>,
    /// A question could not be written down (a path that is not
    /// UTF-8), or got two answers in one load.
    pub(crate) unusable: bool,
}

impl Tape {
    pub(crate) fn from_entries(entries: Vec<(Query, Answer)>) -> Self {
        Self {
            entries,
            seen: HashMap::new(),
            unusable: false,
        }
    }

    fn note(&mut self, query: Option<Query>, answer: Answer) {
        let Some(query) = query else {
            self.unusable = true;
            return;
        };
        match self.seen.get(&query) {
            Some(&at) => {
                if self.entries[at].1 != answer {
                    self.unusable = true;
                }
            }
            None => {
                self.seen.insert(query.clone(), self.entries.len());
                self.entries.push((query, answer));
            }
        }
    }

    /// Whether every question gets the answer it got: asked through
    /// `reading` (the backing the later load's options give) and
    /// `default` (this thread's default backing).
    pub(crate) fn holds(&self, reading: &Arc<dyn HostFs>, default: &Arc<dyn HostFs>) -> bool {
        let mut trees: HashMap<(Host, String), Arc<dyn SourceFs>> = HashMap::new();
        self.entries.iter().all(|(query, answer)| {
            let host = |which: Host| match which {
                Host::Reading => reading,
                Host::Default => default,
            };
            let now = match query {
                Query::Locate(which, path) => path_answer(&host(*which).locate(Path::new(path))),
                Query::ReadFile(which, path) => {
                    bytes_answer(&host(*which).read_file(Path::new(path)))
                }
                Query::ReadPrefix(which, path, max) => {
                    bytes_answer(&host(*which).read_file_prefix(Path::new(path), *max))
                }
                Query::FileKind(which, path) => {
                    kind_answer(&host(*which).file_kind(Path::new(path)))
                }
                Query::FileSize(which, path) => {
                    Answer::Size(host(*which).file_size(Path::new(path)))
                }
                Query::FollowLink(which, path) => {
                    path_answer(&host(*which).follow_link(Path::new(path)))
                }
                Query::WorkingDir(which) => maybe_path(host(*which).working_dir().as_deref()),
                Query::Tree(which, root, question) => {
                    let tree = trees
                        .entry((*which, root.clone()))
                        .or_insert_with(|| host(*which).tree(Path::new(root)));
                    let Some(answer) = ask_tree(tree.as_ref(), question) else {
                        return false;
                    };
                    answer
                }
            };
            now == *answer
        })
    }
}

/// A question to a tree, answered now; `None` when its path no longer
/// parses (it did when it was asked).
fn ask_tree(tree: &dyn SourceFs, question: &TreeQuery) -> Option<Answer> {
    let norm = |path: &str| NormPath::from_names(path).ok();
    Some(match question {
        TreeQuery::Read(path) => bytes_answer(&tree.read(&norm(path)?)),
        TreeQuery::Kind(path) => kind_answer(&tree.kind(&norm(path)?)),
        TreeQuery::List(path) => list_answer(&tree.list(&norm(path)?)),
        TreeQuery::Identity(path) => path_answer(&tree.identity(&norm(path)?)),
        TreeQuery::Display(path) => maybe_path(tree.display(&norm(path)?).as_deref()),
        TreeQuery::Size(path) => Answer::Size(tree.size(&norm(path)?)),
    })
}

fn fault(error: &FsError) -> Fault {
    Fault {
        kind: match error.kind {
            FsErrorKind::NotFound => 0,
            FsErrorKind::Outside => 1,
            _ => 2,
        },
        message: error.message.clone(),
    }
}

fn path_bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_encoded_bytes().to_vec()
}

fn path_answer(answer: &Result<PathBuf, FsError>) -> Answer {
    Answer::Path(answer.as_deref().map(path_bytes).map_err(fault))
}

fn maybe_path(answer: Option<&Path>) -> Answer {
    Answer::MaybePath(answer.map(path_bytes))
}

fn bytes_answer(answer: &Result<Vec<u8>, FsError>) -> Answer {
    Answer::Bytes(
        answer
            .as_deref()
            .map(|bytes| Sha256::digest(bytes).into())
            .map_err(fault),
    )
}

fn kind_code(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::File => 0,
        EntryKind::Dir => 1,
        EntryKind::Link => 2,
        _ => 3,
    }
}

fn kind_answer(answer: &Result<EntryKind, FsError>) -> Answer {
    Answer::Kind(answer.as_ref().map(|kind| kind_code(*kind)).map_err(fault))
}

fn list_answer(answer: &Result<Vec<DirEntry>, FsError>) -> Answer {
    Answer::List(
        answer
            .as_ref()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| (entry.name.clone(), kind_code(entry.kind), entry.lossy))
                    .collect()
            })
            .map_err(fault),
    )
}

/// The written form of a host path: only a UTF-8 path is played back.
fn spelled(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

/// A backing that answers as `inner` does and writes each question and
/// its answer on `tape`.
pub(crate) struct Recorder {
    inner: Arc<dyn HostFs>,
    host: Host,
    tape: Arc<Mutex<Tape>>,
}

impl Recorder {
    pub(crate) fn new(inner: Arc<dyn HostFs>, host: Host, tape: Arc<Mutex<Tape>>) -> Self {
        Self { inner, host, tape }
    }

    fn note(&self, query: Option<Query>, answer: Answer) {
        self.tape
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .note(query, answer);
    }
}

impl HostFs for Recorder {
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError> {
        let answer = self.inner.locate(path);
        let query = spelled(path).map(|path| Query::Locate(self.host, path));
        self.note(query, path_answer(&answer));
        answer
    }

    fn tree(&self, located: &Path) -> Arc<dyn SourceFs> {
        Arc::new(RecordedTree {
            inner: self.inner.tree(located),
            host: self.host,
            root: spelled(located),
            tape: Arc::clone(&self.tape),
        })
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        let answer = self.inner.read_file(path);
        let query = spelled(path).map(|path| Query::ReadFile(self.host, path));
        self.note(query, bytes_answer(&answer));
        answer
    }

    fn read_file_prefix(&self, path: &Path, max: u64) -> Result<Vec<u8>, FsError> {
        let answer = self.inner.read_file_prefix(path, max);
        let query = spelled(path).map(|path| Query::ReadPrefix(self.host, path, max));
        self.note(query, bytes_answer(&answer));
        answer
    }

    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError> {
        let answer = self.inner.file_kind(path);
        let query = spelled(path).map(|path| Query::FileKind(self.host, path));
        self.note(query, kind_answer(&answer));
        answer
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        let answer = self.inner.file_size(path);
        let query = spelled(path).map(|path| Query::FileSize(self.host, path));
        self.note(query, Answer::Size(answer));
        answer
    }

    fn follow_link(&self, path: &Path) -> Result<PathBuf, FsError> {
        let answer = self.inner.follow_link(path);
        let query = spelled(path).map(|path| Query::FollowLink(self.host, path));
        self.note(query, path_answer(&answer));
        answer
    }

    fn working_dir(&self) -> Option<PathBuf> {
        let answer = self.inner.working_dir();
        self.note(
            Some(Query::WorkingDir(self.host)),
            maybe_path(answer.as_deref()),
        );
        answer
    }
}

/// A tree a recorder opened: its questions go on the recorder's tape.
struct RecordedTree {
    inner: Arc<dyn SourceFs>,
    host: Host,
    /// The located path the tree was opened at; `None` when it is not
    /// UTF-8, and nothing asked of the tree can be played back.
    root: Option<String>,
    tape: Arc<Mutex<Tape>>,
}

impl RecordedTree {
    fn note(
        &self,
        question: impl FnOnce(String) -> TreeQuery,
        relative: &NormPath,
        answer: Answer,
    ) {
        let query = self.root.as_ref().map(|root| {
            Query::Tree(
                self.host,
                root.clone(),
                question(relative.as_str().to_owned()),
            )
        });
        self.tape
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .note(query, answer);
    }
}

impl SourceFs for RecordedTree {
    fn read(&self, relative: &NormPath) -> Result<Vec<u8>, FsError> {
        let answer = self.inner.read(relative);
        self.note(TreeQuery::Read, relative, bytes_answer(&answer));
        answer
    }

    fn kind(&self, relative: &NormPath) -> Result<EntryKind, FsError> {
        let answer = self.inner.kind(relative);
        self.note(TreeQuery::Kind, relative, kind_answer(&answer));
        answer
    }

    fn list(&self, relative: &NormPath) -> Result<Vec<DirEntry>, FsError> {
        let answer = self.inner.list(relative);
        self.note(TreeQuery::List, relative, list_answer(&answer));
        answer
    }

    fn identity(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        let answer = self.inner.identity(relative);
        self.note(TreeQuery::Identity, relative, path_answer(&answer));
        answer
    }

    fn display(&self, relative: &NormPath) -> Option<PathBuf> {
        let answer = self.inner.display(relative);
        self.note(TreeQuery::Display, relative, maybe_path(answer.as_deref()));
        answer
    }

    fn size(&self, relative: &NormPath) -> Option<u64> {
        let answer = self.inner.size(relative);
        self.note(TreeQuery::Size, relative, Answer::Size(answer));
        answer
    }
}

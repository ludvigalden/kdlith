//! The host behind a reading: one trait every callback form implements
//! (`ask`: a request's kind and payload in, its answer out), and the
//! engine's hooks built over it: a filesystem backing, context handlers,
//! a value resolver and a contribution resolver.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kdlith_core::engine::{ResolutionCall, Unresolvable, ValueResolver};
use kdlith_core::model::{ResolvedContribution, Value};
use kdlith_core::runtime::{
    ContributionPolicy, ContributionRecord, ContributionResolver, DirEntry, EntryKind, FsError,
    HandlerCall, HandlerEffect, HandlerFn, Handlers, HostFs, NormPath, SourceFs,
};

use crate::proto::{self, ANSWER_NOT_FOUND, ANSWER_OK, Answer};

/// Whoever answers the core's requests: the synchronous callback table,
/// the WebAssembly host's imports, or the pause/resume channel.
pub(crate) trait Host: Send + Sync {
    fn ask(&self, kind: u32, payload: &[u8]) -> Answer;
}

/// The first failure a hook could not report through the engine (a
/// context handler has no error to return): the reading ends with it.
#[derive(Clone, Default)]
pub(crate) struct Fault(Arc<Mutex<Option<String>>>);

impl Fault {
    pub(crate) fn set(&self, reason: String) {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        slot.get_or_insert(reason);
    }

    pub(crate) fn take(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

fn fs_error(answer: &Answer, path: &Path) -> FsError {
    if answer.status == ANSWER_NOT_FOUND {
        FsError::not_found(format!("{}: not found", path.display()))
    } else {
        FsError::other(format!("{}: {}", path.display(), answer.reason()))
    }
}

fn malformed(kind: &str, error: impl std::fmt::Display) -> FsError {
    FsError::other(format!("the host's {kind} answer is malformed: {error}"))
}

/// Every file a reading reads, asked of the host by its path.
pub(crate) struct HostBacking {
    host: Arc<dyn Host>,
}

impl HostBacking {
    pub(crate) fn new(host: Arc<dyn Host>) -> Self {
        Self { host }
    }

    fn read(&self, path: &Path, max: u64) -> Result<Vec<u8>, FsError> {
        let shown = path.to_string_lossy();
        let answer = self.host.ask(proto::READ, &proto::read(&shown, max));
        if answer.status != ANSWER_OK {
            return Err(fs_error(&answer, path));
        }
        Ok(answer.body)
    }

    fn stat(&self, path: &Path) -> Result<(EntryKind, Option<u64>), FsError> {
        let answer = self
            .host
            .ask(proto::STAT, &proto::path(&path.to_string_lossy()));
        if answer.status != ANSWER_OK {
            return Err(fs_error(&answer, path));
        }
        let (kind, size) = proto::stat_answer(&answer.body).map_err(|e| malformed("STAT", e))?;
        let kind = match kind {
            1 => EntryKind::File,
            2 => EntryKind::Dir,
            _ => EntryKind::Other,
        };
        Ok((kind, size))
    }

    fn list(&self, path: &Path) -> Result<Vec<DirEntry>, FsError> {
        let answer = self
            .host
            .ask(proto::LIST, &proto::path(&path.to_string_lossy()));
        if answer.status != ANSWER_OK {
            return Err(fs_error(&answer, path));
        }
        let entries = proto::list_answer(&answer.body).map_err(|e| malformed("LIST", e))?;
        Ok(entries
            .into_iter()
            .map(|(name, kind)| {
                let kind = match kind {
                    1 => EntryKind::File,
                    2 => EntryKind::Dir,
                    3 => EntryKind::Link,
                    _ => EntryKind::Other,
                };
                DirEntry::new(name, kind)
            })
            .collect())
    }
}

impl HostFs for HostBacking {
    fn locate(&self, path: &Path) -> Result<PathBuf, FsError> {
        let answer = self
            .host
            .ask(proto::LOCATE, &proto::path(&path.to_string_lossy()));
        match answer.status {
            ANSWER_OK => proto::text_answer(&answer.body)
                .map(PathBuf::from)
                .map_err(|e| malformed("LOCATE", e)),
            _ => Err(fs_error(&answer, path)),
        }
    }

    fn tree(&self, located: &Path) -> Arc<dyn SourceFs> {
        Arc::new(HostTree {
            backing: HostBacking::new(Arc::clone(&self.host)),
            root: located.to_path_buf(),
        })
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        self.read(path, 0)
    }

    fn read_file_prefix(&self, path: &Path, max: u64) -> Result<Vec<u8>, FsError> {
        let mut bytes = self.read(path, max.max(1))?;
        bytes.truncate(usize::try_from(max).unwrap_or(usize::MAX));
        Ok(bytes)
    }

    fn file_kind(&self, path: &Path) -> Result<EntryKind, FsError> {
        self.stat(path).map(|(kind, _)| kind)
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        self.stat(path).ok().and_then(|(_, size)| size)
    }
}

/// One directory the host located, as a tree: every path under it is
/// asked of the host joined to its root. Confinement against a link
/// leaving the tree is the host's: STAT follows links, and a host
/// answers NOT_FOUND or an error for one that leaves.
struct HostTree {
    backing: HostBacking,
    root: PathBuf,
}

impl HostTree {
    fn path(&self, relative: &NormPath) -> PathBuf {
        relative.under(&self.root)
    }
}

impl SourceFs for HostTree {
    fn read(&self, relative: &NormPath) -> Result<Vec<u8>, FsError> {
        self.backing.read(&self.path(relative), 0)
    }

    fn kind(&self, relative: &NormPath) -> Result<EntryKind, FsError> {
        self.backing
            .stat(&self.path(relative))
            .map(|(kind, _)| kind)
    }

    fn list(&self, relative: &NormPath) -> Result<Vec<DirEntry>, FsError> {
        self.backing.list(&self.path(relative))
    }

    fn identity(&self, relative: &NormPath) -> Result<PathBuf, FsError> {
        Ok(self.path(relative))
    }

    fn display(&self, relative: &NormPath) -> Option<PathBuf> {
        Some(self.path(relative))
    }

    fn size(&self, relative: &NormPath) -> Option<u64> {
        self.backing
            .stat(&self.path(relative))
            .ok()
            .and_then(|(_, size)| size)
    }
}

/// The context handlers `names`, each asking the host. A handler has no
/// error to return: an error answer, or a malformed one, is kept in
/// `fault` and ends the reading once it returns, and the handler
/// produces no effect.
pub(crate) fn handlers(names: &[String], host: Option<Arc<dyn Host>>, fault: &Fault) -> Handlers {
    let mut handlers = Handlers::new();
    for name in names {
        let host = host.clone();
        let fault = fault.clone();
        let handler: HandlerFn = Arc::new(move |call: &HandlerCall<'_>| -> Vec<HandlerEffect> {
            let Some(host) = &host else {
                fault.set(format!(
                    "the context handler {:?} needs the host, and no host answers",
                    call.handler
                ));
                return Vec::new();
            };
            let answer = host.ask(proto::HANDLER, &proto::handler(call));
            if answer.status != ANSWER_OK {
                fault.set(format!(
                    "the context handler {:?} failed: {}",
                    call.handler,
                    answer.reason()
                ));
                return Vec::new();
            }
            proto::handler_answer(&answer.body).unwrap_or_else(|error| {
                fault.set(format!(
                    "the context handler {:?} answered malformed effects: {error}",
                    call.handler
                ));
                Vec::new()
            })
        });
        handlers.install(name.clone(), handler);
    }
    handlers
}

/// Computed defaults asked of the host; its error answer is the
/// resolver's refusal, which the reading reports at the node
/// (`KDLITH-BND009`).
pub(crate) struct HostValues {
    pub(crate) host: Arc<dyn Host>,
}

impl ValueResolver for HostValues {
    fn resolve(&self, call: &ResolutionCall<'_>) -> Result<Value, Unresolvable> {
        let answer = self.host.ask(proto::VALUE, &proto::value_request(call));
        if answer.status != ANSWER_OK {
            return Err(Unresolvable::new(answer.reason()));
        }
        proto::value_answer(&answer.body)
            .map_err(|error| Unresolvable::new(format!("the host's value is malformed: {error}")))
    }
}

/// The contribution resolver the host registered under `name`; its
/// error answer is the resolver's refusal (`KDLITH-DLC010`).
pub(crate) struct HostContributions {
    pub(crate) name: String,
    pub(crate) host: Option<Arc<dyn Host>>,
}

impl ContributionResolver for HostContributions {
    fn name(&self) -> &str {
        &self.name
    }

    fn resolve(
        &self,
        policy: &ContributionPolicy,
        records: &[ContributionRecord],
    ) -> Result<Vec<ResolvedContribution>, String> {
        let Some(host) = &self.host else {
            return Err(format!(
                "the contribution resolver {:?} needs the host, and no host answers",
                self.name
            ));
        };
        let answer = host.ask(
            proto::CONTRIBUTIONS,
            &proto::contributions(&self.name, policy, records),
        );
        if answer.status != ANSWER_OK {
            return Err(answer.reason());
        }
        proto::contributions_answer(&answer.body)
            .map_err(|error| format!("the host's resolution is malformed: {error}"))
    }
}

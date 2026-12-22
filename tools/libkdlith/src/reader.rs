//! A reading: entry documents read under a schema, every item written
//! into `kdlith-wire/1` batches, in either callback form. The
//! synchronous form runs on the caller's thread and asks the callback
//! table; the pause/resume form runs the same reading on a thread the
//! core owns, which hands each batch and each request to the stepping
//! host over a channel and blocks while a request waits for its answer,
//! so a step costs no replay.

use std::path::PathBuf;
use std::sync::Arc;

use kdlith_core::diagnostic::Severity;
use kdlith_core::engine::wire::{WireOptions, WireWriter};
use kdlith_core::engine::{
    DataReader, Layered, LinkInputs, OutputPolicy, ReadOptions, Source, SourceTree, check_reading,
    link_reading,
};
use kdlith_core::model::Item;

use crate::error::{ERR_CANCELLED, ERR_HOST, ERR_READ};
use crate::host::{Fault, Host, HostBacking, HostContributions, HostValues, handlers};
use crate::schema::Schema;

pub(crate) const WIRE_SITES: u32 = 1;
pub(crate) const WIRE_ORIGINS: u32 = 1 << 1;
pub(crate) const WIRE_TEXTS: u32 = 1 << 3;
pub(crate) const WIRE_VALUE_SITES: u32 = 1 << 4;
pub(crate) const WIRE_LINKS: u32 = 1 << 8;
pub(crate) const SCOPE_COMPLETE: u32 = 1;
pub(crate) const READ_HOST_FS: u32 = 1;
pub(crate) const READ_HOST_VALUES: u32 = 1 << 1;
pub(crate) const READ_SECRETS: u32 = 1 << 2;

/// What a reader was asked to read, and how.
#[derive(Clone, Debug, Default)]
pub(crate) struct Plan {
    pub(crate) wire: u32,
    pub(crate) scope: u32,
    pub(crate) flags: u32,
    pub(crate) batch_bytes: usize,
    pub(crate) profiles: Vec<String>,
    pub(crate) root: Option<PathBuf>,
    pub(crate) sources: Vec<(String, PathBuf)>,
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) texts: Vec<Source>,
}

/// Why a reading did not end: a status and a message.
pub(crate) type Failure = (i32, String);

/// Run the reading `plan` describes under `schema`, every batch given
/// to `out` (which returns `false` to stop) and every request to
/// `host`. `Ok(true)` when any error diagnostic was among the items.
pub(crate) fn run(
    schema: &Schema,
    plan: &Plan,
    host: Option<Arc<dyn Host>>,
    out: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<bool, Failure> {
    let definition = schema.definition();
    let fault = Fault::default();
    let mut options = ReadOptions::new()
        .with_threads(1)
        .with_profiles(plan.profiles.iter().cloned());
    if let Some(root) = &plan.root {
        options = options.with_root(root.clone());
    }
    for (name, dir) in &plan.sources {
        options = options.with_source(name.clone(), SourceTree::dir(dir.clone()));
    }
    if plan.wire & WIRE_TEXTS != 0 {
        options = options.with_document_texts();
    }
    if plan.wire & WIRE_VALUE_SITES != 0 {
        options = options.with_value_sites();
    }
    if plan.flags & READ_SECRETS != 0 {
        options = options.with_output_policy(OutputPolicy::Emit);
    }
    if plan.flags & READ_HOST_FS != 0 {
        let Some(host) = &host else {
            return Err((
                ERR_HOST,
                "KDLITH_READ_HOST_FS needs a host to read files".to_owned(),
            ));
        };
        options = options.with_fs(Arc::new(HostBacking::new(Arc::clone(host))));
    }
    let mut reader =
        DataReader::with_handlers(definition, handlers(&schema.handlers, host.clone(), &fault));
    reader = match &schema.resolver {
        Some(name) => reader.with_contribution_resolver(Arc::new(HostContributions {
            name: name.clone(),
            host: host.clone(),
        })),
        None => reader.with_contribution_resolver(Arc::new(Layered)),
    };
    if plan.flags & READ_HOST_VALUES != 0 {
        let Some(host) = &host else {
            return Err((
                ERR_HOST,
                "KDLITH_READ_HOST_VALUES needs a host to answer".to_owned(),
            ));
        };
        reader = reader.with_resolver(Arc::new(HostValues {
            host: Arc::clone(host),
        }));
    }
    let mut wire = WireOptions::new();
    if plan.wire & WIRE_SITES != 0 {
        wire = wire.with_sites();
    }
    if plan.wire & WIRE_ORIGINS != 0 {
        wire = wire.with_origins();
    }
    if plan.wire & WIRE_TEXTS != 0 {
        wire = wire.with_texts();
    }
    if plan.wire & WIRE_VALUE_SITES != 0 {
        wire = wire.with_value_sites();
    }
    let mut writer = WireWriter::new(&schema.wire, wire);
    if plan.batch_bytes > 0 {
        writer = writer.with_batch_bytes(plan.batch_bytes);
    }
    let links = plan.wire & WIRE_LINKS != 0;
    let complete = plan.scope == SCOPE_COMPLETE;
    let linking = links || complete;
    let mut inputs = LinkInputs::new(definition);
    let mut stopped = false;
    let mut give = |writer: &mut WireWriter<'_>, stopped: &mut bool| {
        writer.take(&mut |batch| {
            if !*stopped && !out(batch) {
                *stopped = true;
            }
        });
    };
    let read = {
        let mut sink = |item: Item| {
            if stopped {
                return;
            }
            if linking {
                inputs.observe(&item);
            }
            writer.push(&item);
            if writer.is_full() {
                give(&mut writer, &mut stopped);
            }
        };
        if plan.texts.is_empty() {
            let entries: Vec<&std::path::Path> = plan.paths.iter().map(PathBuf::as_path).collect();
            reader.read(&entries, &options, &mut sink)
        } else {
            reader.read_sources(&plan.texts, &options, &mut sink)
        }
    };
    let mut failed = match read {
        Ok(failed) => failed,
        Err(error) => {
            give(&mut writer, &mut stopped);
            return Err((ERR_READ, error.to_string()));
        }
    };
    if linking && !stopped {
        let report = if links {
            link_reading(&inputs)
        } else {
            check_reading(&inputs)
        };
        if complete {
            for record in &report.diagnostics {
                failed |= record.severity == Severity::Error;
                writer.push(&Item::Diagnostic(Box::new(record.clone())));
            }
        }
        if links {
            writer.push_links(&report);
        }
    }
    give(&mut writer, &mut stopped);
    if let Some(reason) = fault.take() {
        return Err((ERR_HOST, reason));
    }
    if stopped {
        return Err((ERR_CANCELLED, "the host stopped the reading".to_owned()));
    }
    Ok(failed)
}

/// The pause/resume form, natively: the reading runs on a thread the
/// core owns and the stepping host drives it over channels.
#[cfg(not(target_family = "wasm"))]
pub(crate) mod stepping {
    use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
    use std::sync::{Arc, Mutex};

    use super::{Failure, Plan, run};
    use crate::error::ERR_INTERNAL;
    use crate::host::Host;
    use crate::proto::{self, Answer};
    use crate::schema::Schema;

    /// What the reading's thread hands the stepping host.
    pub(crate) enum Event {
        Batch(Vec<u8>),
        Need(Vec<u8>),
        Done(bool),
        Error(Failure),
    }

    /// How many batches the reading's thread may write ahead of the host
    /// taking them: it binds the next while the host decodes this one.
    const AHEAD: usize = 2;

    /// The host side of a stepped reading.
    pub(crate) struct Stepper {
        events: Receiver<Event>,
        answers: SyncSender<Answer>,
        recycle: SyncSender<Vec<u8>>,
        pub(crate) waiting: bool,
    }

    /// The reading's side of a request: send it, wait for the answer.
    struct ChannelHost {
        events: SyncSender<Event>,
        answers: Mutex<Receiver<Answer>>,
    }

    impl Host for ChannelHost {
        fn ask(&self, kind: u32, payload: &[u8]) -> Answer {
            // One request is in flight at a time: the reading binds on
            // one thread, and the lock holds the answer to its request.
            let answers = self
                .answers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self
                .events
                .send(Event::Need(proto::need(kind, payload)))
                .is_err()
            {
                return Answer::error("the reader was freed");
            }
            answers
                .recv()
                .unwrap_or_else(|_| Answer::error("the reader was freed"))
        }
    }

    impl Stepper {
        /// Start the reading on its own thread.
        pub(crate) fn start(schema: Arc<Schema>, plan: Plan) -> Result<Self, Failure> {
            let (events_tx, events) = sync_channel::<Event>(AHEAD);
            let (answers, answers_rx) = sync_channel::<Answer>(1);
            let (recycle, recycled) = sync_channel::<Vec<u8>>(AHEAD + 1);
            let host = ChannelHost {
                events: events_tx.clone(),
                answers: Mutex::new(answers_rx),
            };
            std::thread::Builder::new()
                .name("kdlith-reading".to_owned())
                .spawn(move || {
                    let host: Arc<dyn Host> = Arc::new(host);
                    let mut out = |batch: &[u8]| {
                        let mut buf = match recycled.try_recv() {
                            Ok(buf) => buf,
                            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                                Vec::with_capacity(batch.len())
                            }
                        };
                        buf.clear();
                        buf.extend_from_slice(batch);
                        events_tx.send(Event::Batch(buf)).is_ok()
                    };
                    let event = match run(&schema, &plan, Some(host), &mut out) {
                        Ok(failed) => Event::Done(failed),
                        Err(failure) => Event::Error(failure),
                    };
                    let _ = events_tx.send(event);
                })
                .map_err(|error| (ERR_INTERNAL, format!("cannot start the reading: {error}")))?;
            Ok(Self {
                events,
                answers,
                recycle,
                waiting: false,
            })
        }

        /// The next event, handing back the buffer the last one held.
        pub(crate) fn next(&mut self, spent: Vec<u8>) -> Event {
            if spent.capacity() > 0 {
                let _ = self.recycle.try_send(spent);
            }
            match self.events.recv() {
                Ok(event) => {
                    self.waiting = matches!(event, Event::Need(_));
                    event
                }
                Err(_) => Event::Error((ERR_INTERNAL, "the reading's thread ended".to_owned())),
            }
        }

        /// Answer the waiting request.
        pub(crate) fn answer(&mut self, answer: Answer) -> bool {
            self.waiting = false;
            self.answers.send(answer).is_ok()
        }
    }
}

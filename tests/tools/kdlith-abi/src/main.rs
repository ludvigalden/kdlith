//! Test tool: drives libkdlith, the reading core built as a shared
//! library, through its C ABI (`kdlith-abi/1`) in both callback forms
//! of `kdlith-callbacks/1`, over the scenarios under `<suite>/abi`.
//!
//!   kdlith-abi --abi-lib <libkdlith> --abi-suite <suite> [libtest flags...]
//!
//! Each scenario directory holds an `abi.json` (and no `scenario.json`,
//! so the fixture harness passes it by) naming its case and inputs; the
//! batches a reading gives are compared byte for byte with the goldens
//! `kdlith vet data --format wire` wrote for the same documents. Each
//! scenario runs in a child process of this tool, in the directory its
//! documents are named from, so a scenario that frees a reading midway
//! cannot take the others down with it.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use kdlith_shared::wire::Cursor;
use kdlith_shared::{
    Answer, Core, Error, Host, ReadOptions, Schema, SchemaSource, Step, request, status,
};
use libtest_mimic::{Arguments, Failed, Trial};
use serde_json::Value as Json;

struct Flags {
    lib: PathBuf,
    suite: PathBuf,
    child: Option<String>,
    rest: Vec<String>,
}

fn flags() -> Result<Flags, String> {
    let mut args = std::env::args();
    let mut rest = vec![args.next().unwrap_or_else(|| "kdlith-abi".to_owned())];
    let (mut lib, mut suite, mut child) = (None, None, None);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--abi-lib" => lib = Some(PathBuf::from(value("--abi-lib")?)),
            "--abi-suite" => suite = Some(PathBuf::from(value("--abi-suite")?)),
            "--abi-child" => child = Some(value("--abi-child")?),
            _ => rest.push(arg),
        }
    }
    let lib = lib.ok_or("--abi-lib <libkdlith> is required")?;
    let suite = suite.ok_or("--abi-suite <suite> is required")?;
    let absolute = |path: PathBuf| std::path::absolute(&path).unwrap_or(path);
    Ok(Flags {
        lib: absolute(lib),
        suite: absolute(suite),
        child,
        rest,
    })
}

fn main() -> ExitCode {
    let flags = match flags() {
        Ok(flags) => flags,
        Err(message) => {
            eprintln!("kdlith-abi: {message}");
            return ExitCode::from(2);
        }
    };
    if let Some(name) = &flags.child {
        return match scenario(&flags, name) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::from(1)
            }
        };
    }
    let mut names: Vec<String> = match std::fs::read_dir(flags.suite.join("abi")) {
        Ok(dir) => dir
            .flatten()
            .filter(|entry| entry.path().join("abi.json").is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(error) => {
            eprintln!("kdlith-abi: {}/abi: {error}", flags.suite.display());
            return ExitCode::from(2);
        }
    };
    names.sort();
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("kdlith-abi"));
    let trials = names
        .into_iter()
        .map(|name| {
            let (exe, lib, suite) = (exe.clone(), flags.lib.clone(), flags.suite.clone());
            Trial::test(format!("abi/{name}"), move || {
                let output = Command::new(&exe)
                    .arg("--abi-lib")
                    .arg(&lib)
                    .arg("--abi-suite")
                    .arg(&suite)
                    .arg("--abi-child")
                    .arg(&name)
                    .output()
                    .map_err(|error| Failed::from(format!("cannot run the scenario: {error}")))?;
                if output.status.success() {
                    Ok(())
                } else {
                    Err(Failed::from(format!(
                        "{} ({})",
                        String::from_utf8_lossy(&output.stderr).trim_end(),
                        output.status
                    )))
                }
            })
        })
        .collect();
    libtest_mimic::run(&Arguments::from_iter(flags.rest), trials).exit_code()
}

/// One scenario, in this (child) process.
fn scenario(flags: &Flags, name: &str) -> Result<(), String> {
    let dir = flags.suite.join("abi").join(name);
    let text = std::fs::read_to_string(dir.join("abi.json"))
        .map_err(|error| format!("{}/abi.json: {error}", dir.display()))?;
    let manifest: Json =
        serde_json::from_str(&text).map_err(|error| format!("abi.json: {error}"))?;
    let core = Core::open(&flags.lib).map_err(|error| format!("loading the core: {error}"))?;
    if core.abi_version() != kdlith_shared::ABI_VERSION {
        return Err(format!("the core speaks kdlith-abi/{}", core.abi_version()));
    }
    let run = Run {
        core,
        suite: flags.suite.clone(),
        manifest,
    };
    let _scratch = match run.text("dir") {
        Some(dir) if run.manifest.get("links").is_some() => Some(run.plant(dir)?),
        Some(dir) => {
            std::env::set_current_dir(run.suite.join(dir))
                .map_err(|error| format!("{dir}: {error}"))?;
            None
        }
        None => None,
    };
    match run.text("case") {
        Some("golden") => run.golden_case(),
        // An import through a link out of the tree: refused alike in
        // every form, as a host's error is.
        Some("host-error" | "link-escape") => run.host_error(),
        Some("abi-version") => run.abi_version(),
        Some("digest") => run.digest(),
        Some("free") => run.free(),
        Some("schema-texts") => run.schema_texts(),
        other => Err(format!("abi.json names no known case: {other:?}")),
    }
}

/// A scratch directory, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copy the files and directories under `from` to `to`.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

struct Run {
    core: &'static Core,
    suite: PathBuf,
    manifest: Json,
}

/// What a reading ended with: its bytes, whether it failed, or the
/// error that ended it.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    bytes: Vec<u8>,
    end: Result<bool, (i32, String)>,
}

/// How a reading's entries are added: by path, held in memory with no
/// place (`kdlith_reader_add_source`), or held in memory placed as a
/// file of its own directory (`kdlith_reader_add_source_in`).
#[derive(Clone, Copy)]
enum Held {
    Paths,
    Sources,
    Placed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Sync,
    Step,
}

impl Run {
    fn text(&self, key: &str) -> Option<&str> {
        self.manifest.get(key).and_then(Json::as_str)
    }

    fn list(&self, key: &str) -> Vec<String> {
        self.manifest
            .get(key)
            .and_then(Json::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Json::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Copy `dir` (under the suite) to a scratch directory, plant the
    /// scenario's `links` in the copy (each name pointing to the
    /// absolute path of a file under the suite, since the corpus holds
    /// no links) and move there. The directory is removed when the
    /// returned guard drops.
    fn plant(&self, dir: &str) -> Result<Scratch, String> {
        let scratch = std::env::temp_dir().join(format!("kdlith-abi-links-{}", std::process::id()));
        let tree = scratch.join("tree");
        copy_tree(&self.suite.join(dir), &tree).map_err(|error| format!("{dir}: {error}"))?;
        let links = self.manifest.get("links").and_then(Json::as_object);
        for (name, target) in links.into_iter().flatten() {
            let target = target
                .as_str()
                .ok_or_else(|| format!("links.{name} is not a path"))?;
            let target = std::fs::canonicalize(self.suite.join(target))
                .map_err(|error| format!("{target}: {error}"))?;
            std::os::unix::fs::symlink(&target, tree.join(name))
                .map_err(|error| format!("{name}: {error}"))?;
        }
        std::env::set_current_dir(&tree).map_err(|error| format!("{}: {error}", tree.display()))?;
        Ok(Scratch(scratch))
    }

    fn suite_path(&self, key: &str) -> Result<PathBuf, String> {
        self.text(key)
            .map(|path| self.suite.join(path))
            .ok_or_else(|| format!("abi.json has no {key}"))
    }

    /// The scenario's schema, opened by its path: its other entry
    /// documents (`schema-entries`) and the named sources its `$NAME/`
    /// imports address (`schema-sources`, each `NAME=DIR`), by suite path.
    fn schema(&self) -> Result<Schema, String> {
        let path = self.suite_path("schema")?;
        let handlers = self.list("handlers");
        let handlers: Vec<&str> = handlers.iter().map(String::as_str).collect();
        let entries: Vec<String> = self
            .list("schema-entries")
            .iter()
            .map(|entry| self.suite.join(entry).to_string_lossy().into_owned())
            .collect();
        let entries: Vec<&str> = entries.iter().map(String::as_str).collect();
        let named = self.named_sources()?;
        let sources: Vec<(&str, &Path)> = named
            .iter()
            .map(|(name, dir)| (name.as_str(), dir.as_path()))
            .collect();
        self.core
            .schema(&SchemaSource {
                path: Some(&path),
                entries: &entries,
                sources: &sources,
                handlers: &handlers,
                ..SchemaSource::default()
            })
            .map_err(|error| format!("opening the schema: {error} ({:?})", error.records()))
    }

    /// `schema-sources`: each `NAME=DIR`, the directory by suite path.
    fn named_sources(&self) -> Result<Vec<(String, PathBuf)>, String> {
        self.list("schema-sources")
            .iter()
            .map(|pair| {
                pair.split_once('=')
                    .map(|(name, dir)| (name.to_owned(), self.suite.join(dir)))
                    .ok_or_else(|| format!("schema-sources entry {pair:?} is not NAME=DIR"))
            })
            .collect()
    }

    fn options(&self, host_fs: bool) -> ReadOptions {
        let mut options = ReadOptions::default();
        for flag in self.list("wire") {
            options.wire |= match flag.as_str() {
                "sites" => ReadOptions::SITES,
                "origins" => ReadOptions::ORIGINS,
                "links" => ReadOptions::LINKS,
                "value-sites" => ReadOptions::VALUE_SITES,
                "texts" => ReadOptions::TEXTS,
                _ => 0,
            };
        }
        if self.text("scope") == Some("complete") {
            options.scope = ReadOptions::COMPLETE;
        }
        if host_fs {
            options.flags |= ReadOptions::HOST_FS;
        }
        options
    }

    fn golden(&self) -> Result<Vec<u8>, String> {
        let path = self.suite_path("golden")?;
        std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Read the scenario's entries under `schema` in `form`, the host
    /// answering every request.
    fn read(
        &self,
        schema: &Schema,
        options: &ReadOptions,
        form: Form,
        host: &mut DiskHost,
        held: Held,
    ) -> Result<Outcome, String> {
        let mut reader = schema.reader(options).map_err(|e| e.to_string())?;
        for entry in self.list("entries") {
            let text =
                || std::fs::read_to_string(&entry).map_err(|error| format!("{entry}: {error}"));
            let added = match held {
                Held::Paths => reader.add_path(Path::new(&entry)),
                Held::Sources => reader.add_source(&entry, &text()?),
                // Placed as a file of its own directory in the local
                // source, as `vet data --stdin-name ENTRY` places it.
                Held::Placed => {
                    let dir = Path::new(&entry)
                        .parent()
                        .map(|dir| dir.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    reader.add_source_in(&entry, &text()?, "", &dir)
                }
            };
            added.map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::new();
        let end = match form {
            Form::Sync => reader.read(Some(host), &mut |batch| {
                bytes.extend_from_slice(batch);
                true
            }),
            Form::Step => loop {
                match reader.step() {
                    Ok(Step::Batch(batch)) => bytes.extend_from_slice(batch),
                    Ok(Step::Need { kind, payload }) => {
                        let answer = host.answer(kind, payload);
                        reader.answer(&answer).map_err(|e| e.to_string())?;
                    }
                    Ok(Step::Done { failed }) => break Ok(failed),
                    Err(error) => break Err(error),
                }
            },
        };
        Ok(Outcome {
            bytes,
            end: end.map_err(
                |Error {
                     status, message, ..
                 }| (status, message),
            ),
        })
    }

    fn forms(&self) -> Vec<String> {
        let forms = self.list("forms");
        if forms.is_empty() {
            ["sync", "step", "sync-host-fs", "step-host-fs"]
                .map(str::to_owned)
                .to_vec()
        } else {
            forms
        }
    }

    fn form(&self, schema: &Schema, name: &str, host: &mut DiskHost) -> Result<Outcome, String> {
        let (form, host_fs, held) = match name {
            "sync" => (Form::Sync, false, Held::Paths),
            "step" => (Form::Step, false, Held::Paths),
            "sync-host-fs" => (Form::Sync, true, Held::Paths),
            "step-host-fs" => (Form::Step, true, Held::Paths),
            "sync-sources" => (Form::Sync, false, Held::Sources),
            "step-sources" => (Form::Step, false, Held::Sources),
            "sync-placed" => (Form::Sync, false, Held::Placed),
            "step-placed" => (Form::Step, false, Held::Placed),
            "sync-placed-host-fs" => (Form::Sync, true, Held::Placed),
            other => return Err(format!("unknown form {other}")),
        };
        self.read(schema, &self.options(host_fs), form, host, held)
    }

    /// Every form's batches are the golden's, byte for byte.
    fn golden_case(&self) -> Result<(), String> {
        let schema = self.schema()?;
        let golden = self.golden()?;
        let failed = self
            .manifest
            .get("failed")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        for form in self.forms() {
            let mut host = DiskHost::default();
            let outcome = self.form(&schema, &form, &mut host)?;
            if outcome.end != Ok(failed) {
                return Err(format!("{form}: the reading ended {:?}", outcome.end));
            }
            same(&form, &outcome.bytes, &golden)?;
            let texts = document_texts(&outcome.bytes)?;
            println!(
                "{form}: {} bytes equal, {} requests, {texts} document texts as on disk",
                golden.len(),
                host.asked
            );
        }
        Ok(())
    }

    /// The host answers an error: every form ends as the scenario pins,
    /// the same in both.
    fn host_error(&self) -> Result<(), String> {
        let schema = self.schema()?;
        let expect = self.manifest.get("expect").cloned().unwrap_or(Json::Null);
        let mut outcomes = Vec::new();
        for form in self.forms() {
            let mut host = DiskHost {
                fail: self.list("fail"),
                ..DiskHost::default()
            };
            let outcome = self.form(&schema, &form, &mut host)?;
            if let Some(code) = expect.get("status").and_then(Json::as_i64) {
                match &outcome.end {
                    Err((status, message)) if i64::from(*status) == code => {
                        if let Some(text) = expect.get("message-contains").and_then(Json::as_str)
                            && !message.contains(text)
                        {
                            return Err(format!("{form}: the message {message:?} lacks {text:?}"));
                        }
                    }
                    other => return Err(format!("{form}: expected status {code}, got {other:?}")),
                }
            }
            if let Some(failed) = expect.get("failed").and_then(Json::as_bool)
                && outcome.end != Ok(failed)
            {
                return Err(format!(
                    "{form}: expected failed={failed}, got {:?}",
                    outcome.end
                ));
            }
            if let Some(text) = expect.get("diagnostic-contains").and_then(Json::as_str) {
                let records = kdlith_shared::diagnostics_of(&outcome.bytes);
                if !records
                    .iter()
                    .any(|record| record.to_string().contains(text))
                {
                    return Err(format!("{form}: no diagnostic holds {text:?}: {records:?}"));
                }
            }
            println!("{form}: {:?}, {} bytes", outcome.end, outcome.bytes.len());
            outcomes.push((form, outcome));
        }
        for pair in outcomes.windows(2) {
            if pair[0].1 != pair[1].1 {
                return Err(format!(
                    "{} and {} end differently: {:?} and {:?}",
                    pair[0].0, pair[1].0, pair[0].1.end, pair[1].1.end
                ));
            }
        }
        Ok(())
    }

    /// A host built against another ABI or callbacks version is
    /// refused before anything else is read.
    fn abi_version(&self) -> Result<(), String> {
        type Open = unsafe extern "C" fn(*const u32, *mut *mut u8) -> i32;
        type ReaderNew = unsafe extern "C" fn(*const u8, *const u32, *mut *mut u8) -> i32;
        type Read = unsafe extern "C" fn(*mut u8, *const u32, *const u8, *mut u8) -> i32;
        type ReaderFree = unsafe extern "C" fn(*mut u8);
        type SchemaFree = unsafe extern "C" fn(*mut u8);
        let open: Open = self.symbol("kdlith_schema_open")?;
        let next = kdlith_shared::ABI_VERSION + 1;
        // Only the structure's first two words are read before the
        // version refuses it: a newer host's structure may be larger.
        let options = [next, 8u32];
        let mut out: *mut u8 = std::ptr::null_mut();
        // SAFETY: the export's signature; the header is readable.
        let status = unsafe { open(options.as_ptr(), &mut out) };
        self.refused(
            "kdlith_schema_open",
            status,
            status::ABI,
            &format!("kdlith-abi/{next}"),
        )?;
        if !out.is_null() {
            return Err("kdlith_schema_open set a schema it refused".to_owned());
        }
        // A reader's options, and a callback table, of another version.
        let raw: *const u8 = self.raw_schema()?;
        let reader_new: ReaderNew = self.symbol("kdlith_reader_new")?;
        let read_options = [next, 8u32];
        // SAFETY: as above.
        let status = unsafe { reader_new(raw, read_options.as_ptr(), &mut out) };
        self.refused(
            "kdlith_reader_new",
            status,
            status::ABI,
            &format!("kdlith-abi/{next}"),
        )?;
        // SAFETY: as above, with no options: the defaults.
        let status = unsafe { reader_new(raw, std::ptr::null(), &mut out) };
        if status != status::OK || out.is_null() {
            return Err(format!("kdlith_reader_new without options: {status}"));
        }
        let read: Read = self.symbol("kdlith_read")?;
        let callbacks = [kdlith_shared::CALLBACKS_VERSION + 1, 8u32];
        // SAFETY: as above.
        let status = unsafe {
            read(
                out,
                callbacks.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        };
        let next_callbacks = format!("kdlith-callbacks/{}", kdlith_shared::CALLBACKS_VERSION + 1);
        self.refused("kdlith_read", status, status::CALLBACK, &next_callbacks)?;
        let reader_free: ReaderFree = self.symbol("kdlith_reader_free")?;
        let schema_free: SchemaFree = self.symbol("kdlith_schema_free")?;
        // SAFETY: the reader and the schema made above, each freed once;
        // the reader holds the schema until it is freed.
        unsafe {
            schema_free(raw.cast_mut());
            reader_free(out);
        }
        println!("abi: kdlith-abi/{next} and {next_callbacks} refused");
        Ok(())
    }

    fn symbol<F: Copy>(&self, name: &str) -> Result<F, String> {
        let address = self
            .core
            .symbol(name)
            .ok_or_else(|| format!("the core exports no {name}"))?;
        assert_eq!(size_of::<F>(), size_of::<*const u8>());
        // SAFETY: F is the export's function pointer type, as kdlith.h
        // declares it.
        Ok(unsafe { std::mem::transmute_copy(&address) })
    }

    /// The scenario's schema, opened through the export itself.
    fn raw_schema(&self) -> Result<*const u8, String> {
        type Open = unsafe extern "C" fn(*const u8, *mut *mut u8) -> i32;
        let open: Open = self.symbol("kdlith_schema_open")?;
        let path = self.suite_path("schema")?;
        let path = path.to_string_lossy().into_owned();
        // kdlith_schema_options, as kdlith.h lays it out.
        #[repr(C)]
        struct Str {
            ptr: *const u8,
            len: usize,
        }
        #[repr(C)]
        struct Options {
            abi: u32,
            size: u32,
            flags: u32,
            reserved: u32,
            name: Str,
            text: Str,
            imports: *const u8,
            imports_len: usize,
            path: Str,
            digest: u64,
            handlers: *const u8,
            handlers_len: usize,
            resolver: Str,
            cache_dir: Str,
            callbacks: *const u8,
            entries: *const u8,
            entries_len: usize,
            sources: *const u8,
            sources_len: usize,
        }
        let none = || Str {
            ptr: std::ptr::null(),
            len: 0,
        };
        let options = Options {
            abi: kdlith_shared::ABI_VERSION,
            size: size_of::<Options>() as u32,
            flags: 0,
            reserved: 0,
            name: none(),
            text: none(),
            imports: std::ptr::null(),
            imports_len: 0,
            path: Str {
                ptr: path.as_ptr(),
                len: path.len(),
            },
            digest: 0,
            handlers: std::ptr::null(),
            handlers_len: 0,
            resolver: none(),
            cache_dir: none(),
            callbacks: std::ptr::null(),
            entries: std::ptr::null(),
            entries_len: 0,
            sources: std::ptr::null(),
            sources_len: 0,
        };
        let mut out: *mut u8 = std::ptr::null_mut();
        // SAFETY: the export's signature; the options live for the call.
        let status = unsafe { open((&raw const options).cast(), &mut out) };
        if status != status::OK {
            return Err(format!("opening the schema raw: status {status}"));
        }
        Ok(out)
    }

    fn refused(&self, call: &str, status: i32, wanted: i32, text: &str) -> Result<(), String> {
        if status != wanted {
            return Err(format!("{call} returned {status}, not {wanted}"));
        }
        type LastError = unsafe extern "C" fn(*mut *const u8, *mut usize) -> i32;
        let last: LastError = self.symbol("kdlith_last_error")?;
        let (mut message, mut len) = (std::ptr::null(), 0usize);
        // SAFETY: the export's signature; the out pointers are writable.
        let last_status = unsafe { last(&mut message, &mut len) };
        // SAFETY: borrowed until the next call on this thread.
        let message = unsafe { std::slice::from_raw_parts(message, len) };
        let message = String::from_utf8_lossy(message);
        if last_status != wanted || !message.contains(text) {
            return Err(format!(
                "{call}: the last error is {last_status} {message:?}, wanted {wanted} naming {text:?}"
            ));
        }
        Ok(())
    }

    /// A schema compiled to another digest than the host expects is
    /// refused; the expected one opens.
    fn digest(&self) -> Result<(), String> {
        let path = self.suite_path("schema")?;
        let expected = self
            .text("digest")
            .and_then(|text| u64::from_str_radix(text, 16).ok())
            .ok_or("abi.json has no hex digest")?;
        let open = |digest: u64| {
            self.core.schema(&SchemaSource {
                path: Some(&path),
                digest: Some(digest),
                ..SchemaSource::default()
            })
        };
        let schema = open(expected).map_err(|error| format!("the expected digest: {error}"))?;
        if schema.digest() != expected {
            return Err(format!("the schema's digest is {:016x}", schema.digest()));
        }
        match open(expected ^ 1) {
            Err(error) if error.status == status::DIGEST => {
                if !error.message.contains(&format!("{expected:016x}")) {
                    return Err(format!("the refusal does not name the digest: {error}"));
                }
                println!("digest: {}", error.message);
                Ok(())
            }
            Err(error) => Err(format!("another digest: {} {error}", error.status)),
            Ok(_) => Err("another digest opened".to_owned()),
        }
    }

    /// A reading freed midway (waiting on a request, or after a batch)
    /// or stopped by its host ends without harm: the next reading under
    /// the same schema is the golden's.
    fn free(&self) -> Result<(), String> {
        let schema = self.schema()?;
        let golden = self.golden()?;
        let entries = self.list("entries");
        let add = |reader: &mut kdlith_shared::Reader<'_>| {
            for entry in &entries {
                reader
                    .add_path(Path::new(entry))
                    .map_err(|e| e.to_string())?;
            }
            Ok::<(), String>(())
        };
        // Freed while a request waits for its answer.
        let mut reader = schema
            .reader(&self.options(true))
            .map_err(|e| e.to_string())?;
        add(&mut reader)?;
        match reader.step().map_err(|e| e.to_string())? {
            Step::Need { .. } => {}
            other => return Err(format!("the first step is {other:?}, not a request")),
        }
        drop(reader);
        // Freed after its first batch.
        let mut reader = schema
            .reader(&self.options(false))
            .map_err(|e| e.to_string())?;
        add(&mut reader)?;
        match reader.step().map_err(|e| e.to_string())? {
            Step::Batch(_) => {}
            other => return Err(format!("the first step is {other:?}, not a batch")),
        }
        drop(reader);
        // Freed before its first step.
        let mut reader = schema
            .reader(&self.options(false))
            .map_err(|e| e.to_string())?;
        add(&mut reader)?;
        drop(reader);
        // Stopped by its host after the first batch.
        let mut reader = schema
            .reader(&self.options(false))
            .map_err(|e| e.to_string())?;
        add(&mut reader)?;
        let mut batches = 0;
        match reader.read(None, &mut |_| {
            batches += 1;
            false
        }) {
            Err(error) if error.status == status::CANCELLED && batches == 1 => {}
            other => return Err(format!("a stopped reading ended {other:?} after {batches}")),
        }
        // A second reading of a reader is refused.
        match reader.read(None, &mut |_| true) {
            Err(error) if error.status == status::STATE => {}
            other => return Err(format!("a second reading ended {other:?}")),
        }
        drop(reader);
        // The schema still reads, in both forms.
        for form in [Form::Sync, Form::Step] {
            let outcome = self.read(
                &schema,
                &self.options(false),
                form,
                &mut DiskHost::default(),
                Held::Paths,
            )?;
            same("after", &outcome.bytes, &golden)?;
        }
        println!("free: four readings ended early, the next two equal the golden");
        Ok(())
    }

    /// A schema opened from its texts (the main one and the others by
    /// the names its imports spell, `$NAME/PATH` read from the named
    /// source's directory; the other entries by those names) compiles to
    /// the digest the same schema opened by path does, and reads the same.
    fn schema_texts(&self) -> Result<(), String> {
        let by_path = self.schema()?;
        let main = self.text("main").ok_or("abi.json has no main")?;
        let named = self.named_sources()?;
        let read = |name: &str| {
            let path = match name.strip_prefix('$').and_then(|rest| rest.split_once('/')) {
                Some((source, rest)) => named
                    .iter()
                    .find(|(one, _)| one == source)
                    .map(|(_, dir)| dir.join(rest))
                    .ok_or_else(|| format!("no schema-sources entry names {source}"))?,
                None => self.suite_path("texts")?.join(name),
            };
            std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
        };
        let main_text = read(main)?;
        let names = self.list("imports");
        let mut texts = Vec::new();
        for name in &names {
            texts.push(read(name)?);
        }
        let imports: Vec<(&str, &str)> = names
            .iter()
            .map(String::as_str)
            .zip(texts.iter().map(String::as_str))
            .collect();
        let entries = self.list("text-entries");
        let entries: Vec<&str> = entries.iter().map(String::as_str).collect();
        let by_text = self
            .core
            .schema(&SchemaSource {
                name: main,
                text: &main_text,
                imports: &imports,
                entries: &entries,
                digest: Some(by_path.digest()),
                ..SchemaSource::default()
            })
            .map_err(|error| format!("opening the texts: {error} {:?}", error.records()))?;
        if let Some(digest) = self.text("digest")
            && format!("{:016x}", by_text.digest()) != digest
        {
            return Err(format!("the texts compiled to {:016x}", by_text.digest()));
        }
        let mut host = DiskHost::default();
        let one = self.read(
            &by_path,
            &self.options(false),
            Form::Sync,
            &mut host,
            Held::Paths,
        )?;
        let other = self.read(
            &by_text,
            &self.options(false),
            Form::Step,
            &mut host,
            Held::Paths,
        )?;
        if one.end != Ok(false) {
            return Err(format!("the reading ended {:?}", one.end));
        }
        same("texts", &other.bytes, &one.bytes)?;
        println!(
            "schema-texts: digest {:016x}, {} bytes equal",
            by_text.digest(),
            one.bytes.len()
        );
        Ok(())
    }
}

fn same(label: &str, got: &[u8], want: &[u8]) -> Result<(), String> {
    if got == want {
        return Ok(());
    }
    let at = got.iter().zip(want).take_while(|(a, b)| a == b).count();
    if let Some(dump) = std::env::var_os("KDLITH_ABI_DUMP") {
        let _ = std::fs::write(dump, got);
    }
    Err(format!(
        "{label}: {} bytes differ from the golden's {} at byte {at}",
        got.len(),
        want.len()
    ))
}

fn put_u(buf: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        buf.push((value as u8) | 0x80);
        value >>= 7;
    }
    buf.push(value as u8);
}

fn put_str(buf: &mut Vec<u8>, text: &str) {
    put_u(buf, text.len() as u64);
    buf.extend_from_slice(text.as_bytes());
}

/// A host over this process's filesystem, with the built-in
/// `copy-fields` handler; the request kinds named in `fail` answer an
/// error instead.
#[derive(Default)]
struct DiskHost {
    fail: Vec<String>,
    asked: usize,
}

impl DiskHost {
    fn serve(&mut self, kind: u32, payload: &[u8]) -> Result<Answer, String> {
        let mut c = Cursor::new(payload);
        let name = match kind {
            request::LOCATE => "locate",
            request::READ => "read",
            request::STAT => "stat",
            request::LIST => "list",
            request::HANDLER => "handler",
            request::VALUE => "value",
            _ => "contributions",
        };
        if self.fail.iter().any(|fail| fail == name) {
            return Ok(Answer::error(&format!("the host refuses to {name}")));
        }
        Ok(match kind {
            // The real path, as the native host locates it.
            request::LOCATE => {
                let path = c.str().map_err(|e| e.to_string())?;
                match std::fs::canonicalize(path) {
                    Ok(real) => {
                        let mut body = Vec::new();
                        put_str(&mut body, &real.to_string_lossy());
                        Answer::ok(body)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Answer::not_found()
                    }
                    Err(error) => Answer::error(&error.to_string()),
                }
            }
            request::READ => {
                let path = c.str().map_err(|e| e.to_string())?;
                let max = c.u().map_err(|e| e.to_string())?;
                match std::fs::read(path) {
                    Ok(mut bytes) => {
                        if max > 0 {
                            bytes.truncate(usize::try_from(max).unwrap_or(usize::MAX));
                        }
                        Answer::ok(bytes)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Answer::not_found()
                    }
                    Err(error) => Answer::error(&error.to_string()),
                }
            }
            request::STAT => {
                let path = c.str().map_err(|e| e.to_string())?;
                match std::fs::metadata(path) {
                    Ok(meta) => {
                        let mut body = vec![if meta.is_file() {
                            1
                        } else if meta.is_dir() {
                            2
                        } else {
                            3
                        }];
                        put_u(&mut body, meta.len() + 1);
                        Answer::ok(body)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Answer::not_found()
                    }
                    Err(error) => Answer::error(&error.to_string()),
                }
            }
            request::LIST => {
                let path = c.str().map_err(|e| e.to_string())?;
                let mut entries: Vec<(String, u8)> = std::fs::read_dir(path)
                    .map_err(|error| error.to_string())?
                    .flatten()
                    .map(|entry| {
                        let kind = match entry.file_type() {
                            Ok(t) if t.is_symlink() => 3,
                            Ok(t) if t.is_file() => 1,
                            Ok(t) if t.is_dir() => 2,
                            _ => 4,
                        };
                        (entry.file_name().to_string_lossy().into_owned(), kind)
                    })
                    .collect();
                entries.sort();
                let mut body = Vec::new();
                put_u(&mut body, entries.len() as u64);
                for (name, kind) in entries {
                    put_str(&mut body, &name);
                    body.push(kind);
                }
                Answer::ok(body)
            }
            // copy-fields: set each slot the node's fields name.
            request::HANDLER => {
                let handler = c.str().map_err(|e| e.to_string())?;
                if handler != "copy-fields" {
                    return Ok(Answer::error(&format!("no handler {handler}")));
                }
                let _node = c.str().map_err(|e| e.to_string())?;
                let _target = c.byte().map_err(|e| e.to_string())?;
                let count = c.u().map_err(|e| e.to_string())?;
                let mut body = Vec::new();
                put_u(&mut body, count);
                for _ in 0..count {
                    let name = c.str().map_err(|e| e.to_string())?;
                    let before = c.rest();
                    c.value().map_err(|e| e.to_string())?;
                    let raw = &before[..before.len() - c.rest().len()];
                    body.push(0);
                    put_str(&mut body, name);
                    body.extend_from_slice(raw);
                }
                Answer::ok(body)
            }
            other => Answer::error(&format!("the test host answers no request {other}")),
        })
    }
}

impl Host for DiskHost {
    fn answer(&mut self, kind: u32, payload: &[u8]) -> Answer {
        self.asked += 1;
        self.serve(kind, payload)
            .unwrap_or_else(|reason| Answer::error(&format!("malformed request: {reason}")))
    }
}

/// Decode each document item of `bytes` with the Rust shared backend's
/// decoder; where a batch carries texts (`FLAG_TEXTS`), each document's
/// text must be its file's, read from the scenario's directory. How many
/// texts were judged.
fn document_texts(mut bytes: &[u8]) -> Result<usize, String> {
    use kdlith_shared::wire::{Batch, FLAG_TEXTS, document, kind};
    let mut judged = 0;
    while !bytes.is_empty() {
        let (batch, rest) = Batch::split(bytes).map_err(|error| error.to_string())?;
        for item in batch.items() {
            let (item, body) = item.map_err(|error| error.to_string())?;
            if item != kind::DOCUMENT {
                continue;
            }
            let decoded = document(body, batch.flags).map_err(|error| error.to_string())?;
            if batch.flags & FLAG_TEXTS == 0 {
                if decoded.text.is_some() {
                    return Err(format!("{}: a text without FLAG_TEXTS", decoded.path));
                }
                continue;
            }
            let want = std::fs::read_to_string(&decoded.path)
                .map_err(|error| format!("{}: {error}", decoded.path))?;
            if decoded.text.as_deref() != Some(want.as_str()) {
                return Err(format!(
                    "{}: the document's text is not its file's",
                    decoded.path
                ));
            }
            judged += 1;
        }
        bytes = rest;
    }
    Ok(judged)
}

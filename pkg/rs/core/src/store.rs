//! A compiled-schema cache entry on disk: the image of a compiled
//! definition with the tape that proves it current, behind a header that
//! names the build that wrote it and the key it answers, and a checksum.
//!
//! ```text
//! magic        "KDLITHSC"
//! container    u32 LE                  (ENTRY_FORMAT)
//! build        u32 LE length, bytes    (the core's build identity)
//! key          32 bytes                (the load's key)
//! tape         u64 LE length, bytes
//! image        u64 LE length, bytes    (Definition::to_image)
//! checksum     32 bytes                (SHA-256 of everything before)
//! ```
//!
//! The format is internal: it is read only by the build that wrote it,
//! and an entry that is not whole, not this build's, or not for its key
//! is refused, never trusted. An entry is written to a file of its own
//! and renamed into place, so a reader sees a whole entry or none.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::record::{Answer, Fault, Host, Query, Tape, TreeQuery};

const MAGIC: &[u8; 8] = b"KDLITHSC";

/// The container's own number, raised when this layout changes.
const ENTRY_FORMAT: u32 = 1;

/// Why a stored entry was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// The file could not be read.
    Unreadable,
    /// The bytes are not a whole entry: truncated, damaged, or of
    /// another container format.
    Corrupt,
    /// A whole entry written by another build of the core.
    OtherBuild,
    /// A whole entry of this build for another key.
    OtherKey,
    /// The definition's image does not read in this build's layout.
    Image,
    /// A file the definition was compiled from reads differently now.
    Stale,
}

impl Refusal {
    pub fn name(self) -> &'static str {
        match self {
            Refusal::Unreadable => "unreadable",
            Refusal::Corrupt => "corrupt",
            Refusal::OtherBuild => "other-build",
            Refusal::OtherKey => "other-key",
            Refusal::Image => "image",
            Refusal::Stale => "stale",
        }
    }
}

/// An entry read whole: the tape and the image, still to be checked.
pub(crate) struct Stored {
    pub(crate) tape: Tape,
    pub(crate) image: Vec<u8>,
}

/// Where the entry for `key` lives under `dir`: one directory per build,
/// so another build's entries are never opened, and a host clearing
/// what earlier builds left removes whole directories.
pub(crate) fn entry_path(dir: &Path, build: &str, key: &[u8; 32]) -> PathBuf {
    dir.join(build).join(format!("{}.kdlc", hex(key)))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Read the entry at `path`; `Ok(None)` when there is none.
pub(crate) fn read(path: &Path, build: &str, key: &[u8; 32]) -> Result<Option<Stored>, Refusal> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Refusal::Unreadable),
    };
    decode(&bytes, build, key).map(Some)
}

fn decode(bytes: &[u8], build: &str, key: &[u8; 32]) -> Result<Stored, Refusal> {
    let Some(body_len) = bytes.len().checked_sub(32) else {
        return Err(Refusal::Corrupt);
    };
    let (body, checksum) = bytes.split_at(body_len);
    if Sha256::digest(body).as_slice() != checksum {
        return Err(Refusal::Corrupt);
    }
    let mut cursor = Cursor { bytes: body, at: 0 };
    let corrupt = |_| Refusal::Corrupt;
    if cursor.take(8).map_err(corrupt)? != MAGIC {
        return Err(Refusal::Corrupt);
    }
    if cursor.u32().map_err(corrupt)? != ENTRY_FORMAT {
        return Err(Refusal::Corrupt);
    }
    let len = cursor.u32().map_err(corrupt)? as usize;
    if cursor.take(len).map_err(corrupt)? != build.as_bytes() {
        return Err(Refusal::OtherBuild);
    }
    if cursor.take(32).map_err(corrupt)? != key {
        return Err(Refusal::OtherKey);
    }
    let tape_len = usize::try_from(cursor.u64().map_err(corrupt)?).map_err(|_| Refusal::Corrupt)?;
    let tape_bytes = cursor.take(tape_len).map_err(corrupt)?;
    let image_len =
        usize::try_from(cursor.u64().map_err(corrupt)?).map_err(|_| Refusal::Corrupt)?;
    let image = cursor.take(image_len).map_err(corrupt)?.to_vec();
    if cursor.at != body.len() {
        return Err(Refusal::Corrupt);
    }
    let tape = decode_tape(tape_bytes).ok_or(Refusal::Corrupt)?;
    Ok(Stored { tape, image })
}

/// Write the entry for `key` at `path`, whole or not at all.
pub(crate) fn write(
    path: &Path,
    build: &str,
    key: &[u8; 32],
    tape: &Tape,
    image: &[u8],
) -> std::io::Result<()> {
    let tape_bytes = encode_tape(tape);
    let mut body = Vec::with_capacity(64 + build.len() + tape_bytes.len() + image.len());
    body.extend_from_slice(MAGIC);
    body.extend_from_slice(&ENTRY_FORMAT.to_le_bytes());
    let build_len = u32::try_from(build.len()).map_err(std::io::Error::other)?;
    body.extend_from_slice(&build_len.to_le_bytes());
    body.extend_from_slice(build.as_bytes());
    body.extend_from_slice(key);
    body.extend_from_slice(&(tape_bytes.len() as u64).to_le_bytes());
    body.extend_from_slice(&tape_bytes);
    body.extend_from_slice(&(image.len() as u64).to_le_bytes());
    body.extend_from_slice(image);
    let checksum = Sha256::digest(&body);
    let Some(parent) = path.parent() else {
        return Err(std::io::Error::other("an entry path has a directory"));
    };
    fs::create_dir_all(parent)?;
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let staged = parent.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = fs::File::create(&staged)?;
        file.write_all(&body)?;
        file.write_all(&checksum)?;
        file.sync_all()?;
        fs::rename(&staged, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written
}

/// Remove the directories of every build but `build` under `dir`, and
/// say how many went.
pub(crate) fn prune(dir: &Path, build: &str) -> std::io::Result<usize> {
    let mut removed = 0;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_str() == Some(build) || !entry.file_type()?.is_dir() {
            continue;
        }
        if is_build_name(&entry.file_name().to_string_lossy()) {
            fs::remove_dir_all(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Whether a directory name is one a build identity spells: the cache
/// removes only what it could have written.
fn is_build_name(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct Cursor<'b> {
    bytes: &'b [u8],
    at: usize,
}

impl<'b> Cursor<'b> {
    fn take(&mut self, len: usize) -> Result<&'b [u8], ()> {
        let end = self.at.checked_add(len).ok_or(())?;
        let taken = self.bytes.get(self.at..end).ok_or(())?;
        self.at = end;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, ()> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, ()> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, ()> {
        let bytes = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(array))
    }

    fn blob(&mut self) -> Result<&'b [u8], ()> {
        let len = usize::try_from(self.u64()?).map_err(|_| ())?;
        self.take(len)
    }

    fn string(&mut self) -> Result<String, ()> {
        String::from_utf8(self.blob()?.to_vec()).map_err(|_| ())
    }

    fn flag(&mut self) -> Result<bool, ()> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(()),
        }
    }
}

#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn byte(&mut self, byte: u8) {
        self.0.push(byte);
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn blob(&mut self, bytes: &[u8]) {
        self.u64(bytes.len() as u64);
        self.0.extend_from_slice(bytes);
    }

    fn flag(&mut self, flag: bool) {
        self.byte(u8::from(flag));
    }
}

fn encode_tape(tape: &Tape) -> Vec<u8> {
    let mut out = Out::default();
    out.u64(tape.entries.len() as u64);
    for (query, answer) in &tape.entries {
        encode_query(&mut out, query);
        encode_answer(&mut out, answer);
    }
    out.0
}

fn decode_tape(bytes: &[u8]) -> Option<Tape> {
    let mut cursor = Cursor { bytes, at: 0 };
    let count = usize::try_from(cursor.u64().ok()?).ok()?;
    // Each entry takes more than a byte: a count past that is damage.
    if count > bytes.len() {
        return None;
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let query = decode_query(&mut cursor).ok()?;
        let answer = decode_answer(&mut cursor).ok()?;
        entries.push((query, answer));
    }
    (cursor.at == bytes.len()).then(|| Tape::from_entries(entries))
}

fn host_code(host: Host) -> u8 {
    match host {
        Host::Reading => 0,
        Host::Default => 1,
    }
}

fn host_of(code: u8) -> Result<Host, ()> {
    match code {
        0 => Ok(Host::Reading),
        1 => Ok(Host::Default),
        _ => Err(()),
    }
}

fn encode_query(out: &mut Out, query: &Query) {
    match query {
        Query::Locate(host, path) => {
            out.byte(0);
            out.byte(host_code(*host));
            out.blob(path.as_bytes());
        }
        Query::ReadFile(host, path) => {
            out.byte(1);
            out.byte(host_code(*host));
            out.blob(path.as_bytes());
        }
        Query::ReadPrefix(host, path, max) => {
            out.byte(2);
            out.byte(host_code(*host));
            out.blob(path.as_bytes());
            out.u64(*max);
        }
        Query::FileKind(host, path) => {
            out.byte(3);
            out.byte(host_code(*host));
            out.blob(path.as_bytes());
        }
        Query::FileSize(host, path) => {
            out.byte(4);
            out.byte(host_code(*host));
            out.blob(path.as_bytes());
        }
        Query::FollowLink(host, path) => {
            out.byte(5);
            out.byte(host_code(*host));
            out.blob(path.as_bytes());
        }
        Query::WorkingDir(host) => {
            out.byte(6);
            out.byte(host_code(*host));
        }
        Query::Tree(host, root, question) => {
            out.byte(7);
            out.byte(host_code(*host));
            out.blob(root.as_bytes());
            let (tag, path) = match question {
                TreeQuery::Read(path) => (0, path),
                TreeQuery::Kind(path) => (1, path),
                TreeQuery::List(path) => (2, path),
                TreeQuery::Identity(path) => (3, path),
                TreeQuery::Display(path) => (4, path),
                TreeQuery::Size(path) => (5, path),
            };
            out.byte(tag);
            out.blob(path.as_bytes());
        }
    }
}

fn decode_query(cursor: &mut Cursor<'_>) -> Result<Query, ()> {
    let tag = cursor.byte()?;
    let host = host_of(cursor.byte()?)?;
    Ok(match tag {
        0 => Query::Locate(host, cursor.string()?),
        1 => Query::ReadFile(host, cursor.string()?),
        2 => Query::ReadPrefix(host, cursor.string()?, cursor.u64()?),
        3 => Query::FileKind(host, cursor.string()?),
        4 => Query::FileSize(host, cursor.string()?),
        5 => Query::FollowLink(host, cursor.string()?),
        6 => Query::WorkingDir(host),
        7 => {
            let root = cursor.string()?;
            let question = match cursor.byte()? {
                0 => TreeQuery::Read(cursor.string()?),
                1 => TreeQuery::Kind(cursor.string()?),
                2 => TreeQuery::List(cursor.string()?),
                3 => TreeQuery::Identity(cursor.string()?),
                4 => TreeQuery::Display(cursor.string()?),
                5 => TreeQuery::Size(cursor.string()?),
                _ => return Err(()),
            };
            Query::Tree(host, root, question)
        }
        _ => return Err(()),
    })
}

fn encode_fault(out: &mut Out, fault: &Fault) {
    out.byte(fault.kind);
    out.blob(fault.message.as_bytes());
}

fn decode_fault(cursor: &mut Cursor<'_>) -> Result<Fault, ()> {
    Ok(Fault {
        kind: cursor.byte()?,
        message: cursor.string()?,
    })
}

fn encode_result<T>(out: &mut Out, result: &Result<T, Fault>, ok: impl FnOnce(&mut Out, &T)) {
    match result {
        Ok(value) => {
            out.byte(0);
            ok(out, value);
        }
        Err(fault) => {
            out.byte(1);
            encode_fault(out, fault);
        }
    }
}

fn decode_result<'b, T>(
    cursor: &mut Cursor<'b>,
    ok: impl FnOnce(&mut Cursor<'b>) -> Result<T, ()>,
) -> Result<Result<T, Fault>, ()> {
    match cursor.byte()? {
        0 => Ok(Ok(ok(cursor)?)),
        1 => Ok(Err(decode_fault(cursor)?)),
        _ => Err(()),
    }
}

fn encode_answer(out: &mut Out, answer: &Answer) {
    match answer {
        Answer::Path(result) => {
            out.byte(0);
            encode_result(out, result, |out, path| out.blob(path));
        }
        Answer::Bytes(result) => {
            out.byte(1);
            encode_result(out, result, |out, digest| out.0.extend_from_slice(digest));
        }
        Answer::Kind(result) => {
            out.byte(2);
            encode_result(out, result, |out, kind| out.byte(*kind));
        }
        Answer::Size(size) => {
            out.byte(3);
            out.flag(size.is_some());
            if let Some(size) = size {
                out.u64(*size);
            }
        }
        Answer::List(result) => {
            out.byte(4);
            encode_result(out, result, |out, entries| {
                out.u64(entries.len() as u64);
                for (name, kind, lossy) in entries {
                    out.blob(name.as_bytes());
                    out.byte(*kind);
                    out.flag(*lossy);
                }
            });
        }
        Answer::MaybePath(path) => {
            out.byte(5);
            out.flag(path.is_some());
            if let Some(path) = path {
                out.blob(path);
            }
        }
    }
}

fn decode_answer(cursor: &mut Cursor<'_>) -> Result<Answer, ()> {
    Ok(match cursor.byte()? {
        0 => Answer::Path(decode_result(cursor, |cursor| Ok(cursor.blob()?.to_vec()))?),
        1 => Answer::Bytes(decode_result(cursor, |cursor| {
            let mut digest = [0u8; 32];
            digest.copy_from_slice(cursor.take(32)?);
            Ok(digest)
        })?),
        2 => Answer::Kind(decode_result(cursor, Cursor::byte)?),
        3 => Answer::Size(if cursor.flag()? {
            Some(cursor.u64()?)
        } else {
            None
        }),
        4 => Answer::List(decode_result(cursor, |cursor| {
            let count = usize::try_from(cursor.u64()?).map_err(|_| ())?;
            if count > cursor.bytes.len() {
                return Err(());
            }
            let mut entries = Vec::with_capacity(count);
            for _ in 0..count {
                entries.push((cursor.string()?, cursor.byte()?, cursor.flag()?));
            }
            Ok(entries)
        })?),
        5 => Answer::MaybePath(if cursor.flag()? {
            Some(cursor.blob()?.to_vec())
        } else {
            None
        }),
        _ => return Err(()),
    })
}

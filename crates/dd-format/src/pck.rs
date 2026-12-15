//! Reader for Godot 3 `.pck` archives.
//!
//! Both `Dungeondraft.pck` and `.dungeondraft_pack` asset packs use this
//! container. Layout (all little-endian):
//!
//! ```text
//! "GDPC" | u32 pack_version | u32 major | u32 minor | u32 patch | u32 reserved[16]
//! u32 file_count
//! file_count x { u32 path_len | path (NUL padded) | u64 offset | u64 size | md5[16] }
//! ```
//!
//! Offsets are absolute from the start of the file.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

use crate::Error;

const MAGIC: &[u8; 4] = b"GDPC";
const RES_PREFIX: &str = "res://";

/// Sanity cap so a corrupt header can't make us allocate gigabytes.
const MAX_PATH_LEN: u32 = 4096;

/// No asset is anywhere near this big; an entry that claims to be is
/// corrupt, and isn't worth allocating for.
const MAX_ENTRY_SIZE: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl std::fmt::Display for EngineVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// Full path as stored, e.g. `res://textures/objects/chair.png`.
    pub path: String,
    pub offset: u64,
    pub size: u64,
    pub md5: [u8; 16],
}

#[derive(Debug)]
pub struct Pck {
    file: File,
    file_path: PathBuf,
    pub pack_version: u32,
    pub engine: EngineVersion,
    entries: Vec<Entry>,
    by_path: HashMap<String, usize>,
}

/// The start of a pack: its versions and how many entries its index lists,
/// leaving `r` at the first of them.
fn read_header(r: &mut impl Read) -> Result<(u32, EngineVersion, u32), Error> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(Error::BadMagic { expected: "GDPC" });
    }
    let pack_version = read_u32(r)?;
    if pack_version != 1 {
        return Err(Error::UnsupportedPackVersion(pack_version));
    }
    let engine = EngineVersion {
        major: read_u32(r)?,
        minor: read_u32(r)?,
        patch: read_u32(r)?,
    };
    let mut reserved = [0u8; 16 * 4];
    r.read_exact(&mut reserved)?;
    let count = read_u32(r)?;
    Ok((pack_version, engine, count))
}

/// The next entry of a pack's index, which must lie within a file
/// `file_len` long.
fn read_index_entry(r: &mut impl Read, file_len: u64) -> Result<Entry, Error> {
    let path_len = read_u32(r)?;
    if path_len > MAX_PATH_LEN {
        return Err(Error::Corrupt(format!("path length {path_len} too large")));
    }
    let mut raw = vec![0u8; path_len as usize];
    r.read_exact(&mut raw)?;
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    raw.truncate(end);
    let path =
        String::from_utf8(raw).map_err(|_| Error::Corrupt("entry path is not UTF-8".into()))?;
    let offset = read_u64(r)?;
    let size = read_u64(r)?;
    let mut md5 = [0u8; 16];
    r.read_exact(&mut md5)?;
    if offset.checked_add(size).is_none_or(|end| end > file_len) {
        return Err(Error::Corrupt(format!(
            "entry {path} extends past end of file"
        )));
    }
    Ok(Entry {
        path,
        offset,
        size,
        md5,
    })
}

/// Reads all of `entry` from `file`.
fn read_whole(file: &File, entry: &Entry) -> Result<Vec<u8>, Error> {
    if entry.size > MAX_ENTRY_SIZE {
        return Err(Error::Corrupt(format!(
            "entry {} is {} bytes, too big to be an asset",
            entry.path, entry.size
        )));
    }
    let mut buf = vec![0u8; entry.size as usize];
    read_exact_at(file, &mut buf, entry.offset)?;
    Ok(buf)
}

impl Pck {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let file_path = path.as_ref().to_path_buf();
        let file = File::open(&file_path)?;
        let file_len = file.metadata()?.len();
        let mut r = BufReader::new(&file);
        let (pack_version, engine, count) = read_header(&mut r)?;
        let mut entries = Vec::with_capacity(count.min(1 << 16) as usize);
        for _ in 0..count {
            entries.push(read_index_entry(&mut r, file_len)?);
        }
        drop(r);

        let by_path = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.path.clone(), i))
            .collect();
        Ok(Self {
            file,
            file_path,
            pack_version,
            engine,
            entries,
            by_path,
        })
    }

    /// The contents of the first entry whose path `wanted` picks, reading
    /// the index only as far as that entry. For finding one small file
    /// (such as an asset pack's `pack.json`, which packs list near the
    /// start) without reading an index of hundreds of thousands of entries.
    pub fn read_first(
        path: impl AsRef<Path>,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let file = File::open(path.as_ref())?;
        let file_len = file.metadata()?.len();
        let mut r = BufReader::new(&file);
        let (_, _, count) = read_header(&mut r)?;
        for _ in 0..count {
            let entry = read_index_entry(&mut r, file_len)?;
            if wanted(&entry.path) {
                return read_whole(&file, &entry).map(Some);
            }
        }
        Ok(None)
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Looks up an entry. Accepts paths with or without the `res://` prefix.
    pub fn entry(&self, path: &str) -> Option<&Entry> {
        let idx = match path.strip_prefix(RES_PREFIX) {
            Some(_) => self.by_path.get(path),
            None => self.by_path.get(&format!("{RES_PREFIX}{path}")),
        };
        idx.map(|&i| &self.entries[i])
    }

    pub fn contains(&self, path: &str) -> bool {
        self.entry(path).is_some()
    }

    pub fn read_entry(&self, entry: &Entry) -> Result<Vec<u8>, Error> {
        read_whole(&self.file, entry)
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        let entry = self
            .entry(path)
            .ok_or_else(|| Error::NotFound(path.to_string()))?;
        self.read_entry(entry)
    }
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// Positioned read that doesn't move a shared cursor, so many threads can
/// read from one `Pck` at once (thumbnail loading will want this).
#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// Builds a minimal v1 PCK in memory. Used by tests across the crate.
    pub(crate) fn build_pck(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut header = Vec::new();
        header.extend_from_slice(MAGIC);
        for v in [1u32, 3, 4, 2] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        header.extend_from_slice(&[0u8; 64]);
        header.extend_from_slice(&(files.len() as u32).to_le_bytes());

        // Index size is needed up front to compute absolute data offsets.
        let index_len: usize = files
            .iter()
            .map(|(p, _)| 4 + padded(p.len()) + 8 + 8 + 16)
            .sum();
        let mut offset = (header.len() + index_len) as u64;
        let mut index = Vec::new();
        for (path, data) in files {
            let mut p = path.as_bytes().to_vec();
            p.resize(padded(p.len()), 0);
            index.extend_from_slice(&(p.len() as u32).to_le_bytes());
            index.extend_from_slice(&p);
            index.extend_from_slice(&offset.to_le_bytes());
            index.extend_from_slice(&(data.len() as u64).to_le_bytes());
            index.extend_from_slice(&[0u8; 16]);
            offset += data.len() as u64;
        }
        let mut out = header;
        out.extend(index);
        for (_, data) in files {
            out.extend_from_slice(data);
        }
        out
    }

    fn padded(n: usize) -> usize {
        n.next_multiple_of(4)
    }

    pub(crate) fn write_temp(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dd-format-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        File::create(&path).unwrap().write_all(bytes).unwrap();
        path
    }

    #[test]
    fn reads_index_and_contents() {
        let bytes = build_pck(&[
            ("res://pack.json", b"{\"name\":\"x\"}"),
            ("res://textures/a.png", b"abc"),
        ]);
        let path = write_temp("basic.pck", &bytes);
        let pck = Pck::open(&path).unwrap();

        assert_eq!(
            pck.engine,
            EngineVersion {
                major: 3,
                minor: 4,
                patch: 2
            }
        );
        assert_eq!(pck.entries().len(), 2);
        assert_eq!(pck.read("res://pack.json").unwrap(), b"{\"name\":\"x\"}");
        assert_eq!(pck.read("textures/a.png").unwrap(), b"abc");
        assert!(matches!(pck.read("missing"), Err(Error::NotFound(_))));
    }

    #[test]
    fn rejects_bad_magic() {
        let path = write_temp("bad.pck", b"NOPE0000000000000000");
        assert!(matches!(Pck::open(&path), Err(Error::BadMagic { .. })));
    }

    #[test]
    fn rejects_entry_past_eof() {
        let mut bytes = build_pck(&[("res://a", b"abc")]);
        bytes.truncate(bytes.len() - 1);
        let path = write_temp("trunc.pck", &bytes);
        assert!(matches!(Pck::open(&path), Err(Error::Corrupt(_))));
    }
}

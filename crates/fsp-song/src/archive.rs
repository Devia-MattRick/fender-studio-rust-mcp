//! Byte-exact `.song` ZIP archive reader and Copy-on-Write writer.
//!
//! Preserves exact ZIP entry order, per-entry [`CompressionMethod`] (`Stored` vs `Deflated`),
//! and UTF-8 BOMs (`0xEF 0xBB 0xBF`). All disk writes pass through [`StagingContext`].

use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use fsp_core::error::{FspError, Result};
use fsp_core::staging::StagingContext;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// UTF-8 Byte Order Mark bytes (`U+FEFF`).
pub const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// A single entry inside a `.song` ZIP archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Forward-slash relative path inside the archive (e.g. `Song/song.xml`).
    pub name: String,
    /// Raw uncompressed entry bytes (including any leading BOM).
    pub data: Vec<u8>,
    /// Original ZIP compression method (`Stored` or `Deflated`).
    pub method: CompressionMethod,
}

/// Controls whether writing a `.song` archive may overwrite an existing file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Never overwrite an existing destination file.
    CreateNew,
    /// Back up an existing destination to `<file>.bak` before atomically replacing it.
    OverwriteWithBackup,
}

/// Result of committing a [`SongArchive`] to disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteOutcome {
    /// Final committed `.song` path.
    pub path: PathBuf,
    /// Backup `.song.bak` path if an existing file was backed up.
    pub backup: Option<PathBuf>,
}

/// In-memory representation of a Studio Pro `.song` ZIP archive.
#[derive(Debug, Clone, Default)]
pub struct SongArchive {
    entries: Vec<ArchiveEntry>,
}

impl SongArchive {
    /// Open and read a `.song` archive from disk.
    pub fn open(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).map_err(|err| {
            FspError::io(
                format!("failed to read song archive {}", path.display()),
                err,
            )
        })?;
        tracing::debug!(path = %path.display(), bytes = bytes.len(), "opened song archive");
        Self::from_bytes(&bytes)
    }

    /// Decode a `.song` archive from raw ZIP bytes, preserving entry order and compression methods.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let cursor = Cursor::new(bytes);
        let mut archive = ZipArchive::new(cursor).map_err(|err| {
            FspError::validation(format!("invalid .song zip archive: {err}")).with_source(err)
        })?;

        let mut entries = Vec::with_capacity(archive.len());
        for idx in 0..archive.len() {
            let mut file = archive.by_index(idx).map_err(|err| {
                FspError::validation(format!("failed to read zip entry #{idx}: {err}"))
                    .with_source(err)
            })?;
            let name = file
                .name()
                .map_err(|err| {
                    FspError::validation(format!("invalid zip entry name #{idx}: {err}"))
                        .with_source(err)
                })?
                .into_owned();
            let method = file.compression();
            let mut data = Vec::new();
            file.read_to_end(&mut data).map_err(|err| {
                FspError::io(format!("failed to decompress zip entry '{name}'"), err)
            })?;
            entries.push(ArchiveEntry { name, data, method });
        }

        Ok(Self { entries })
    }

    /// Returns all entries in exact archive order.
    pub fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }

    /// Iterates over entry names in exact archive order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// Returns `true` if the archive contains an entry with the given name.
    pub fn has(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| entry.name == name)
    }

    /// Returns the raw uncompressed bytes of an entry, if present.
    pub fn raw(&self, name: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.data.as_slice())
    }

    /// Returns the UTF-8 text of an entry, preserving any leading UTF-8 BOM (`\u{FEFF}`).
    pub fn text(&self, name: &str) -> Result<Option<String>> {
        let Some(bytes) = self.raw(name) else {
            return Ok(None);
        };
        let text = String::from_utf8(bytes.to_vec()).map_err(|err| {
            FspError::validation(format!("entry '{name}' is not valid utf-8: {err}"))
                .with_source(err)
        })?;
        Ok(Some(text))
    }

    /// Returns `true` if `bytes` begins with a UTF-8 BOM.
    pub fn has_utf8_bom(bytes: &[u8]) -> bool {
        bytes.starts_with(&UTF8_BOM)
    }

    /// Replaces the raw bytes of an existing entry, preserving its order and compression method.
    pub fn set_bytes(&mut self, name: &str, data: Vec<u8>) -> Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.name == name)
            .ok_or_else(|| FspError::not_found(format!("entry '{name}' not found in archive")))?;
        entry.data = data;
        Ok(())
    }

    /// Replaces the UTF-8 text of an existing entry, preserving any original UTF-8 BOM,
    /// entry order, and compression method.
    pub fn set_text(&mut self, name: &str, text: &str) -> Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.name == name)
            .ok_or_else(|| FspError::not_found(format!("entry '{name}' not found in archive")))?;

        let had_bom = Self::has_utf8_bom(&entry.data);
        let mut out = Vec::with_capacity(text.len() + if had_bom { UTF8_BOM.len() } else { 0 });
        if had_bom && !text.starts_with('\u{FEFF}') {
            out.extend_from_slice(&UTF8_BOM);
        }
        out.extend_from_slice(text.as_bytes());
        entry.data = out;
        Ok(())
    }

    /// Updates an existing entry in place (preserving order and compression method) or appends
    /// a new entry at the end of the archive.
    pub fn upsert_entry(
        &mut self,
        name: impl Into<String>,
        data: Vec<u8>,
        method: CompressionMethod,
    ) {
        let name = name.into();
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.name == name) {
            entry.data = data;
        } else {
            self.entries.push(ArchiveEntry { name, data, method });
        }
    }

    /// Inserts or replaces an entry using default Deflate compression.
    pub fn upsert_deflated(&mut self, name: impl Into<String>, data: Vec<u8>) {
        self.upsert_entry(name, data, CompressionMethod::Deflated);
    }

    /// Serializes the archive back to ZIP bytes preserving exact entry order and compression methods.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for entry in &self.entries {
            let options = SimpleFileOptions::default().compression_method(entry.method);
            writer.start_file(&entry.name, options).map_err(|err| {
                FspError::internal(format!("failed to start zip entry '{}': {err}", entry.name))
                    .with_source(err)
            })?;
            writer.write_all(&entry.data).map_err(|err| {
                FspError::io(format!("failed to write zip entry '{}'", entry.name), err)
            })?;
        }
        let cursor = writer.finish().map_err(|err| {
            FspError::internal(format!("failed to finalize zip archive: {err}")).with_source(err)
        })?;
        Ok(cursor.into_inner())
    }

    /// Copy-on-Write commit to `dest` via [`StagingContext`].
    ///
    /// With [`WriteMode::CreateNew`], refuses to overwrite an existing file.
    /// With [`WriteMode::OverwriteWithBackup`], backs up an existing file to `<dest>.bak`
    /// before atomically promoting the newly staged `.song`.
    pub fn write_to(&self, dest: &Path, mode: WriteMode) -> Result<WriteOutcome> {
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| {
                FspError::validation(format!(
                    "destination path '{}' has no parent directory",
                    dest.display()
                ))
            })?;
        let dest_name = dest.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
            FspError::validation(format!(
                "destination path '{}' has no valid utf-8 filename",
                dest.display()
            ))
        })?;
        StagingContext::validate_relative_name(dest_name)?;

        let backup = if dest.exists() {
            match mode {
                WriteMode::CreateNew => {
                    return Err(FspError::validation(format!(
                        "refusing to overwrite existing song '{}'",
                        dest.display()
                    ))
                    .with_hint(
                        "choose a new output path or request overwrite with .song.bak backup",
                    ));
                }
                WriteMode::OverwriteWithBackup => {
                    let backup_name = format!("{dest_name}.bak");
                    let backup_path = parent.join(&backup_name);
                    let existing_bytes = fs::read(dest).map_err(|err| {
                        FspError::io(
                            format!(
                                "failed to read existing song '{}' for backup",
                                dest.display()
                            ),
                            err,
                        )
                    })?;
                    let backup_ctx = StagingContext::create(parent)?;
                    backup_ctx.write_bytes(&backup_name, &existing_bytes)?;
                    let committed_backup = backup_ctx.commit_file(&backup_name, &backup_name)?;
                    debug_assert_eq!(committed_backup, backup_path);
                    Some(committed_backup)
                }
            }
        } else {
            None
        };

        let zip_bytes = self.to_bytes()?;
        let staged_name = format!("{dest_name}.staged");
        let ctx = StagingContext::create(parent)?;
        ctx.write_bytes(&staged_name, &zip_bytes)?;
        let committed = ctx.commit_file(&staged_name, dest_name)?;

        tracing::debug!(
            path = %committed.display(),
            backup = ?backup,
            entries = self.entries.len(),
            "committed song archive"
        );

        Ok(WriteOutcome {
            path: committed,
            backup,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{SongArchive, UTF8_BOM, WriteMode};
    use zip::CompressionMethod;

    #[test]
    fn preserves_entry_order_compression_method_and_bom() {
        let mut archive = SongArchive::default();
        let mut xml_with_bom = UTF8_BOM.to_vec();
        xml_with_bom.extend_from_slice(b"<?xml version=\"1.0\"?><Song/>");

        archive.upsert_entry(
            "mimetype",
            b"application/x-song".to_vec(),
            CompressionMethod::Stored,
        );
        archive.upsert_entry("Song/song.xml", xml_with_bom, CompressionMethod::Deflated);
        archive.upsert_entry("notes.txt", b"hello".to_vec(), CompressionMethod::Stored);

        let bytes = archive.to_bytes().unwrap();
        let mut reopened = SongArchive::from_bytes(&bytes).unwrap();

        let names: Vec<&str> = reopened.names().collect();
        assert_eq!(names, vec!["mimetype", "Song/song.xml", "notes.txt"]);
        assert_eq!(reopened.entries()[0].method, CompressionMethod::Stored);
        assert_eq!(reopened.entries()[1].method, CompressionMethod::Deflated);
        assert_eq!(reopened.entries()[2].method, CompressionMethod::Stored);
        assert!(SongArchive::has_utf8_bom(
            reopened.raw("Song/song.xml").unwrap()
        ));

        // Updating text without a leading BOM in the input string still preserves the original BOM.
        reopened
            .set_text(
                "Song/song.xml",
                "<?xml version=\"1.0\"?><Song updated=\"1\"/>",
            )
            .unwrap();
        assert!(SongArchive::has_utf8_bom(
            reopened.raw("Song/song.xml").unwrap()
        ));
        let roundtripped = SongArchive::from_bytes(&reopened.to_bytes().unwrap()).unwrap();
        let names2: Vec<&str> = roundtripped.names().collect();
        assert_eq!(names2, vec!["mimetype", "Song/song.xml", "notes.txt"]);
        assert_eq!(
            roundtripped.entries()[1].method,
            CompressionMethod::Deflated
        );
        assert!(SongArchive::has_utf8_bom(
            roundtripped.raw("Song/song.xml").unwrap()
        ));
    }

    #[test]
    fn cow_refuses_overwrite_without_backup_and_creates_bak_when_requested() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("Demo.song");

        let mut v1 = SongArchive::default();
        v1.upsert_entry("notes.txt", b"v1".to_vec(), CompressionMethod::Deflated);
        let out1 = v1.write_to(&dest, WriteMode::CreateNew).unwrap();
        assert_eq!(out1.path, dest);
        assert!(out1.backup.is_none());

        let mut v2 = SongArchive::default();
        v2.upsert_entry("notes.txt", b"v2".to_vec(), CompressionMethod::Deflated);
        assert!(v2.write_to(&dest, WriteMode::CreateNew).is_err());

        let out2 = v2.write_to(&dest, WriteMode::OverwriteWithBackup).unwrap();
        let bak = out2.backup.expect("backup path expected");
        assert_eq!(bak, dir.path().join("Demo.song.bak"));

        let loaded_new = SongArchive::open(&dest).unwrap();
        let loaded_bak = SongArchive::open(&bak).unwrap();
        assert_eq!(loaded_new.raw("notes.txt").unwrap(), b"v2");
        assert_eq!(loaded_bak.raw("notes.txt").unwrap(), b"v1");
    }
}

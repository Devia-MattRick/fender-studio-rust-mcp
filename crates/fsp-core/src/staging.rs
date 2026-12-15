//! Two-Phase Commit (2PC) Anti-TOCTOU staging built on `cap-std`.
//!
//! All file writes for `.song` edits and mailbox artifacts pass through a confined
//! `.staging_<uuid>/` directory that strictly forbids path traversal (`..`), NUL bytes,
//! and symlinks before atomically promoting to destination (or rolling back on failure).

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use uuid::Uuid;

use crate::error::{FspError, Result};

/// Confined staging workspace for Two-Phase Commit file mutations.
#[derive(Debug)]
pub struct StagingContext {
    parent_dir: PathBuf,
    staging_dir_path: PathBuf,
    cap_dir: Option<Dir>,
    committed: bool,
}

impl StagingContext {
    /// Create a fresh `.staging_<uuid>` directory inside `parent_dir`.
    pub fn create(parent_dir: &Path) -> Result<Self> {
        fs::create_dir_all(parent_dir)?;
        let meta = fs::symlink_metadata(parent_dir)?;
        if meta.file_type().is_symlink() {
            return Err(FspError::security_veto(
                "refusing to stage inside symlinked directory",
            ));
        }

        let name = format!(".staging_{}", Uuid::new_v4().simple());
        let staging_dir_path = parent_dir.join(&name);
        fs::create_dir(&staging_dir_path)?;

        let cap_dir = Dir::open_ambient_dir(&staging_dir_path, ambient_authority())
            .map_err(|e| FspError::io("failed to open confined staging dir", e))?;

        Ok(Self {
            parent_dir: parent_dir.to_path_buf(),
            staging_dir_path,
            cap_dir: Some(cap_dir),
            committed: false,
        })
    }

    /// Validate that a relative path contains no traversal (`..`), root prefix, or NUL bytes.
    pub fn validate_relative_name(rel: &str) -> Result<&Path> {
        if rel.is_empty() || rel.contains('\0') {
            return Err(FspError::security_veto("empty or NUL-containing filename"));
        }
        let path = Path::new(rel);
        for comp in path.components() {
            match comp {
                Component::Normal(_) => {}
                Component::ParentDir
                | Component::RootDir
                | Component::Prefix(_)
                | Component::CurDir => {
                    return Err(FspError::security_veto(format!(
                        "path traversal or non-normal component rejected: {rel}"
                    )));
                }
            }
        }
        Ok(path)
    }

    /// Write `bytes` into a confined file inside the staging directory.
    pub fn write_bytes(&self, relative_name: &str, bytes: &[u8]) -> Result<()> {
        let rel = Self::validate_relative_name(relative_name)?;
        let dir = self
            .cap_dir
            .as_ref()
            .ok_or_else(|| FspError::internal("staging context already closed"))?;
        if let Some(parent) = rel.parent()
            && !parent.as_os_str().is_empty()
        {
            dir.create_dir_all(parent)?;
        }
        let mut file = dir.create(rel)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }

    /// Atomically promote a staged file to `dest_name` in `parent_dir` after re-checking symlinks.
    pub fn commit_file(mut self, staged_name: &str, dest_name: &str) -> Result<PathBuf> {
        let staged_rel = Self::validate_relative_name(staged_name)?;
        let dest_rel = Self::validate_relative_name(dest_name)?;

        let src_path = self.staging_dir_path.join(staged_rel);
        let dst_path = self.parent_dir.join(dest_rel);

        if fs::symlink_metadata(&src_path)?.file_type().is_symlink() {
            return Err(FspError::security_veto(
                "symlink detected in staged artifact",
            ));
        }
        if dst_path.exists() && fs::symlink_metadata(&dst_path)?.file_type().is_symlink() {
            return Err(FspError::security_veto(
                "refusing to overwrite symlink destination",
            ));
        }

        // Close the capability handle before renaming/deleting on Windows.
        drop(self.cap_dir.take());
        #[cfg(windows)]
        if dst_path.exists() {
            fs::remove_file(&dst_path)?;
        }
        fs::rename(&src_path, &dst_path)?;
        self.committed = true;
        let _ = fs::remove_dir_all(&self.staging_dir_path);
        Ok(dst_path)
    }

    /// Explicitly purge the staging directory without promoting any file.
    pub fn rollback(mut self) {
        self.committed = true;
        drop(self.cap_dir.take());
        let _ = fs::remove_dir_all(&self.staging_dir_path);
    }
}

impl Drop for StagingContext {
    fn drop(&mut self) {
        drop(self.cap_dir.take());
        if !self.committed {
            let _ = fs::remove_dir_all(&self.staging_dir_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_and_promotes_valid_file() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = StagingContext::create(dir.path()).unwrap();
        assert!(ctx.write_bytes("../escape.txt", b"bad").is_err());
        assert!(ctx.write_bytes("bad\0name.txt", b"bad").is_err());

        ctx.write_bytes("out.song", b"PK\x03\x04hello").unwrap();
        let final_path = ctx.commit_file("out.song", "Demo_v2.song").unwrap();
        assert_eq!(fs::read(&final_path).unwrap(), b"PK\x03\x04hello");
    }

    #[test]
    fn auto_rolls_back_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let staging_path = {
            let ctx = StagingContext::create(dir.path()).unwrap();
            ctx.write_bytes("temp.bin", b"123").unwrap();
            ctx.staging_dir_path.clone()
        };
        assert!(!staging_path.exists());
    }
}

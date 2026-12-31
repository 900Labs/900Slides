//! Durable local document identity and file replacement.

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use same_file::Handle;
use serde::Serialize;
use sha2::{Digest, Sha256};

pub const PPTX_SAVE_CONFLICT: &str = "PPTX_SAVE_CONFLICT";

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentStatus {
    pub path: Option<String>,
    pub import_source: Option<String>,
    pub is_dirty: bool,
    #[serde(skip)]
    pub(crate) disk_baseline: Option<Arc<DiskBaseline>>,
}

impl DocumentStatus {
    pub fn check_replace(&self, discard_changes: bool) -> Result<(), String> {
        if self.is_dirty && !discard_changes {
            Err("Save or discard the current presentation before replacing it".into())
        } else {
            Ok(())
        }
    }
}

#[derive(Debug)]
pub(crate) struct DiskBaseline {
    path: SavePath,
    digest: [u8; 32],
}

impl DiskBaseline {
    /// Load the exact bytes that establish the editor's expected disk revision.
    pub fn read(path: &Path) -> io::Result<(Vec<u8>, Self)> {
        let path = SavePath::inspect(path)?;
        let file = path
            .file
            .as_ref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let mut bytes = Vec::new();
        file.read_into(&mut bytes)?;
        path.check_binding()?;
        let digest = Sha256::digest(&bytes).into();
        Ok((bytes, Self { path, digest }))
    }

    fn may_be_current(&self, path: &Path) -> bool {
        std::path::absolute(path).is_ok_and(|path| {
            path == self.path.requested
                || missing_entry_alias(&path, &self.path.requested)
                || self.path.file.as_ref().is_some_and(|file| {
                    same_file(&path, &file.resolved) || missing_entry_alias(&path, &file.resolved)
                })
                || same_file(&path, &self.path.requested)
        })
    }
}

#[derive(Debug)]
struct DiskFile {
    resolved: PathBuf,
    // Keep the handle alive so a replacement cannot reuse the original file ID.
    identity: Handle,
}

impl DiskFile {
    fn open(path: &Path) -> io::Result<Self> {
        let resolved = path.canonicalize()?;
        if !fs::metadata(&resolved)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a regular file",
            ));
        }
        let file = fs::File::open(&resolved)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a regular file",
            ));
        }
        let identity = Handle::from_file(file)?;
        Ok(Self { resolved, identity })
    }

    fn read_into(&self, output: &mut impl Write) -> io::Result<()> {
        let mut file = self.identity.as_file();
        let before = file.metadata()?;
        let read = io::copy(&mut file, output)?;
        let after = file.metadata()?;
        if read != before.len()
            || before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
        {
            return Err(io::Error::other("The file changed while it was being read"));
        }
        Ok(())
    }

    fn digest(&self) -> io::Result<[u8; 32]> {
        let mut digest = Sha256::new();
        self.read_into(&mut digest)?;
        Ok(digest.finalize().into())
    }
}

#[derive(Debug)]
struct SavePath {
    requested: PathBuf,
    // Resolve parent aliases without following the last component.
    entry: PathBuf,
    file: Option<DiskFile>,
}

impl SavePath {
    fn inspect(path: &Path) -> io::Result<Self> {
        let requested = std::path::absolute(path)?;
        let name = requested
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Expected a file path"))?;
        let entry = parent_dir(&requested).canonicalize()?.join(name);
        let file = match fs::symlink_metadata(&entry) {
            Ok(_) => Some(DiskFile::open(&entry)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            requested,
            entry,
            file,
        })
    }

    fn same_binding(&self, other: &Self) -> bool {
        self.entry == other.entry
            && match (&self.file, &other.file) {
                (Some(first), Some(second)) => {
                    first.resolved == second.resolved && first.identity == second.identity
                }
                (None, None) => true,
                _ => false,
            }
    }

    fn digest(&self) -> io::Result<Option<[u8; 32]>> {
        let digest = self.file.as_ref().map(DiskFile::digest).transpose()?;
        self.check_binding()?;
        Ok(digest)
    }

    fn check_binding(&self) -> io::Result<()> {
        if self.same_binding(&Self::inspect(&self.requested)?) {
            Ok(())
        } else {
            Err(io::Error::other(
                "The file was replaced while it was being read",
            ))
        }
    }

    /// Identify the original file even when the chosen path is an alias or the
    /// original path no longer resolves to the same file that was opened.
    fn check_current(
        &self,
        baseline: &DiskBaseline,
        digest: Option<[u8; 32]>,
    ) -> Result<bool, String> {
        let Some(original) = &baseline.path.file else {
            return Err(PPTX_SAVE_CONFLICT.into());
        };
        let current = Self::inspect(&baseline.path.requested);
        let is_current = self.requested == baseline.path.requested
            || self.entry == baseline.path.entry
            || self.entry == original.resolved
            || self.file.as_ref().is_some_and(|file| {
                file.resolved == original.resolved
                    || file.identity == original.identity
                    || current.as_ref().is_ok_and(|current| {
                        current
                            .file
                            .as_ref()
                            .is_some_and(|current| file.identity == current.identity)
                    })
            })
            || (self.file.is_none()
                && !current.as_ref().is_ok_and(|current| current.file.is_some())
                && (missing_entry_alias(&self.entry, &baseline.path.entry)
                    || missing_entry_alias(&self.entry, &original.resolved)));
        if is_current
            && !(current.is_ok_and(|current| current.same_binding(&baseline.path))
                && self
                    .file
                    .as_ref()
                    .is_some_and(|file| file.identity == original.identity)
                && digest == Some(baseline.digest))
        {
            return Err(PPTX_SAVE_CONFLICT.into());
        }
        Ok(is_current)
    }
}

// Typical Windows and macOS volumes resolve different casing of the same name
// to one file. Once the file is absent, err on the side of keeping it absent.
fn missing_entry_alias(first: &Path, second: &Path) -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
        && first.parent() == second.parent()
        && first
            .file_name()
            .and_then(|name| name.to_str())
            .zip(second.file_name().and_then(|name| name.to_str()))
            .is_some_and(|(first, second)| first.to_lowercase() == second.to_lowercase())
}

#[derive(Debug)]
pub(crate) struct NativeSave {
    pub baseline: Arc<DiskBaseline>,
    pub durability: io::Result<()>,
}

pub(crate) fn save_pptx(
    path: &Path,
    bytes: &[u8],
    baseline: Option<&DiskBaseline>,
    check_destination: impl Fn(&Path) -> Result<(), String>,
) -> Result<NativeSave, String> {
    save_pptx_with(path, bytes, baseline, check_destination, |file| {
        file.write_all(bytes)
    })
}

fn save_pptx_with(
    path: &Path,
    bytes: &[u8],
    baseline: Option<&DiskBaseline>,
    check_destination: impl Fn(&Path) -> Result<(), String>,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> Result<NativeSave, String> {
    let inspect = |target: SavePath| -> Result<_, String> {
        let digest = target.digest().map_err(|_| PPTX_SAVE_CONFLICT)?;
        let current = baseline
            .map(|baseline| target.check_current(baseline, digest))
            .transpose()?
            .unwrap_or(false);
        Ok((target, digest, current))
    };
    let target = SavePath::inspect(path).map_err(|error| {
        if baseline.is_some_and(|baseline| baseline.may_be_current(path)) {
            PPTX_SAVE_CONFLICT.into()
        } else {
            error.to_string()
        }
    })?;
    let (target, digest, current) = inspect(target)?;
    // A symlink to the current file should continue to point to the saved file.
    // A different hard link is its own directory entry and can become a copy.
    let original = baseline.and_then(|baseline| baseline.path.file.as_ref());
    let replacement = match (current, target.file.as_ref(), original) {
        (true, Some(file), Some(original)) if file.resolved == original.resolved => {
            file.resolved.clone()
        }
        _ => target.entry.clone(),
    };
    check_destination(&replacement)?;
    let written_digest = Sha256::digest(bytes).into();
    let (baseline, durability) = atomic_save_with(&replacement, write, |staged, _temporary| {
        let identity = Handle::from_file(staged).map_err(|error| error.to_string())?;
        #[cfg(windows)]
        let identity = {
            // A retained writable handle would block readers that only share reads.
            let reader = Handle::from_path(_temporary).map_err(|error| error.to_string())?;
            if reader != identity {
                return Err("The staged file was replaced during save".into());
            }
            drop(identity);
            reader
        };
        check_destination(path)?;
        check_destination(&replacement)?;
        let latest = SavePath::inspect(path).map_err(|_| PPTX_SAVE_CONFLICT)?;
        let (latest, latest_digest, latest_current) = inspect(latest)?;
        if !latest.same_binding(&target) || latest_digest != digest || latest_current != current {
            return Err(PPTX_SAVE_CONFLICT.into());
        }
        Ok(Arc::new(DiskBaseline {
            path: SavePath {
                requested: target.requested,
                entry: target.entry,
                file: Some(DiskFile {
                    resolved: replacement.clone(),
                    identity,
                }),
            },
            digest: written_digest,
        }))
    })?;
    Ok(NativeSave {
        baseline,
        durability,
    })
}

/// Stage and sync a complete sibling file before replacing the destination.
/// A unique, exclusively created temporary file cannot overwrite another save.
pub fn atomic_save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let ((), durability) = atomic_save_with(path, |file| file.write_all(bytes), |_, _| Ok(()))?;
    durability.map_err(|error| error.to_string())
}

pub fn has_extension(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case(expected))
}

pub fn same_file(first: &Path, second: &Path) -> bool {
    if first == second
        || first
            .canonicalize()
            .is_ok_and(|first| second.canonicalize().is_ok_and(|second| first == second))
    {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(first).is_ok_and(|first| {
            fs::metadata(second)
                .is_ok_and(|second| first.dev() == second.dev() && first.ino() == second.ino())
        })
    }
    #[cfg(not(unix))]
    same_file::is_same_file(first, second).unwrap_or(false)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

#[cfg(unix)]
fn replacement_mode(path: &Path) -> io::Result<Option<u32>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.permissions().mode() & 0o777)),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn atomic_save_with<T>(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
    before_replace: impl FnOnce(fs::File, &Path) -> Result<T, String>,
) -> Result<(T, io::Result<()>), String> {
    let parent = parent_dir(path);
    let temporary = parent.join(format!(".900slides-save-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    let result = (|| {
        write(&mut file).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        let mode = replacement_mode(path).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            file.set_permissions(fs::Permissions::from_mode(mode))
                .map_err(|error| error.to_string())?;
        }
        file.sync_all().map_err(|error| error.to_string())?;
        let payload = before_replace(file, &temporary)?;
        #[cfg(unix)]
        if replacement_mode(path).map_err(|error| error.to_string())? != mode {
            return Err("The destination permissions changed during save".into());
        }
        fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        let durability = fs::File::open(parent).and_then(|dir| dir.sync_all());
        #[cfg(not(unix))]
        let durability = Ok(());
        Ok((payload, durability))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("slides-save-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn partial_write_failure_preserves_existing_presentation_and_cleans_staging() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"original complete presentation").unwrap();
        let result = atomic_save_with(
            &path,
            |file| {
                file.write_all(b"partial")?;
                Err(io::Error::other("simulated full disk"))
            },
            |_, _| Ok(()),
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original complete presentation");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_replacement_preserves_destination_and_cleans_staging() {
        let dir = test_dir();
        let target = dir.join("lesson.pptx");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), b"existing data").unwrap();
        assert!(atomic_save(&target, b"new bytes").is_err());
        assert_eq!(fs::read(target.join("keep")).unwrap(), b"existing data");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn successful_save_replaces_complete_document() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"old").unwrap();
        atomic_save(&path, b"complete replacement").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"complete replacement");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn saved_presentation_can_be_opened_by_a_reader_that_only_shares_reads() {
        use std::io::Read;
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 1;

        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        let saved = save_pptx(&path, b"saved presentation", None, |_| Ok(())).unwrap();
        saved.durability.unwrap();

        let mut reader = fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"saved presentation");
        drop(reader);
        drop(saved.baseline);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn staging_is_private_and_replacement_preserves_ordinary_file_permissions() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"original").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o4600)).unwrap();
        let (_, durable) = atomic_save_with(
            &path,
            |staged| {
                assert_eq!(staged.metadata()?.permissions().mode() & 0o177, 0);
                staged.write_all(b"saved")
            },
            |_, _| Ok(()),
        )
        .unwrap();
        durable.unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o600
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn current_file_conflicts_on_same_length_edit_replacement_and_deletion() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"original").unwrap();
        let (_, baseline) = DiskBaseline::read(&path).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();

        fs::write(&path, b"external").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let selected_again = dir.join(".").join("lesson.pptx");
        let save = || {
            save_pptx(&selected_again, b"session edits", Some(&baseline), |_| {
                Ok(())
            })
        };
        assert_eq!(save().unwrap_err(), PPTX_SAVE_CONFLICT);
        assert_eq!(fs::read(&path).unwrap(), b"external");

        atomic_save(&path, b"original").unwrap();
        assert_eq!(save().unwrap_err(), PPTX_SAVE_CONFLICT);
        assert_eq!(fs::read(&path).unwrap(), b"original");

        fs::remove_file(&path).unwrap();
        assert_eq!(save().unwrap_err(), PPTX_SAVE_CONFLICT);
        assert!(!path.exists());

        fs::create_dir(&path).unwrap();
        assert_eq!(save().unwrap_err(), PPTX_SAVE_CONFLICT);
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn timestamp_only_edit_allows_save_and_rebases_the_revision() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"original").unwrap();
        let (_, baseline) = DiskBaseline::read(&path).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        let before = file.metadata().unwrap().modified().unwrap();
        file.set_modified(before - std::time::Duration::from_secs(60))
            .unwrap();
        assert_ne!(before, file.metadata().unwrap().modified().unwrap());
        drop(file);

        let saved = save_pptx(&path, b"first edit", Some(&baseline), |_| Ok(())).unwrap();
        saved.durability.unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first edit");
        save_pptx(&path, b"second edit", Some(&saved.baseline), |_| Ok(()))
            .unwrap()
            .durability
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second edit");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn change_during_staging_is_detected_before_replacement() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"original").unwrap();
        let (_, baseline) = DiskBaseline::read(&path).unwrap();
        let result = save_pptx_with(
            &path,
            b"session edits",
            Some(&baseline),
            |_| Ok(()),
            |staged| {
                staged.write_all(b"session edits")?;
                fs::write(&path, b"external")
            },
        );
        assert_eq!(result.unwrap_err(), PPTX_SAVE_CONFLICT);
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hard_link_to_replaced_current_path_conflicts_on_save_as() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"original").unwrap();
        let (_, baseline) = DiskBaseline::read(&path).unwrap();
        atomic_save(&path, b"external").unwrap();
        let alias = dir.join("alias.pptx");
        fs::hard_link(&path, &alias).unwrap();
        let result = save_pptx(&alias, b"session edits", Some(&baseline), |_| Ok(()));
        assert_eq!(result.unwrap_err(), PPTX_SAVE_CONFLICT);
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert_eq!(fs::read(&alias).unwrap(), b"external");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_current_file_does_not_get_replaced() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        fs::write(&path, b"original").unwrap();
        let (_, baseline) = DiskBaseline::read(&path).unwrap();
        let permissions = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // A privileged test process can still read a mode-000 file.
        if fs::File::open(&path).is_err() {
            let result = save_pptx(&path, b"session edits", Some(&baseline), |_| Ok(()));
            assert_eq!(result.unwrap_err(), PPTX_SAVE_CONFLICT);
        }
        fs::set_permissions(&path, permissions).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn link_to_current_file_updates_its_target_and_preserves_the_link() {
        let dir = test_dir();
        let path = dir.join("lesson.pptx");
        let alias = dir.join("alias.pptx");
        fs::write(&path, b"original").unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        let (_, baseline) = DiskBaseline::read(&alias).unwrap();
        let saved = save_pptx(&alias, b"first edit", Some(&baseline), |_| Ok(())).unwrap();
        saved.durability.unwrap();
        assert!(alias.is_symlink());
        assert_eq!(fs::read(&path).unwrap(), b"first edit");

        fs::write(&path, b"external").unwrap();
        let result = save_pptx(&alias, b"session edits", Some(&saved.baseline), |_| Ok(()));
        assert_eq!(result.unwrap_err(), PPTX_SAVE_CONFLICT);
        assert!(alias.is_symlink());
        assert_eq!(fs::read(&path).unwrap(), b"external");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replacing_unsaved_document_requires_explicit_discard() {
        let status = DocumentStatus {
            is_dirty: true,
            ..DocumentStatus::default()
        };
        assert!(status.check_replace(false).is_err());
        assert!(status.check_replace(true).is_ok());
        assert!(DocumentStatus::default().check_replace(false).is_ok());
    }
}

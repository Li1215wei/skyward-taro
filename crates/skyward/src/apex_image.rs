//! Staging an Android bundle's filesystem payload in volatile memory.
//!
//! The phone's bundles live on a dynamic partition. A loop device over a
//! file there fails with I/O errors inside recovery, and a copy in the
//! recovery's own rootfs is no better: the loop keeps its backing even
//! after the bundle is done with. The stored payload is therefore copied
//! into the tmpfs init mounts at /tmp, under a private directory the
//! recovery owns, and the loop device is placed over that copy instead.

use anyhow::{bail, ensure, Context, Result};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The file inside a bundle that holds its filesystem, stored whole so it
/// can be taken out and opened from memory.
pub(crate) const BUNDLE_IMAGE: &str = "apex_payload.img";

/// Where init mounts the volatile filesystem the payload is staged in.
const VOLATILE: &str = "/tmp";

/// The directory kept there for staged payloads.
const STAGED: &str = "skyward-apex-payloads";

/// The largest payload taken into memory. The bundles here are tens of
/// megabytes; this is a guard against an unbounded copy, not a target.
const LIMIT: u64 = 512 * 1024 * 1024;

/// The kernel's magic for tmpfs (linux/magic.h).
const TMPFS_MAGIC: u64 = 0x0102_1994;

/// Number each staged payload, so two opens of the same bundle never
/// overwrite one another's backing file.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// The directory under `base` where staged payloads are kept, once
/// `filesystem` is known to be tmpfs.
fn volatile_staging_root_at(base: &Path, filesystem: u64) -> Result<PathBuf> {
    ensure!(
        filesystem == TMPFS_MAGIC,
        "{} holds filesystem type {filesystem:#x}; APEX staging requires tmpfs ({TMPFS_MAGIC:#x})",
        base.display()
    );
    Ok(base.join(STAGED))
}

/// The directory under the phone's volatile `/tmp` where payloads are
/// staged. A `/tmp` that is not the tmpfs init mounts is refused, so a
/// loop can never be backed by a persistent partition.
#[cfg(target_os = "android")]
pub(crate) fn volatile_root() -> Result<PathBuf> {
    let base = Path::new(VOLATILE);
    let filesystem = match skyward_block::mount::filesystem_type(base) {
        Ok(filesystem) => filesystem,
        Err(error) => {
            let message = format!("cannot identify the filesystem holding {}: {error:#}", base.display());
            let _ = skyward_sys::kmsg(&format!("APEX payload staging refused: {message}"));
            return Err(error).with_context(|| message);
        }
    };
    match volatile_staging_root_at(base, filesystem) {
        Ok(root) => {
            skyward_sys::kmsg(&format!(
                "APEX payload staging filesystem {} has type {filesystem:#x} (tmpfs {TMPFS_MAGIC:#x}), staging under {}",
                base.display(),
                root.display()
            ))?;
            Ok(root)
        }
        Err(error) => {
            let _ = skyward_sys::kmsg(&format!("APEX payload staging refused: {error:#}"));
            Err(error)
        }
    }
}

/// The user the recovery runs as on the phone; host tests own their own
/// temporary directories.
fn expected_uid() -> u32 {
    #[cfg(target_os = "android")]
    {
        0
    }
    #[cfg(not(target_os = "android"))]
    {
        fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX)
    }
}

/// Make or check the private directory staged payloads live in. An
/// existing link, another user's directory, or one open to other users
/// is refused rather than taken over.
fn prepare_root(root: &Path) -> Result<()> {
    match DirBuilder::new().mode(0o700).create(root) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).with_context(|| format!("make {}", root.display())),
    }
    let directory = fs::symlink_metadata(root).with_context(|| format!("inspect {}", root.display()))?;
    ensure!(
        directory.is_dir() && directory.mode() & 0o777 == 0o700 && directory.uid() == expected_uid(),
        "{} is not a private directory for the recovery's own user (mode {:o}, uid {})",
        root.display(),
        directory.mode() & 0o777,
        directory.uid()
    );
    Ok(())
}

/// A payload length the recovery is willing to take into memory.
fn checked_length(length: u64) -> Result<u64> {
    ensure!(length > 0 && length <= LIMIT, "payload length {length} is outside 1..={LIMIT} bytes");
    Ok(length)
}

/// Copy the stored `apex_payload.img` of the bundle at `bundle` into a new
/// private file under `root`, and give that file and its length. A file
/// left by a failed copy is removed; a file that was staged is returned
/// for the loop device to hold.
pub(crate) fn stage_payload(bundle: &Path, root: &Path) -> Result<(PathBuf, u64)> {
    let source = OpenOptions::new()
        .read(true)
        .custom_flags(skyward_block::NO_FOLLOW)
        .open(bundle)
        .with_context(|| format!("open {} without following links", bundle.display()))?;
    ensure!(source.metadata()?.is_file(), "{} is not a regular file", bundle.display());
    let mut archive = zip::ZipArchive::new(source).with_context(|| format!("read what is in {}", bundle.display()))?;
    let mut entry = archive.by_name(BUNDLE_IMAGE).with_context(|| format!("{} holds no {BUNDLE_IMAGE}", bundle.display()))?;
    if entry.compression() != zip::CompressionMethod::Stored {
        bail!("{} keeps its {BUNDLE_IMAGE} packed, which cannot be staged", bundle.display());
    }
    let length = checked_length(entry.size())?;
    prepare_root(root)?;
    let space = skyward_block::mount::space(root).with_context(|| format!("measure the room in {}", root.display()))?;
    ensure!(
        space.available >= length,
        "{} has {} bytes available, less than the {length}-byte payload",
        root.display(),
        space.available
    );
    let path = root.join(format!("payload-{}-{}.img", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut image = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(skyward_block::NO_FOLLOW)
        .open(&path)
        .with_context(|| format!("make staged payload {}", path.display()))?;
    let result = (|| -> Result<u64> {
        let copied = io::copy(&mut entry, &mut image)
            .with_context(|| format!("stage {BUNDLE_IMAGE} from {} to {}", bundle.display(), path.display()))?;
        ensure!(
            copied == length,
            "{BUNDLE_IMAGE} in {} is {length} bytes but {copied} were staged in {}",
            bundle.display(),
            path.display()
        );
        image.flush().with_context(|| format!("flush {}", path.display()))?;
        image.sync_all().with_context(|| format!("sync {}", path.display()))?;
        let staged = image.metadata().with_context(|| format!("inspect {}", path.display()))?;
        ensure!(staged.len() == length, "staged payload {} does not hold {length} bytes", path.display());
        ensure!(staged.mode() & 0o777 == 0o600, "staged payload {} is not private (mode {:o})", path.display(), staged.mode() & 0o777);
        Ok(copied)
    })();
    drop(image);
    match result {
        Ok(length) => Ok((path, length)),
        Err(error) => {
            let _ = fs::remove_file(&path);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::os::unix::fs::symlink;
    use zip::write::SimpleFileOptions;

    fn bundle_with(name: &str, method: zip::CompressionMethod, bytes: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(method);
        writer.start_file(name, options).expect("start fixture entry");
        writer.write_all(bytes).expect("write fixture entry");
        writer.finish().expect("finish fixture bundle").into_inner()
    }

    fn stored_fixture(dir: &Path, payload: &[u8]) -> PathBuf {
        let bundle = dir.join("com.android.runtime.apex");
        fs::write(&bundle, bundle_with(BUNDLE_IMAGE, zip::CompressionMethod::Stored, payload)).unwrap();
        bundle
    }

    #[test]
    fn only_tmpfs_can_hold_staged_payloads() {
        assert_eq!(
            volatile_staging_root_at(Path::new("/tmp"), TMPFS_MAGIC).unwrap(),
            PathBuf::from("/tmp/skyward-apex-payloads")
        );
        let err = volatile_staging_root_at(Path::new("/tmp"), 0xEF53).unwrap_err();
        assert!(format!("{err:#}").contains("requires tmpfs"), "{err:#}");
    }

    #[test]
    fn a_stored_payload_is_staged_into_a_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let payload: Vec<u8> = (0..=255).collect();
        let bundle = stored_fixture(dir.path(), &payload);
        let root = dir.path().join("payloads");

        let (path, length) = stage_payload(&bundle, &root).unwrap();

        assert_eq!(length, payload.len() as u64);
        assert_eq!(fs::read(&path).unwrap(), payload);
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(&format!("payload-{}-", std::process::id())), "{name}");
        assert!(name.ends_with(".img"), "{name}");
        assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::symlink_metadata(&root).unwrap().mode() & 0o777, 0o700);
    }

    #[test]
    fn each_stage_gets_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = stored_fixture(dir.path(), b"payload");
        let root = dir.path().join("payloads");

        let (first, _) = stage_payload(&bundle, &root).unwrap();
        let (second, _) = stage_payload(&bundle, &root).unwrap();

        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), b"payload");
        assert_eq!(fs::read(&second).unwrap(), b"payload");
    }

    #[test]
    fn payload_lengths_are_bounded() {
        assert_eq!(checked_length(1).unwrap(), 1);
        assert_eq!(checked_length(LIMIT).unwrap(), LIMIT);
        assert!(checked_length(0).is_err());
        assert!(checked_length(LIMIT + 1).is_err());
    }

    #[test]
    fn a_packed_payload_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("com.android.runtime.apex");
        let root = dir.path().join("payloads");
        fs::write(&bundle, bundle_with(BUNDLE_IMAGE, zip::CompressionMethod::Deflated, b"payload")).unwrap();

        let err = stage_payload(&bundle, &root).unwrap_err();

        assert!(format!("{err:#}").contains("packed"), "{err:#}");
        assert!(!root.exists());
    }

    #[test]
    fn a_bundle_without_a_payload_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("com.android.runtime.apex");
        let root = dir.path().join("payloads");
        fs::write(&bundle, bundle_with("other.img", zip::CompressionMethod::Stored, b"x")).unwrap();

        let err = stage_payload(&bundle, &root).unwrap_err();

        assert!(format!("{err:#}").contains("holds no apex_payload.img"), "{err:#}");
        assert!(!root.exists());
    }

    #[test]
    fn symlinked_bundles_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = stored_fixture(dir.path(), b"payload");
        let link = dir.path().join("linked.apex");
        symlink(&bundle, &link).unwrap();
        let root = dir.path().join("payloads");

        let err = stage_payload(&link, &root).unwrap_err();

        assert!(format!("{err:#}").contains("without following links"), "{err:#}");
        assert!(!root.exists());
    }

    #[test]
    fn a_symlinked_staging_root_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = stored_fixture(dir.path(), b"payload");
        let real = dir.path().join("actual");
        fs::DirBuilder::new().mode(0o700).create(&real).unwrap();
        let root = dir.path().join("payloads");
        symlink(&real, &root).unwrap();

        let err = stage_payload(&bundle, &root).unwrap_err();

        assert!(format!("{err:#}").contains("not a private directory"), "{err:#}");
        assert!(fs::read_dir(&real).unwrap().next().is_none(), "nothing is written through the link");
    }

    #[test]
    fn a_staging_root_open_to_others_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = stored_fixture(dir.path(), b"payload");
        let root = dir.path().join("payloads");
        fs::DirBuilder::new().mode(0o755).create(&root).unwrap();

        let err = stage_payload(&bundle, &root).unwrap_err();

        assert!(format!("{err:#}").contains("not a private directory"), "{err:#}");
        assert!(fs::read_dir(&root).unwrap().next().is_none(), "nothing is written into an open folder");
    }
}

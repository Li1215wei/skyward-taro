//! Where the settings the pages keep between starts live: a file of the
//! recovery's own on /metadata, which every phone here has, which needs no
//! screen lock to open, and which is there before the data partition opens,
//! in fastboot too. Skyward keeps /metadata read-only; it is writable only
//! while the file is written.

use anyhow::{Context, Result};
use skyward_block::mount;
use skyward_ui::settings::{Kept, Settings};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::Path;

const METADATA: &str = "/metadata";
const FOLDER: &str = "/metadata/skyward";
const FILE: &str = "/metadata/skyward/settings.json";
/// What a write goes into first, to be moved over the file whole.
const WRITING: &str = "/metadata/skyward/settings.json.new";

/// What the file holds. The recovery starts as well where it cannot be
/// read, as with /metadata damaged, so why goes to the kernel log.
pub fn read() -> Result<Kept> {
    match with_metadata(read_file) {
        Ok(kept) => Ok(kept),
        Err(e) => {
            skyward_sys::kmsg(&format!("the settings were not read: {e:#}"))?;
            Ok(Kept::Unreadable)
        }
    }
}

fn read_file() -> Result<Kept> {
    match fs::read_to_string(FILE) {
        Ok(text) => match Settings::read(&text) {
            Ok(settings) => Ok(Kept::Settings(Box::new(settings))),
            Err(e) => {
                skyward_sys::kmsg(&format!("{FILE} does not read as settings, and is written afresh: {e:#}"))?;
                Ok(Kept::Nothing)
            }
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::Nothing),
        Err(e) => Err(e).with_context(|| format!("read {FILE}")),
    }
}

/// Write `settings` whole: into a file beside theirs, flushed, then moved
/// over it, with /metadata writable only meanwhile.
///
/// [taro port] /metadata also holds metadata_encryption, which the installed
/// system needs to open user 0. Making it writable and leaving it so (even
/// for a moment) is the one thing a recovery must not do casually, so this
/// never fails the caller and reports instead: settings that cannot be kept
/// stay in memory for this start alone.
pub fn write(settings: &Settings) -> Result<()> {
    let done = with_metadata(|| {
        skyward_vab::metadata_writable(true)?;
        let wrote = write_file(settings);
        // Put it back read-only whatever happened, and report if that failed:
        // /metadata left writable is worse than settings left unwritten.
        let back = skyward_vab::metadata_writable(false);
        wrote?;
        back
    });
    match done {
        Ok(()) => Ok(()),
        Err(e) => {
            skyward_sys::kmsg(&format!("the settings were not kept, and stay in memory for this start: {e:#}"))?;
            Ok(())
        }
    }
}

fn write_file(settings: &Settings) -> Result<()> {
    fs::create_dir_all(FOLDER).with_context(|| format!("make {FOLDER}"))?;
    let mut file = File::create(WRITING).with_context(|| format!("make {WRITING}"))?;
    file.write_all(settings.text().as_bytes()).with_context(|| format!("write {WRITING}"))?;
    file.sync_all().with_context(|| format!("write {WRITING}"))?;
    fs::rename(WRITING, FILE).with_context(|| format!("move {WRITING} over {FILE}"))?;
    File::open(FOLDER).and_then(|folder| folder.sync_all()).with_context(|| format!("write {FOLDER}"))
}

/// Do `work` on /metadata where it is already mounted.
///
/// [taro port] This used to mount /metadata itself when it was not mounted,
/// and unmount it after. On ColorOS the installed system keeps state on
/// /metadata across a recovery start, and mounting it here, writing, and
/// unmounting it again is not something a recovery can undo if it goes
/// wrong: the file left behind is what the system reads user 0 from. Where
/// /metadata is not mounted this now does nothing and says so, which costs
/// at most the recovery's own settings for that start.
fn with_metadata<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    let at = Path::new(METADATA);
    if mount::is_mount_point(at)? {
        return work();
    }
    anyhow::bail!("{METADATA} is not mounted; nothing is read or written on it")
}

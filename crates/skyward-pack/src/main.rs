use anyhow::{ensure, Context, Result};
use clap::{Parser, Subcommand};
use sha2::{Digest, Sha256};
use skyward_config::{ramdisk as paths, service_directory};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

mod avb;
mod described;

use skyward_bootimg::{BootImage, Ramdisk};

/// Builds Skyward recovery images from a device's own stock images.
#[derive(Parser)]
#[command(name = "skyward-pack")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print an image's header and the files in its ramdisk.
    List { image: PathBuf },
    /// Write one ramdisk file to stdout.
    Cat { image: PathBuf, path: String },
    /// Unpack and pack an image's ramdisk unchanged, to check that a rebuilt
    /// archive keeps every entry.
    Repack { image: PathBuf, out: PathBuf },
    /// Join a kernel and another image's ramdisk into one boot image.
    Boot {
        /// Image holding the kernel (the device's boot partition).
        #[arg(long)]
        kernel: PathBuf,
        /// Image holding the ramdisk.
        #[arg(long)]
        ramdisk: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Build a Skyward recovery image on top of the device's stock recovery:
    /// its init, adbd, SELinux policy and libraries stay, the recovery
    /// service becomes Skyward. The image fills the whole partition and ends
    /// in an unsigned AVB footer of its own.
    Recovery {
        /// The device's stock recovery image: the whole partition, as the
        /// phone or a full update package holds it, ending in its AVB footer.
        #[arg(long)]
        stock: PathBuf,
        /// Skyward built for the device (aarch64-linux-android).
        #[arg(long)]
        binary: PathBuf,
        /// The first program of a system installed beside the installed
        /// one, skyward-system-init built for the device and linked
        /// statically.
        #[arg(long)]
        system_init: PathBuf,
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// The UI typeface.
        #[arg(long)]
        font: PathBuf,
        /// The terminal's monospaced typeface.
        #[arg(long)]
        mono: PathBuf,
        /// The monospaced typeface's licence, which goes with it.
        #[arg(long)]
        mono_license: PathBuf,
        /// A library the recovery's own programs need and the stock ramdisk
        /// does not carry, such as the NDK backend stubs of a vendor service.
        /// It goes into the ramdisk's system/lib64, which is the first folder
        /// the recovery's linker searches. Repeat for each one.
        #[arg(long = "library")]
        libraries: Vec<PathBuf>,
        /// The openssl an older program of the phone's was built against:
        /// wpa_supplicant asks for CBS_init and sk_dup, which the installed
        /// system's openssl no longer carries. These are put as themselves in
        /// the ramdisk's own openssl folder, which a vendor program looks in
        /// before the installed system's folders. Repeat for each one.
        #[arg(long = "openssl")]
        openssl: Vec<PathBuf>,
        /// A library the phone's own partitions were built against, carried
        /// by the recovery itself. It goes into the ramdisk's own folder of
        /// these, which the programs that use the phone's keys are given
        /// before the installed system's folders: the installed system's
        /// copies were built for its own programs, and a vendor program
        /// given them asks for versioned symbols they do not carry, or
        /// needs a library the installed system has none of. Repeat for
        /// each one.
        #[arg(long = "vndk-library")]
        vndk_libraries: Vec<PathBuf>,
        /// A library of the installed Android 17 system that the phone's own
        /// HAL programs need at run time. It goes into skyward/hidl/a37/lib,
        /// which the phone's vendor programs are given before the recovery's
        /// own system/lib64. Repeat for each one.
        #[arg(long = "hidl-library")]
        hidl_libraries: Vec<PathBuf>,
        /// A library the phone's own scripts were built against under a name
        /// the installed system still carries with different contents. It
        /// goes into skyward/vndk32/lib, which only the programs those
        /// scripts run are given, before every other folder. Repeat for each
        /// one.
        #[arg(long = "vndk32-library")]
        vndk32_libraries: Vec<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Print the stock build a device's recovery is made on, as lines of
    /// name=value: its version, where its full update package is, and the
    /// SHA-256 of the recovery partition in that package. Given somewhere
    /// to write it, also take that partition out of the package on its
    /// server, reading only what the partition takes, and write it there
    /// once its SHA-256 is that one.
    Stock {
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// Where to write the stock recovery image.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Take what a device's own partitions say of the programs they carry
    /// out of its stock build's full update package on its server: the
    /// init scripts, the service descriptions, the accounts and the build
    /// properties of each partition that carries such programs, written
    /// under `out` as the partition and then the path in it. Only the
    /// parts of the package that hold these files are downloaded, each
    /// checked against the package's own sum of it.
    Described {
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// A partition to take them out of; vendor, odm and system_ext
        /// when none is named.
        #[arg(long = "partition")]
        partitions: Vec<String>,
        /// The folder to write the files under, which is not there yet.
        #[arg(long)]
        out: PathBuf,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::List { image } => list(&image),
        Cmd::Cat { image, path } => {
            let rd = Ramdisk::decode(&BootImage::read(&image)?.ramdisk)?;
            let e = rd.find(&path).with_context(|| format!("{path} is not in the ramdisk"))?;
            std::io::stdout().write_all(&e.data)?;
            Ok(())
        }
        Cmd::Repack { image, out } => {
            let mut img = BootImage::read(&image)?;
            img.ramdisk = Ramdisk::decode(&img.ramdisk)?.encode()?;
            write(&out, &img, &img.to_bytes()?)
        }
        Cmd::Boot { kernel, ramdisk, out } => {
            let mut img = BootImage::read(&ramdisk)?;
            img.kernel = BootImage::read(&kernel)?.kernel;
            write(&out, &img, &img.to_bytes()?)
        }
        Cmd::Recovery { stock, binary, system_init, config, font, mono, mono_license, libraries, openssl, vndk_libraries, hidl_libraries, vndk32_libraries, out } => {
            let size = partition_size(&stock)?;
            let mut img = BootImage::read(&stock)?;
            let mut rd = Ramdisk::decode(&img.ramdisk)?;
            // A stock recovery ramdisk has no third-party tree; refuse to build
            // on top of another custom recovery.
            if let Some(e) = rd.entries.iter().find(|e| e.name == "FFiles" || e.name.starts_with("twres")) {
                anyhow::bail!("{} holds {}, which is not a stock recovery", stock.display(), e.name);
            }
            let read = |p: &PathBuf| std::fs::read(p).with_context(|| format!("read {}", p.display()));
            let device = skyward_config::DeviceConfig::load(&config)?;
            // A recovery built on a stock ramdisk other than the one the
            // configuration names comes out carrying that other one's linker
            // and C++ library, and the programs it starts were built against
            // this one's: they fail to link, one after another, in a way that
            // reads as a fault of the recovery rather than of its base. The
            // configuration already names the SHA-256 of the partition this
            // is built on, so the two are held against each other here.
            if let Some(named) = &device.stock {
                let sum = sha256_of(&stock)?;
                ensure!(
                    sum == named.recovery,
                    "{} has the SHA-256 {sum}, where {} names {}. Build on the recovery the configuration names, or name this one in the configuration: a recovery built on another phone's ramdisk carries the wrong linker and C++ library, and the programs it starts fail to link one after another.",
                    stock.display(),
                    config.display(),
                    named.recovery
                );
                println!("built on {}, its SHA-256 the one the configuration names", stock.display());
            }
            rd.replace(paths::RECOVERY, read(&binary)?)?;
            // The installed system's service directory is started as a
            // service of its own, by init, so that init makes the domain
            // transition the recovery's policy allows. The stock service
            // stays for the early boot before the installed system is
            // mounted; the recovery stops it and starts the installed one
            // once the system is there.
            let directory_rc = rd
                .find(service_directory::RC)
                .with_context(|| format!("{} is not in the ramdisk", service_directory::RC))?
                .data
                .clone();
            let directory_rc = String::from_utf8(directory_rc).with_context(|| format!("{} is not text", service_directory::RC))?;
            let directory_rc = service_directory::with_installed_service(&directory_rc)?;
            rd.replace(service_directory::RC, directory_rc.into_bytes())?;
            // The health and fastboot hardware services belong to class hal,
            // which the recovery's init starts before the installed system's
            // bundles are mounted and its service directory takes over. They
            // now run through the installed system's runtime linker and
            // libraries, so start them from Skyward after that is ready.
            for (path, service) in [
                (HEALTH_SERVICE_RC, HEALTH_SERVICE),
                (FASTBOOT_SERVICE_RC, FASTBOOT_SERVICE),
            ] {
                let rc = rd.find(path).with_context(|| format!("{path} is not in the ramdisk"))?.data.clone();
                let rc = String::from_utf8(rc).with_context(|| format!("{path} is not text"))?;
                let rc = with_service_disabled(&rc, service).with_context(|| format!("in {path}"))?;
                rd.replace(path, rc.into_bytes())?;
            }
            // Install scripts look for the commands a stock recovery lacks
            // among its programs, and its unzip there too, a link to ziptool
            // until it points here; the recovery binary is each of them.
            let (_, recovery) = paths::RECOVERY.rsplit_once('/').expect("the recovery binary is in a folder");
            for command in paths::COMMANDS {
                rd.link(command, recovery)?;
            }
            rd.add(paths::SYSTEM_INIT, 0o755, read(&system_init)?)?;
            rd.add(paths::CONFIG, 0o644, read(&config)?)?;
            rd.add(paths::FONT, 0o644, read(&font)?)?;
            rd.add(paths::MONO, 0o644, read(&mono)?)?;
            rd.add(paths::MONO_LICENSE, 0o644, read(&mono_license)?)?;
            // The stubs a vendor service links against are in the vendor NDK
            // bundle on the phone, and the recovery cannot mount that bundle
            // on every phone, so it carries them itself, in the ramdisk's own
            // folder of libraries. That folder is the last one a program of
            // the phone's looks in, so a library the installed system carries
            // is taken from there, and these are only for the ones it has
            // none of.
            for library in &libraries {
                let name = library
                    .file_name()
                    .and_then(|n| n.to_str())
                    .with_context(|| format!("{} names no library", library.display()))?;
                let path = paths::LIBRARIES.trim_end_matches('/');
                let at = format!("{path}/{name}");
                // A library named here that the stock ramdisk carries as well
                // is replaced rather than left alone: the one carried here is
                // the one the programs the recovery starts were built against,
                // and the stock ramdisk's copy is a generation apart. The
                // recovery's own programs are linked to the stock ramdisk's
                // copy through its soname, and are handed this one where they
                // run, unless the folder is left out of their search path.
                let data = read(library)?;
                match rd.find(&at) {
                    Some(_) => rd.replace(&at, data)?,
                    None => rd.add(&at, 0o644, data)?,
                }
            }
            // A program of the phone's on the vendor partition may have been
            // built against an openssl older than the installed system's, and
            // asks for symbols that one no longer has. That openssl is put in
            // a folder of its own, which such a program looks in first.
            //
            // It is carried here rather than named by links to the stock
            // ramdisk's own copy: a stock ramdisk need not be the one the
            // phone's programs were built against, and the recovery is built
            // on whichever stock the device has. Carrying these makes the
            // image hold the openssl it needs whatever it is built on.
            for file in &openssl {
                let name = file
                    .file_name()
                    .and_then(|n| n.to_str())
                    .with_context(|| format!("{} names no library", file.display()))?;
                rd.add(&format!("{}{name}", paths::OPENSSL), 0o644, read(file)?)?;
            }
            // The libraries the phone's own partitions were built against,
            // carried whole: a recovery that cannot mount the bundle they
            // come from would otherwise leave the phone's key programs with
            // the installed system's copies of them, which were built for
            // the installed system's programs and are a generation apart.
            // The folder is not one the recovery's own linker searches, so
            // the recovery goes on linking against the libraries it was
            // built with.
            for library in &vndk_libraries {
                let name = library
                    .file_name()
                    .and_then(|n| n.to_str())
                    .with_context(|| format!("{} names no library", library.display()))?;
                let path = paths::VNDK.trim_end_matches('/');
                rd.add(&format!("{path}/{name}"), 0o644, read(library)?)?;
            }
            // The installed Android 17 system's own HAL libraries, carried
            // where the phone's vendor programs look before the recovery's
            // earlier-generation system/lib64.
            for library in &hidl_libraries {
                let name = library
                    .file_name()
                    .and_then(|n| n.to_str())
                    .with_context(|| format!("{} names no library", library.display()))?;
                let path = paths::HIDL_LIBRARIES.trim_end_matches('/');
                rd.add(&format!("{path}/{name}"), 0o644, read(library)?)?;
            }
            // Libraries the placed system's included scripts were built
            // against, carried under their own names for those scripts
            // alone: the installed system still has copies under the same
            // names, built for its own programs and missing symbols the
            // scripts' programs ask for.
            for library in &vndk32_libraries {
                let name = library
                    .file_name()
                    .and_then(|n| n.to_str())
                    .with_context(|| format!("{} names no library", library.display()))?;
                let path = paths::VNDK32.trim_end_matches('/');
                rd.add(&format!("{path}/{name}"), 0o644, read(library)?)?;
            }
            // A stock ramdisk may run logd without any scheduling profiles,
            // and logd stops as soon as it cannot find the one it asks for.
            if rd.find(paths::TASK_PROFILES).is_none() {
                rd.add(paths::TASK_PROFILES, 0o644, TASK_PROFILES.to_vec())?;
            }
            rd.add(paths::MTP_RC, 0o644, MTP_RC.to_vec())?;
            // On an unlocked device adbd keeps root when ro.secure is 0 and
            // lets any computer in without authorization when ro.adb.secure is
            // 0; init lets a later line of a property file override an earlier
            // one. update_engine refuses a package built before the recovery
            // itself unless both of the last two are set; the recovery checks
            // packages against the installed system instead.
            let stock_props = &rd
                .find(paths::PROP_DEFAULT)
                .with_context(|| format!("{} is not in the ramdisk", paths::PROP_DEFAULT))?
                .data;
            let mut props = without(stock_props, &BUILD_VERSION);
            props.extend_from_slice(b"\nro.secure=0\nro.adb.secure=0\nro.debuggable=1\nro.ota.allow_downgrade=true\n");
            rd.replace(paths::PROP_DEFAULT, props)?;
            img.ramdisk = rd.encode()?;
            let bytes = img.to_bytes()?;
            write(&out, &img, &avb::footed(&bytes, "recovery", size, &Sha256::digest(&bytes))?)
        }
        Cmd::Stock { config, out } => {
            let stock = skyward_config::DeviceConfig::load(&config)?.stock.with_context(|| format!("{} names no stock build", config.display()))?;
            println!("version={}\npackage={}\nrecovery={}", stock.version, stock.package, stock.recovery);
            match out {
                Some(out) => take_stock_recovery(&stock, &out),
                None => Ok(()),
            }
        }
        Cmd::Described { config, partitions, out } => {
            let stock = skyward_config::DeviceConfig::load(&config)?.stock.with_context(|| format!("{} names no stock build", config.display()))?;
            let partitions = if partitions.is_empty() { skyward_programs::phone::PARTITIONS.map(str::to_string).to_vec() } else { partitions };
            described::take(&stock.package, &partitions, &out)
        }
    }
}

/// The partition a recovery is made on, as a full update package names it.
const RECOVERY: &str = "recovery";

/// Take the recovery partition out of the stock build's full update package
/// on its server, reading only what that partition takes of it, and write it
/// to `out` once its SHA-256 is the one the configuration names.
fn take_stock_recovery(stock: &skyward_config::Stock, out: &Path) -> Result<()> {
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).with_context(|| format!("make {}", parent.display()))?;
    // Taken out beside where it goes, so it is moved there whole.
    let work = tempfile::Builder::new().prefix(".stock").tempdir_in(parent).with_context(|| format!("make a folder in {}", parent.display()))?;
    let payload = unpayload::Payload::open_url(&stock.package).with_context(|| format!("open {}", stock.package))?;
    let options = unpayload::ExtractOptions { output_dir: work.path().to_path_buf(), partitions: vec![RECOVERY.into()], ..Default::default() };
    let report = |event: unpayload::Event<'_>| match event {
        unpayload::Event::Started { partitions } => {
            for (name, bytes) in partitions {
                println!("taking {name} out of the package: {bytes} bytes");
            }
        }
        unpayload::Event::Extracted(image) => println!("took {} out: {} bytes", image.partition, image.size),
        unpayload::Event::Progress { .. } => {}
    };
    let taken = payload.extract(&options, &report).with_context(|| format!("take {RECOVERY} out of {}", stock.package))?;
    let image = taken.iter().find(|i| i.partition == RECOVERY).with_context(|| format!("{} holds no {RECOVERY} partition", stock.package))?;
    let sum = hex::encode(image.sha256.as_deref().context("the package's own sum of the image was not checked")?);
    ensure!(sum == stock.recovery, "the {RECOVERY} partition in {} has the SHA-256 {sum}, where the configuration names {}", stock.package, stock.recovery);
    std::fs::rename(&image.path, out).with_context(|| format!("move {} to {}", image.path.display(), out.display()))?;
    println!("wrote {} ({} bytes), its SHA-256 the one the configuration names", out.display(), image.size);
    Ok(())
}

/// The SHA-256 of a whole file, in lowercase hex, as the configuration
/// writes the sum of the recovery partition.
fn sha256_of(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hashing = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).with_context(|| format!("read {}", path.display()))?;
        if read == 0 {
            break;
        }
        hashing.update(&buffer[..read]);
    }
    Ok(hex::encode(hashing.finalize()))
}

/// The size of the partition `stock` fills: all of it, as the phone and a
/// full update package hold it, which its AVB footer ends.
fn partition_size(stock: &Path) -> Result<usize> {
    let mut file = File::open(stock).with_context(|| format!("open {}", stock.display()))?;
    let size = file.metadata().with_context(|| format!("stat {}", stock.display()))?.len();
    let mut magic = [0u8; 4];
    if size >= 64 {
        file.seek(SeekFrom::Start(size - 64)).with_context(|| format!("seek in {}", stock.display()))?;
        file.read_exact(&mut magic).with_context(|| format!("read {}", stock.display()))?;
    }
    ensure!(
        &magic == b"AVBf",
        "{} does not end in an AVB footer; give the whole recovery partition, as the phone or a full update package holds it",
        stock.display()
    );
    Ok(usize::try_from(size)?)
}

/// What a recovery image says about the build it is: the version and patch
/// levels of its own ramdisk's system and vendor partition, which are older
/// than those installed beside it whenever the phone has taken an update.
/// The phone's secure services read these to tell the secure world which
/// build is running, and keys the installed system made are refused when
/// they say the wrong one, so they are left out here for the recovery to
/// fill in from the installed system once it has that mounted.
const BUILD_VERSION: [&str; 3] = ["ro.build.version.release", "ro.build.version.security_patch", "ro.vendor.build.security_patch"];

/// The scheduling profiles a recovery's programs look up by name. A
/// recovery's cgroup setup mounts no controllers, so of all a system's
/// profiles do, only the timer slack applies here.
const TASK_PROFILES: &[u8] = include_bytes!("task_profiles.json");

/// The init rules that give the USB port file transfer beside adb, which a
/// stock recovery does not offer.
const MTP_RC: &[u8] = include_bytes!("mtp.rc");

/// The recovery's health and fastboot services, which Skyward starts itself
/// after the installed system's runtime linker is ready.
const HEALTH_SERVICE_RC: &str = "system/etc/init/android.hardware.health-service.qti_recovery.rc";
const HEALTH_SERVICE: &str = "service vendor.health-recovery /system/bin/hw/android.hardware.health-service.qti_recovery";
const FASTBOOT_SERVICE_RC: &str = "system/etc/init/android.hardware.fastboot-service.example_recovery.rc";
const FASTBOOT_SERVICE: &str = "service vendor.fastboot-default /system/bin/hw/android.hardware.fastboot-service.example_recovery";

/// Add `disabled` to the init service whose first line is `service`, so init
/// does not start it by class. Every other line is kept as it was, and a
/// service already disabled is returned unchanged.
fn with_service_disabled(rc: &str, service: &str) -> Result<String> {
    let mut at = 0usize;
    let mut header_end = None;
    for line in rc.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == service {
            header_end = Some(at + line.len());
            break;
        }
        at += line.len();
    }
    let header_end = header_end.with_context(|| format!("no line is exactly {service:?}"))?;
    let mut disabled = false;
    for line in rc[header_end..].split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            continue;
        }
        if !line.chars().next().is_some_and(char::is_whitespace) {
            break;
        }
        if trimmed.trim() == "disabled" {
            disabled = true;
            break;
        }
    }
    if disabled {
        return Ok(rc.to_string());
    }
    let insert = if rc[..header_end].ends_with('\n') { "    disabled\n" } else { "\n    disabled\n" };
    let mut out = String::with_capacity(rc.len() + insert.len());
    out.push_str(&rc[..header_end]);
    out.push_str(insert);
    out.push_str(&rc[header_end..]);
    Ok(out)
}

/// A property file without the lines that set any of `names`.
fn without(props: &[u8], names: &[&str]) -> Vec<u8> {
    let mut out = Vec::with_capacity(props.len());
    for line in props.split_inclusive(|b| *b == b'\n') {
        let key = line.split(|b| *b == b'=').next().unwrap_or_default();
        if !names.iter().any(|n| n.as_bytes() == key) {
            out.extend_from_slice(line);
        }
    }
    out
}

/// Write `bytes`, the image `img` makes, to `out`.
fn write(out: &Path, img: &BootImage, bytes: &[u8]) -> Result<()> {
    std::fs::write(out, bytes).with_context(|| format!("write {}", out.display()))?;
    println!(
        "wrote {} ({} bytes kernel, {} bytes ramdisk, {} bytes in all)",
        out.display(),
        img.kernel.len(),
        img.ramdisk.len(),
        bytes.len()
    );
    Ok(())
}

fn list(image: &Path) -> Result<()> {
    let img = BootImage::read(image)?;
    let h = &img.header;
    println!(
        "header v{}  kernel {} bytes  ramdisk {} bytes  {:?}",
        h.header_version(),
        img.kernel.len(),
        img.ramdisk.len(),
        h.osversionpatch
    );
    if img.ramdisk.is_empty() {
        return Ok(());
    }
    let rd = Ramdisk::decode(&img.ramdisk)?;
    for e in &rd.entries {
        println!("{:06o} {:>5}:{:<5} {:>10}  {}", e.mode, e.uid, e.gid, e.data.len(), e.name);
    }
    println!("{} entries", rd.entries.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_that_set_a_name_are_the_only_ones_left_out() {
        let props = b"ro.build.id=TQ\nro.build.version.release=13\nro.build.version.release_or_codename=13\nro.product.name=ishtar\n\
ro.vendor.build.security_patch=2026-10-01\nro.vendor.build.security_patch_level=1\n";
        let out = without(props, &BUILD_VERSION);
        let text = String::from_utf8(out).expect("property files are text");
        assert!(!text.contains("ro.build.version.release=13"));
        assert!(!text.contains("ro.vendor.build.security_patch=2026-10-01"), "the vendor partition's patch level is left out too");
        assert!(text.contains("ro.build.version.release_or_codename=13"), "a longer name is left alone");
        assert!(text.contains("ro.vendor.build.security_patch_level=1"), "a longer name is left alone");
        assert!(text.contains("ro.build.id=TQ") && text.contains("ro.product.name=ishtar"));
    }

    #[test]
    fn the_profiles_name_all_the_recovery_asks_for() {
        let profiles: serde_json::Value = serde_json::from_slice(TASK_PROFILES).expect("the profiles are JSON");
        let names = |key: &str| -> Vec<String> {
            profiles[key].as_array().expect("a list").iter().map(|p| p["Name"].as_str().expect("a name").to_string()).collect()
        };
        let (plain, aggregate) = (names("Profiles"), names("AggregateProfiles"));
        // What libprocessgroup asks for when a program sets its scheduling
        // policy, and what the recovery's own init scripts give logd.
        let asked = [
            "SCHED_SP_DEFAULT",
            "SCHED_SP_BACKGROUND",
            "SCHED_SP_FOREGROUND",
            "SCHED_SP_TOP_APP",
            "SCHED_SP_SYSTEM",
            "SCHED_SP_RT_APP",
            "CPUSET_SP_DEFAULT",
            "CPUSET_SP_BACKGROUND",
            "CPUSET_SP_FOREGROUND",
            "CPUSET_SP_TOP_APP",
            "CPUSET_SP_SYSTEM",
            "CPUSET_SP_RESTRICTED",
            "BlkIOBackground",
            "BlkIOForeground",
            "ServiceCapacityLow",
        ];
        for name in asked {
            assert!(plain.iter().chain(&aggregate).any(|n| n == name), "{name} is missing");
        }
        for a in profiles["AggregateProfiles"].as_array().expect("a list") {
            for part in a["Profiles"].as_array().expect("a list") {
                let part = part.as_str().expect("a name");
                assert!(plain.iter().any(|n| n == part), "{} is made of {part}, which is not a profile", a["Name"]);
            }
        }
    }

    #[test]
    fn the_partition_is_as_large_as_a_stock_image_ending_in_its_footer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recovery.img");
        let mut whole = vec![0u8; 8192];
        whole[8192 - 64..8192 - 60].copy_from_slice(b"AVBf");
        std::fs::write(&path, &whole).unwrap();
        assert_eq!(partition_size(&path).unwrap(), 8192);
        std::fs::write(&path, &whole[..8000]).unwrap();
        assert!(partition_size(&path).is_err(), "an image cut short of its partition's end");
        std::fs::write(&path, b"AVBf").unwrap();
        assert!(partition_size(&path).is_err(), "too short to end in a footer");
    }

    #[test]
    fn the_recovery_health_and_fastboot_services_are_left_to_skyward_to_start() {
        let health = "service vendor.health-recovery /system/bin/hw/android.hardware.health-service.qti_recovery\n    class hal\n    seclabel u:r:hal_health_default:s0\n    user system\n    group system\n    capabilities WAKE_ALARM BLOCK_SUSPEND\n    file /dev/kmsg w\n";
        let disabled = with_service_disabled(health, HEALTH_SERVICE).unwrap();
        assert_eq!(
            disabled,
            "service vendor.health-recovery /system/bin/hw/android.hardware.health-service.qti_recovery\n    disabled\n    class hal\n    seclabel u:r:hal_health_default:s0\n    user system\n    group system\n    capabilities WAKE_ALARM BLOCK_SUSPEND\n    file /dev/kmsg w\n"
        );
        assert_eq!(with_service_disabled(&disabled, HEALTH_SERVICE).unwrap(), disabled, "already disabled is kept");
        let fastboot = "service vendor.fastboot-default /system/bin/hw/android.hardware.fastboot-service.example_recovery\n    class hal\n    seclabel u:r:hal_fastboot_default:s0\n    user system\n    group system\n    interface aidl android.hardware.fastboot.IFastboot/default\n";
        let disabled = with_service_disabled(fastboot, FASTBOOT_SERVICE).unwrap();
        assert_eq!(
            disabled,
            "service vendor.fastboot-default /system/bin/hw/android.hardware.fastboot-service.example_recovery\n    disabled\n    class hal\n    seclabel u:r:hal_fastboot_default:s0\n    user system\n    group system\n    interface aidl android.hardware.fastboot.IFastboot/default\n"
        );
    }

    #[test]
    fn an_init_file_without_the_service_being_disabled_is_refused() {
        assert!(with_service_disabled("service other /system/bin/other\n    class hal\n", HEALTH_SERVICE).is_err());
    }

    #[test]
    fn a_file_without_a_last_newline_keeps_its_last_line() {
        let out = without(b"a=1\nro.build.version.release=13", &BUILD_VERSION);
        assert_eq!(out, b"a=1\n");
        let kept = without(b"a=1\nb=2", &BUILD_VERSION);
        assert_eq!(kept, b"a=1\nb=2");
    }
}

//! What the phone's own secure services need before they will run inside a
//! recovery: the libraries their partitions were built against, and a
//! service directory that knows the phone describes them.

use crate::apex_image::{stage_payload, volatile_root};
use anyhow::{ensure, Context, Result};
use skyward_config::{apex, service_directory};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where a phone keeps the bundles of shared libraries its own partitions
/// were built against, once recovery has mounted them.
///
/// `partitions::mount_point` always mounts `system` at `/mnt/system`, since
/// `/system` holds the recovery ramdisk, and on the phone the installed
/// system keeps its bundles in `/system/apex` (`com.android.runtime.apex` is
/// there): inside the mounted system partition that folder is
/// `/mnt/system/system/apex`. `/mnt/system/apex` is only the empty `/apex`
/// mount point the system image carries, which a running phone covers with
/// tmpfs, so no bundle is ever found there. The other partitions are
/// mounted at the top when the ramdisk already has a folder of their name
/// (`/system_ext/apex` carries `com.android.vndk.v32.apex` on this phone)
/// and under `/mnt` otherwise. The system's folder is tried first, as it is
/// on the running system.
const BUNDLE_DIRS: [&str; 5] = apex::DIRS;

/// Where Android opens its bundles, and the directory of 64-bit libraries
/// inside one.
const BUNDLE_MOUNT: &str = "/apex";
const BUNDLE_LIBS: &str = "lib64";

/// Where the recovery carries the libraries the phone's partitions were
/// built against itself. A recovery that cannot mount the bundle they come
/// from is left with the installed system's copies, which were built for
/// the installed system's programs: a vendor program given those asks for
/// versioned symbols they do not carry, or needs a library the installed
/// system does not have at all, and does not start. These are the bundle
/// the phone was built against, carried whole enough for the programs that
/// use the phone's keys, and they are handed to those programs instead.
const RAMDISK_BUNDLE: &str = "/skyward/vndk";

/// Which build of the vendor interface the phone's own partitions were
/// made for.
pub(crate) const VENDOR_INTERFACE: &str = "ro.vndk.version";

/// Where a recovery looks for the descriptions of the services the running
/// system carries, and the one the recovery writes there of the phone's
/// own.
const RECOVERY_DESCRIPTIONS: &str = "/system/etc/vintf/manifest";
const PHONE_DESCRIPTION: &str = "phone.xml";

/// The name init knows the service directory by, and the program it runs.
const DIRECTORY_SERVICE: &str = service_directory::SERVICE;
const DIRECTORY_PROGRAM: &str = service_directory::PROGRAM;

/// The service directory the installed system carries, and the service
/// init runs it as. It is built against the same libbinder as the phone's
/// own key programs; the one a recovery ships is older, and takes their
/// registration call apart wrongly, turning every service of the newer kind
/// away with no word anywhere.
const INSTALLED_DIRECTORY: &str = service_directory::INSTALLED_PROGRAM;
const INSTALLED_SERVICE: &str = service_directory::INSTALLED_SERVICE;

/// Where init says which process each of its services runs as, one
/// property per service, the service's name following this.
const SERVICE_PIDS: &str = "init.svc_debug_pid.";

/// How long a service init starts again may take to register again.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(10);

/// How long init may take to see a service it stopped gone.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);

/// The loader a program built to run before anything is mounted asks for,
/// and where the installed system keeps the one it was built for: in the
/// bundle that carries the rest of its own runtime.
const EARLY_LOADER: &str = "/system/bin/bootstrap/linker64";
const RUNTIME_BUNDLE: &str = "com.android.runtime";
const BUNDLE_LOADER: &str = "bin/linker64";
/// The loader of the installed system as its own partitions carry it, for a
/// recovery that cannot open the runtime bundle it is also in.
const INSTALLED_LOADER: &str = "/mnt/system/system/bin/bootstrap/linker64";

/// Which programs may register which hardware services, and where the
/// directory for those services looks for that.
const SERVICE_LABELS: &str = "/mnt/system/system/etc/selinux/plat_hwservice_contexts";
const RECOVERY_LABELS: &str = "/system/etc/selinux";

/// The labels the newer (AIDL) service directory reads when it decides
/// what may register with it. A recovery carries the labels for the older
/// kind on some phones but not these, so a service of the newer kind is
/// turned away even where the phone describes it.
const SERVICE_CONTEXTS: [&str; 2] = [
    "/mnt/system/system/etc/selinux/plat_service_contexts",
    "/mnt/system/system/etc/selinux/plat_keystore2_key_contexts",
];

/// What the phone's key programs expect of a running Android: the recovery's
/// own service directory never says it is ready, clients built against a
/// newer libbinder wait on that before they will register, and this phone's
/// gatekeeper has to be told not to reach for its SPU.
const DIRECTORY_READY: &str = "servicemanager.ready";
const GATEKEEPER_NO_SPU: &str = "vendor.gatekeeper.disable_spu";
const CRYPTO_READY: &str = "crypto.ready";

/// Where the kernel exposes whether its SELinux rules are enforced.
const SELINUX_ENFORCE: &str = "/sys/fs/selinux/enforce";

/// Leave the phone's SELinux rules unenforced for this run. The loop driver
/// reads a bundle's backing file in a kernel thread, which the phone's rules
/// stop from using the file recovery holds open, and the read then fails as
/// an I/O error. The dynamic linker reads libraries as they are needed, so
/// the rules stay unenforced for the rest of the run rather than being put
/// back after the bundles are opened.
const RULES_LEFT_UNENFORCED: &str = "the phone's own rules are left unenforced, so that the bundles it keeps its libraries in can be read";

fn rules_are_unenforced(text: &str) -> bool {
    text.trim() == "0"
}

fn rules_cannot_be_left(error: &dyn std::fmt::Display) -> String {
    format!("the phone's own rules cannot be left unenforced: {error}")
}

pub fn leave_rules_unenforced() {
    let path = Path::new(SELINUX_ENFORCE);
    let was = fs::read_to_string(path).unwrap_or_default();
    if rules_are_unenforced(&was) {
        return;
    }
    match fs::write(path, "0") {
        Ok(()) => {
            skyward_sys::kmsg(RULES_LEFT_UNENFORCED).unwrap_or(());
        }
        Err(e) => {
            skyward_sys::kmsg(&rules_cannot_be_left(&e)).unwrap_or(());
        }
    }
}

/// Give the newer service directory the labels and the properties it needs
/// before any of the phone's key programs register with it. A label the
/// installed system does not carry is left out; a property already set is
/// left as it is.
pub fn prepare_service_directory() -> Result<bool> {
    let mut changed = false;
    // Before anything registers: the directory the phone's keys can talk to.
    // init runs the installed system's own service for it; the stock service
    // stays for the early boot before the installed system is mounted.
    if Path::new(INSTALLED_DIRECTORY).is_file() {
        skyward_sys::kmsg("the service directory is the installed system's, which the phone's keys are built against")?;
    }
    let into = Path::new(RECOVERY_LABELS);
    fs::create_dir_all(into).with_context(|| format!("make {}", into.display()))?;
    fs::set_permissions(into, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .with_context(|| format!("open {} to every user", into.display()))?;
    for from in SERVICE_CONTEXTS {
        let from = Path::new(from);
        if !from.is_file() {
            skyward_sys::kmsg(&format!("the installed system carries no {}", from.display()))?;
            continue;
        }
        let to = into.join(from.file_name().expect("a named file"));
        // The recovery ships labels written for the policy it runs under, and
        // they already name the hardware services of the newer kind. The
        // installed system names those in its vendor partition instead, so
        // its copy is only taken where the recovery has none of its own.
        if to.is_file() {
            skyward_sys::kmsg(&format!("the service directory keeps its own {}", to.display()))?;
            continue;
        }
        fs::copy(from, &to).with_context(|| format!("copy {} to {}", from.display(), to.display()))?;
        changed = true;
        fs::set_permissions(&to, std::os::unix::fs::PermissionsExt::from_mode(0o644))
            .with_context(|| format!("let every user read {}", to.display()))?;
        skyward_sys::kmsg(&format!("the service directory is given {}", to.display()))?;
    }
    for (name, value) in [(DIRECTORY_READY, "true"), (GATEKEEPER_NO_SPU, "true"), (CRYPTO_READY, "1")] {
        skyward_sys::set_prop(name, value).with_context(|| format!("set {name}"))?;
        skyward_sys::kmsg(&format!("{name} is {value}, as the phone's keys expect"))?;
    }
    Ok(changed)
}

/// The service directory whose program is run: the installed system's where
/// the phone carries one, the recovery's otherwise.
fn directory_program() -> &'static str {
    match Path::new(INSTALLED_DIRECTORY).is_file() {
        true => INSTALLED_DIRECTORY,
        false => DIRECTORY_PROGRAM,
    }
}

/// The process serving the service directory, whichever program it is.
fn directory_running() -> Option<u32> {
    crate::services::running(directory_program()).or_else(|| crate::services::running(DIRECTORY_PROGRAM))
}

/// The process serving the installed system's service directory, if init
/// has it running.
fn installed_running() -> Option<u32> {
    crate::services::running(INSTALLED_DIRECTORY)
}

/// The driver the phone's hardware services talk over, as they expect to
/// find it and as a recovery has it.
const HARDWARE_DRIVER: &str = "/dev/hwbinder";
const HARDWARE_DRIVER_NODE: &str = "/dev/binderfs/hwbinder";

/// The driver's other domain, which the phone's vendor programs talk over.
/// The WLAN's supplicant is a vendor AIDL service, and it registers with the
/// vendor directory over this one; kebab's port found the same: without it
/// the supplicant says "Deiniting aidl control" three milliseconds after
/// reading its interface version, and takes away the socket it just made.
const VENDOR_DRIVER: &str = "/dev/vndbinder";
const VENDOR_DRIVER_NODE: &str = "/dev/binderfs/vndbinder";


/// The directory for those services is itself one of them, and it turns
/// itself off when the running system does not describe it.
const HARDWARE_DIRECTORY: &str = "android.hidl.manager@1.2::IServiceManager/default";

/// What says the directory is off. It is read by the services, and in a
/// recovery there is nothing else to set it.
const DIRECTORY_OFF: &str = "hwservicemanager.disabled";

/// Where a recovery is given the descriptions of the services the running
/// system carries. A recovery has no framework of its own, so this is read
/// as the framework's description of what it offers.
const RECOVERY_MANIFEST: &str = "/system/etc/vintf/manifest.xml";

/// What the directory for the phone's hardware services of the older kind
/// needs before it will run inside a recovery. The program is the installed
/// system's own: it is built to run before any partition is mounted, so it
/// asks for a loader under a name a recovery does not carry; it decides what
/// may register from labels a recovery does not carry either; and it reads
/// the driver under a name that a recovery, which has the driver's own
/// filesystem, does not have.
///
/// `wanted` names the hardware services that will be asked for.
pub fn prepare_hardware_directory(wanted: &[String]) -> Result<()> {
    // A loader and the lowest libraries are built together and agree
    // between them on how a program's own storage is laid out, so the
    // installed system's programs are loaded by the installed system's
    // loader rather than by the older one a recovery carries.
    let loader = Path::new(EARLY_LOADER);
    // The runtime bundle is a bundle of the installed system, which the
    // recovery opens by mounting its image: on a phone whose storage the
    // recovery cannot mount that way, the same loader is still in the
    // installed system's own folder, mounted along with it.
    let from = match bundle(RUNTIME_BUNDLE) {
        Ok(at) => at.map(|at| at.join(BUNDLE_LOADER)).filter(|p| p.is_file()),
        Err(e) => {
            skyward_sys::kmsg(&format!("the runtime bundle is not open, so its loader is taken from the installed system: {e:#}"))
                .unwrap_or(());
            None
        }
    }
    .or_else(|| Some(INSTALLED_LOADER).map(PathBuf::from).filter(|p| p.is_file()))
    .with_context(|| {
        format!("the installed system carries neither an open {RUNTIME_BUNDLE} nor {INSTALLED_LOADER}, which holds the loader its own programs ask for")
    })?;
    let dir = loader.parent().expect("the loader is in a directory");
    fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
    // Made under the recovery's own umask the folder is root's alone, and
    // the programs that ask for this loader run as the users their init
    // scripts name: as the system's own folder is, it is open to all.
    fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .with_context(|| format!("open {} to every user", dir.display()))?;
    if loader.exists() {
        fs::remove_file(loader).with_context(|| format!("take away {}", loader.display()))?;
    }
    std::os::unix::fs::symlink(&from, loader).with_context(|| format!("point {} at {}", loader.display(), from.display()))?;
    let driver = Path::new(HARDWARE_DRIVER);
    if !driver.exists() {
        std::os::unix::fs::symlink(HARDWARE_DRIVER_NODE, driver)
            .with_context(|| format!("point {HARDWARE_DRIVER} at {HARDWARE_DRIVER_NODE}"))?;
    }
    // The system's own init opens the driver to every program, as it does
    // /dev/binder; a recovery's, which uses none of it, leaves it root's
    // alone, and the directory and the services that register with it run
    // as the users their init scripts name.
    fs::set_permissions(driver, std::os::unix::fs::PermissionsExt::from_mode(0o666))
        .with_context(|| format!("open {HARDWARE_DRIVER} to every program"))?;
    // The driver's vendor domain is made the same way, for the programs that
    // register with its own directory. A recovery that has no vendor
    // programs to start never needs it; this one does.
    let vendor = Path::new(VENDOR_DRIVER);
    if !vendor.exists() && Path::new(VENDOR_DRIVER_NODE).exists() {
        std::os::unix::fs::symlink(VENDOR_DRIVER_NODE, vendor)
            .with_context(|| format!("point {VENDOR_DRIVER} at {VENDOR_DRIVER_NODE}"))?;
        fs::set_permissions(vendor, std::os::unix::fs::PermissionsExt::from_mode(0o666))
            .with_context(|| format!("open {VENDOR_DRIVER} to every program"))?;
    }
    let from = Path::new(SERVICE_LABELS);
    let into = Path::new(RECOVERY_LABELS).join(from.file_name().expect("a named file"));
    fs::create_dir_all(RECOVERY_LABELS).with_context(|| format!("make {RECOVERY_LABELS}"))?;
    // The directory reads both of these as the user its init script names,
    // and what the recovery makes under its own umask is root's alone: they
    // are given the modes the system's own copies have.
    fs::set_permissions(RECOVERY_LABELS, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .with_context(|| format!("open {RECOVERY_LABELS} to every user"))?;
    fs::copy(from, &into).with_context(|| format!("copy {} to {}", from.display(), into.display()))?;
    fs::write(RECOVERY_MANIFEST, describe_hardware(wanted)?).with_context(|| format!("write {RECOVERY_MANIFEST}"))?;
    fs::set_permissions(RECOVERY_MANIFEST, std::os::unix::fs::PermissionsExt::from_mode(0o644))
        .with_context(|| format!("let every user read {RECOVERY_MANIFEST}"))?;
    // The directory turns itself off when it cannot find its own
    // description, and a run of it before this was written may have left
    // that behind.
    skyward_sys::set_prop(DIRECTORY_OFF, "false")?;
    Ok(())
}

/// The description a recovery offers of the hardware services that will be
/// asked for, and of the directory they are asked of. Each is named as the
/// package it is in and the rest of its name, which is how a description
/// holds the two.
fn describe_hardware(wanted: &[String]) -> Result<String> {
    let mut out = String::from("<manifest version=\"1.0\" type=\"framework\">\n");
    for name in std::iter::once(HARDWARE_DIRECTORY).chain(wanted.iter().map(String::as_str)) {
        let (package, rest) = name
            .split_once('@')
            .with_context(|| format!("{name} does not read as a hardware service's name"))?;
        out.push_str("    <hal format=\"hidl\">\n");
        out.push_str(&format!("        <name>{package}</name>\n"));
        out.push_str("        <transport>hwbinder</transport>\n");
        out.push_str(&format!("        <fqname>@{rest}</fqname>\n"));
        out.push_str("    </hal>\n");
    }
    out.push_str("</manifest>\n");
    Ok(out)
}

/// Open the bundle of libraries the phone's own partitions were built
/// against and give the directory they are in. A phone whose partitions
/// need no bundle has none to open.
pub fn libraries() -> Result<Option<PathBuf>> {
    let Some(version) = skyward_sys::prop(VENDOR_INTERFACE) else { return Ok(None) };
    // Every phone has these libraries in its vendor interface bundle, and a
    // recovery that cannot mount that bundle carries the few its own
    // programs need in its ramdisk instead. Whatever keeps the bundle
    // closed here is told of, and the callers are left to go on without it
    // rather than keeping the recovery from starting.
    match bundle(&format!("com.android.vndk.v{version}")) {
        Ok(at) => Ok(at.map(|at| at.join(BUNDLE_LIBS))),
        Err(e) => {
            skyward_sys::kmsg(&format!("the vendor interface's libraries are not open: {e:#}"))?;
            carried()
        }
    }
}

/// The libraries the phone's partitions were built against as the recovery
/// carries them itself, where it carries any: the programs that use the
/// phone's keys are given these rather than the installed system's, which
/// were built for other programs and are a generation apart.
fn carried() -> Result<Option<PathBuf>> {
    let at = PathBuf::from(RAMDISK_BUNDLE);
    if !at.is_dir() {
        return Ok(None);
    }
    let held = fs::read_dir(&at).with_context(|| format!("read {}", at.display()))?.filter_map(|e| e.ok()).count();
    skyward_sys::kmsg(&format!(
        "the libraries the phone's partitions were built against are taken from the recovery's own {}, which holds {held} of them",
        at.display()
    ))?;
    Ok(Some(at))
}

/// Extract the bundle of this name into the recovery's own run folder and
/// open it there, and give where its files are mounted. A bundle the phone
/// does not carry gives nothing; one already open is left as it is. The
/// phone's bundles lie on a dynamic partition whose files a loop device in
/// recovery reads as I/O errors, so the payload is copied to memory first.
fn bundle(name: &str) -> Result<Option<PathBuf>> {
    let at = Path::new(BUNDLE_MOUNT).join(name);
    if skyward_block::mount::is_mount_point(&at)? {
        return Ok(Some(at));
    }
    let Some(file) = apex::first_present(&BUNDLE_DIRS, name, |path| path.is_file()) else {
        return Ok(None);
    };
    skyward_sys::kmsg(&format!("opening library bundle {name} from {}", file.display()))?;
    // A loop device needs its backing file to live in memory: backing on
    // the dynamic partition reads as I/O errors in recovery, and backing
    // in the recovery's rootfs keeps the loop alive over storage an
    // installer must be able to release. /tmp is the init tmpfs.
    let root = volatile_root()?;
    let (image, length) = match stage_payload(&file, &root) {
        Ok(staged) => staged,
        Err(error) => {
            let _ = skyward_sys::kmsg(&format!(
                "library bundle {name} could not be staged from {} under {}: {error:#}",
                file.display(),
                root.display()
            ));
            return Err(error).with_context(|| format!("stage the payload of {name} from {}", file.display()));
        }
    };
    skyward_sys::kmsg(&format!(
        "library bundle {name} uses volatile staging {} ({length} bytes) from {}",
        image.display(),
        file.display()
    ))?;
    let device = match skyward_block::loopdev::attach(&image, 0, length) {
        Ok(device) => device,
        Err(error) => {
            let _ = fs::remove_file(&image);
            let _ = skyward_sys::kmsg(&format!(
                "library bundle {name} could not attach {} to a loop device: {error:#}",
                image.display()
            ));
            return Err(error).with_context(|| format!("attach staged payload {} to a loop device", image.display()));
        }
    };
    skyward_sys::kmsg(&format!("library bundle {name} is backed by loop device {} ({length} bytes)", device.display()))?;
    let mounted = (|| -> Result<&'static str> {
        fs::create_dir_all(&at).with_context(|| format!("make {}", at.display()))?;
        skyward_block::mount::mount_ro(&device, &at)
    })();
    match mounted {
        Ok(filesystem) => {
            skyward_sys::kmsg(&format!("library bundle {name} is mounted at {} as {filesystem}", at.display()))?;
            Ok(Some(at))
        }
        Err(error) => {
            let _ = skyward_sys::kmsg(&format!(
                "library bundle {name} could not be mounted at {} from loop device {}: {error:#}",
                at.display(),
                device.display()
            ));
            // Only the loop just created from this exact private file is
            // ours to clear; if its ownership cannot be confirmed, keep
            // the backing file rather than leave a loop reading nothing.
            match skyward_block::loopdev::detach_owned(&device, &image) {
                Ok(()) => {
                    let _ = fs::remove_file(&image);
                    Err(error).with_context(|| format!("mount {name} at {}", at.display()))
                }
                Err(cleanup) => {
                    let message = format!("owned APEX loop cleanup failed; backing retained: {cleanup:#}");
                    let _ = skyward_sys::kmsg(&format!("library bundle {name}: {message}"));
                    Err(error).context(message)
                }
            }
        }
    }
}

fn directory_state_line(
    installed: bool,
    switching: bool,
    unknown: bool,
    rewritten: usize,
    labels_changed: bool,
    running: Option<u32>,
    state: Option<String>,
) -> String {
    format!(
        "service directory: installed={installed} switching={switching} unknown={unknown} rewritten={rewritten} labels_changed={labels_changed} running={running:?} state={state:?}"
    )
}

fn directory_timeout_line(was: Option<u32>, running: Option<u32>, reachable: bool, state: Option<String>) -> String {
    format!("service directory did not come back: was={was:?} running={running:?} reachable={reachable} init.svc.{INSTALLED_SERVICE}={state:?}")
}

/// Tell the phone's service directory of the services in `wanted`, which
/// the phone's own programs register and the recovery itself may serve.
/// The directory turns away a hardware service the running system does
/// not describe, and a recovery starts up describing only the few services
/// of its own. The recovery writes one description of its own for them
/// all: where a phone tells of a service differs from phone to phone, in a
/// description of one program or in the one a whole partition shares, and
/// the directory reads the whole of its description directory at once, so
/// that one file it cannot make sense of leaves it describing nothing.
pub fn publish_descriptions(wanted: &[String]) -> Result<()> {
    // The newer service directory reads its labels once, and a run of it
    // before these were there has to start again to see them. Give them to
    // it, and the properties its clients wait on, before it is restarted.
    let labels_changed = prepare_service_directory()?;
    let into = Path::new(RECOVERY_DESCRIPTIONS);
    fs::create_dir_all(into).with_context(|| format!("make {}", into.display()))?;
    // Both directories read these as the users their init scripts name,
    // and what the recovery makes under its own umask is root's alone: the
    // folder and the description are given the modes the system's own have.
    fs::set_permissions(into, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .with_context(|| format!("open {} to every user", into.display()))?;
    let to = into.join(PHONE_DESCRIPTION);
    // A service told of twice has the directory take none of what it
    // reads, so what the descriptions the recovery ships with tell of
    // already, as they do of the boot control on some phones, is left out.
    let mut shipped = vec![PathBuf::from(RECOVERY_MANIFEST)];
    for entry in fs::read_dir(into).with_context(|| format!("read {}", into.display()))? {
        shipped.push(entry.with_context(|| format!("read {}", into.display()))?.path());
    }
    let mut told = Vec::new();
    for path in shipped.iter().filter(|p| **p != to && p.extension().is_some_and(|e| e == "xml") && p.is_file()) {
        let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let services = skyward_programs::description::read(&text).with_context(|| format!("read {}", path.display()))?;
        told.extend(services.iter().map(skyward_programs::description::Described::name));
    }
    let untold: Vec<String> = wanted.iter().filter(|name| !told.contains(name)).cloned().collect();
    fs::write(&to, skyward_programs::description::offering(&untold)?).with_context(|| format!("write {}", to.display()))?;
    fs::set_permissions(&to, std::os::unix::fs::PermissionsExt::from_mode(0o644)).with_context(|| format!("let every user read {}", to.display()))?;
    let rewritten = say_framework(into)?;
    // The directory reads the descriptions once and keeps to them, so one
    // that read them before these were written has to start again to see
    // these. One an earlier run of the recovery service had start again
    // knows them already, and is left with what has registered with it
    // since.
    let binder = skyward_binder::driver::Binder::open()?;
    // The first it does not know described settles that it starts again.
    let mut unknown = false;
    for name in wanted {
        if !skyward_binder::service::declared(&binder, name).with_context(|| format!("ask the service directory whether it knows {name} described"))? {
            unknown = true;
            break;
        }
    }
    // The installed system's service directory cannot stand in for the
    // stock one under the same service: init starts the stock one before
    // the installed system is mounted. Once the system is mounted, the
    // stock service is stopped and init starts the installed one, which
    // takes the service name over from it. A later restart asks init to
    // start that service again.
    let installed = Path::new(INSTALLED_DIRECTORY).is_file();
    let switching = installed && installed_running().is_none();
    skyward_sys::kmsg(&directory_state_line(
        installed,
        switching,
        unknown,
        rewritten,
        labels_changed,
        directory_running(),
        skyward_sys::prop(&format!("init.svc.{INSTALLED_SERVICE}")),
    ))
    .unwrap_or(());
    if switching || unknown || rewritten > 0 || labels_changed {
        // It comes back knowing nothing of what had registered with it,
        // and nothing registers again by itself, so init starts each of
        // those services again, as the installed system's init does
        // whenever its directory restarts. The recovery's hardware services
        // run through the installed system's runtime linker with its
        // libraries, so they speak its binder protocol and can register
        // again with the installed directory.
        let registered = registered()?;
        let was = directory_running();
        if switching {
            skyward_sys::kmsg(&format!(
                "service directory: stop {DIRECTORY_SERVICE} (running={was:?}), then start {INSTALLED_SERVICE} through {}",
                service_directory::INSTALLED_LINKER
            ))
            .unwrap_or(());
            let stopping = Instant::now();
            skyward_sys::set_prop("ctl.stop", DIRECTORY_SERVICE).context("have init stop the recovery's own service directory")?;
            let stopped = format!("init.svc.{DIRECTORY_SERVICE}");
            skyward_sys::wait_prop(&stopped, "stopped", STOP_TIMEOUT)
                .with_context(|| format!("wait for init to stop the recovery's own service directory after {} ms", stopping.elapsed().as_millis()))?;
            skyward_sys::kmsg(&format!("service directory: {DIRECTORY_SERVICE} stopped after {} ms", stopping.elapsed().as_millis())).unwrap_or(());
            skyward_sys::set_prop("ctl.start", INSTALLED_SERVICE).context("have init start the installed system's service directory")?;
            // Every end this process opens from here on starts with the
            // installed system's mark, as a call that went through would
            // have taught it: the directory it starts now is the installed
            // system's, and a call written with the recovery's own mark
            // would be turned away once before the end learned its mark.
            skyward_binder::driver::remember_mark(skyward_binder::parcel::MARK_SYSTEM);
        } else if installed {
            skyward_sys::kmsg(&format!(
                "service directory: restart {INSTALLED_SERVICE} (running={was:?}) for unknown={unknown} rewritten={rewritten} labels_changed={labels_changed}"
            ))
            .unwrap_or(());
            skyward_sys::set_prop("ctl.restart", INSTALLED_SERVICE).context("have the installed system's service directory start again")?;
        } else {
            skyward_sys::kmsg(&format!("service directory: restart {DIRECTORY_SERVICE} (running={was:?})")).unwrap_or(());
            skyward_sys::set_prop("ctl.restart", DIRECTORY_SERVICE).context("have the service directory start again")?;
        }
        answering_again(was)?;
        register_again(&registered)?;
    }
    Ok(())
}

/// What has registered with the service directory, each with the init
/// service whose process serves it; the directory's own entry is left out.
fn registered() -> Result<Vec<(String, String)>> {
    let Some(directory) = directory_running() else { return Ok(Vec::new()) };
    let binder = skyward_binder::driver::Binder::open()?;
    let started = skyward_sys::props(SERVICE_PIDS);
    let mut out = Vec::new();
    for name in skyward_binder::service::names(&binder)? {
        let Some(service) = skyward_binder::service::find(&binder, &name)? else { continue };
        let pid = skyward_binder::service::pid(&service).with_context(|| format!("ask which process serves {name}"))?;
        if pid == directory {
            continue;
        }
        let (prop, _) = started
            .iter()
            .find(|(_, value)| value.parse() == Ok(pid))
            .with_context(|| format!("{name} is served by process {pid}, which init does not run, so nothing would register it again"))?;
        out.push((name, prop[SERVICE_PIDS.len()..].to_string()));
    }
    Ok(out)
}

/// Have init start again the services behind what had registered, and wait
/// until each name is registered once more. A restart through init waits
/// out the pause it keeps between two starts of a service, seconds after
/// the service last started; stopping it and starting it does not.
fn register_again(registered: &[(String, String)]) -> Result<()> {
    let services: BTreeSet<&str> = registered.iter().map(|(_, service)| service.as_str()).collect();
    for service in &services {
        skyward_sys::set_prop("ctl.stop", service).with_context(|| format!("have init stop {service}"))?;
    }
    for service in &services {
        skyward_sys::wait_prop(&format!("init.svc.{service}"), "stopped", STOP_TIMEOUT)?;
        skyward_sys::set_prop("ctl.start", service).with_context(|| format!("have init start {service} again"))?;
    }
    let binder = skyward_binder::driver::Binder::open()?;
    let until = Instant::now() + REGISTER_TIMEOUT;
    for (name, service) in registered {
        while skyward_binder::service::find(&binder, name)?.is_none() {
            ensure!(Instant::now() < until, "{name} has not registered again since init started {service} again");
            std::thread::sleep(Duration::from_millis(50));
        }
        skyward_sys::kmsg(&format!("{name} registered again from {service}"))?;
    }
    Ok(())
}

/// A description of what the running system offers, rather than of what
/// the phone's own partitions carry. A recovery publishes a description
/// into the place both readers take as the framework's, and the newer of
/// the two readers drops the whole set over one description that says it
/// is the phone's.
fn as_framework(text: &str) -> String {
    text.replace("type=\"device\"", "type=\"framework\"").replace("type='device'", "type='framework'")
}

/// Say the same of the descriptions already there, which a recovery ships
/// with, and give how many had to be rewritten.
fn say_framework(dir: &Path) -> Result<usize> {
    let mut rewritten = 0;
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let path = entry.with_context(|| format!("read {}", dir.display()))?.path();
        if path.extension().is_none_or(|e| e != "xml") {
            continue;
        }
        let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let said = as_framework(&text);
        if said != text {
            fs::write(&path, said).with_context(|| format!("rewrite {}", path.display()))?;
            rewritten += 1;
        }
    }
    Ok(rewritten)
}

/// Wait until the service directory is a new process and takes calls
/// again. init is only asked to restart it, so for a moment the one that
/// has not read the new descriptions is still the one answering.
fn answering_again(was: Option<u32>) -> Result<()> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let now = directory_running();
        // Looking the directory up in itself answers nothing, and that it
        // answers at all is the whole question.
        if now.is_some() && now != was && crate::services::reachable() {
            return Ok(());
        }
        if std::time::Instant::now() >= until {
            let reaches = crate::services::reachable();
            let state = skyward_sys::prop(&format!("init.svc.{INSTALLED_SERVICE}"));
            skyward_sys::kmsg(&directory_timeout_line(was, now, reaches, state)).unwrap_or(());
            anyhow::bail!("the service directory did not come back");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_are_left_alone_when_they_are_already_unenforced() {
        assert!(rules_are_unenforced("0"));
        assert!(rules_are_unenforced("0\n"));
        assert!(rules_are_unenforced("  0\t"));
        assert!(!rules_are_unenforced("1"));
        assert!(!rules_are_unenforced(""));
    }

    #[test]
    fn leaving_the_rules_unenforced_logs_the_result_or_the_reason() {
        assert_eq!(
            RULES_LEFT_UNENFORCED,
            "the phone's own rules are left unenforced, so that the bundles it keeps its libraries in can be read"
        );
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert_eq!(rules_cannot_be_left(&error), "the phone's own rules cannot be left unenforced: denied");
    }

    #[test]
    fn the_service_directory_diagnostics_distinguish_not_started_exited_and_no_answer() {
        let running = directory_state_line(true, false, false, 0, false, Some(798), Some("running".into()));
        assert_eq!(
            running,
            "service directory: installed=true switching=false unknown=false rewritten=0 labels_changed=false running=Some(798) state=Some(\"running\")"
        );
        let not_started = directory_timeout_line(None, None, false, Some("stopped".into()));
        assert_eq!(
            not_started,
            "service directory did not come back: was=None running=None reachable=false init.svc.servicemanager.installed=Some(\"stopped\")"
        );
        let exited = directory_timeout_line(Some(683), None, false, Some("restarting".into()));
        assert_eq!(
            exited,
            "service directory did not come back: was=Some(683) running=None reachable=false init.svc.servicemanager.installed=Some(\"restarting\")"
        );
        let no_answer = directory_timeout_line(Some(683), Some(798), false, Some("running".into()));
        assert_eq!(
            no_answer,
            "service directory did not come back: was=Some(683) running=Some(798) reachable=false init.svc.servicemanager.installed=Some(\"running\")"
        );
    }

    #[test]
    fn stopping_the_service_directory_outlasts_both_of_inits_waits() {
        assert!(STOP_TIMEOUT >= Duration::from_secs(15));
    }

}

//! The phone's own programs that use the keys its secure world keeps.
//! Which they are and how each is started is read from the installed
//! system's own partitions, as its init and its service directories read
//! them, so no phone is told of them by hand, and a system that names them
//! otherwise after an update is followed as it is.

use anyhow::{Context, Result};
use skyward_config::Service;
use skyward_programs::naming::{self, Does};
use skyward_programs::phone::{self, Partition, Phone, PARTITIONS};
use skyward_programs::secure::{self, Driver, Step};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the partitions of an installed system say that the recovery acts
/// on.
pub struct Found {
    /// Every service of the newer kind the phone describes: what its own
    /// service directory takes from the programs that register them, and
    /// what the recovery's is told of, so that each of the phone's
    /// programs registers there all it registers on the phone.
    pub described: Vec<String>,
    /// What to do to use the phone's keys, in order, or why the partitions
    /// do not say.
    pub steps: Result<Vec<Step>>,
}

/// What the partitions of the slot's installed system say. Which build of
/// the hardware a partition describes the phone's init may name itself as
/// the phone starts, by a script that runs before it reads those
/// descriptions; where that script leaves the name unset, the recovery
/// names it as the phone's own script would have named it, from what the
/// kernel knows, once the phone's own steps have run.
///
/// `libraries` is where the libraries the phone's partitions were built
/// against are opened, on a phone that carries them as a bundle of their
/// own: each of its programs is given the folder among its own.
pub fn found(slot: skyward_vab::Slot, libraries: Option<&Path>) -> Result<Found> {
    name_the_slot(slot)?;
    let mut phone = read(slot, libraries)?;
    let unnamed = naming::steps(&phone)?;
    if !unnamed.is_empty() {
        name(&unnamed)?;
        phone = read(slot, libraries)?;
    }
    // A script the phone carries and init passes over is the same here: it
    // is named in the log, so that a phone whose scripts a later update
    // changes is not left unexplained, and so that the reading goes on.
    for unread in &phone.unread {
        skyward_sys::kmsg(&format!("a script is passed over as the phone's init passes it over: {unread}"))?;
    }
    Ok(Found { described: phone.told_of(), steps: secure::steps(&phone) })
}

/// The property that tells the programs of the phone's own which slot it
/// runs from, which init makes of the bootloader's `androidboot.slot_suffix`
/// before it reads any script.
const SLOT_SUFFIX: &str = "ro.boot.slot_suffix";

/// Say which slot the phone runs from where the recovery knows it and the
/// property the phone's own programs read it from is not there. The
/// bootloader passes the suffix to a recovery in the bootconfig as often as
/// it does not, and a program of the phone's that asks the property which
/// slot it runs from is then told nothing and leaves: the boot control is
/// one, and a recovery whose boot control leaves holds no slot to start
/// next. The recovery has mounted the slot's partitions already, so it
/// knows the suffix whether or not the property says it.
fn name_the_slot(slot: skyward_vab::Slot) -> Result<()> {
    name_the_hardware();
    if skyward_sys::prop(SLOT_SUFFIX).is_some_and(|suffix| !suffix.is_empty()) {
        return Ok(());
    }
    let suffix = slot.suffix();
    match skyward_sys::set_prop(SLOT_SUFFIX, suffix) {
        Ok(()) => skyward_sys::kmsg(&format!(
            "{SLOT_SUFFIX} is {suffix}, as the partitions the recovery mounted are the slot's"
        )),
        Err(e) => {
            let _ = skyward_sys::kmsg(&format!("{SLOT_SUFFIX} stays unset, and the recovery runs from {suffix}: {e:#}"));
            Ok(())
        }
    }
}

/// The name of the hardware a program of the phone's opens the file its
/// partition keeps its mounts in by, which a program that is handed its
/// mounts by init never reads and one that reads them itself cannot do
/// without. The phone's init takes it from the device tree; a recovery whose
/// init is busy mounting the partitions by hand may not have set it, and a
/// program started from here then looks for `/fstab.` and finds nothing.
const HARDWARE: &str = "ro.hardware";
const BOOT_HARDWARE: &str = "ro.boot.hardware";

/// Put the hardware's name where a program of the phone's reads it, from the
/// name the bootloader gave it, where the recovery has not made it yet.
fn name_the_hardware() {
    if skyward_sys::prop(HARDWARE).is_some_and(|name| !name.is_empty()) {
        return;
    }
    let Some(name) = skyward_sys::prop(BOOT_HARDWARE).filter(|name| !name.is_empty()) else { return };
    match skyward_sys::set_prop(HARDWARE, &name) {
        Ok(()) => {
            let _ = skyward_sys::kmsg(&format!("{HARDWARE} is {name}, as the bootloader named the hardware"));
        }
        Err(e) => {
            let _ = skyward_sys::kmsg(&format!("{HARDWARE} stays unset and the bootloader named the hardware {name}: {e:#}"));
        }
    }
}

/// The name of the chip in the phone, read from where the kernel keeps it,
/// lowercased as the phone's own script writes it: none on a phone whose
/// kernel says nothing there.
const MACHINE: &str = "/sys/devices/soc0/machine";

/// The name the phone's init gives the build of the hardware before it
/// reads the descriptions of its own services, which names the file each
/// partition describes itself in (`manifest_<build>.xml`), and the program
/// the phone runs to work it out.
const SOC_NAME: &str = "ro.vendor.qti.soc_name";

/// Name the build of the hardware where the phone's init would have and the
/// script that does it could not: the phone's script is all that sets
/// `ro.vendor.qti.soc_name`, and it is a shell script that calls `setprop`,
/// which the recovery's own `toolbox` and the vendor's are not the same
/// one, so the call fails where the vendor's is found first and the whole
/// chain that names the build (and so which description of each partition
/// to read) stops there. The kernel always knows which chip it runs on, so
/// the name is taken from there, lowercased as the script writes it. A
/// phone whose init needs none of this is left as it is.
fn name_the_build() -> Result<()> {
    if skyward_sys::prop(SOC_NAME).is_some_and(|name| !name.is_empty()) {
        return Ok(());
    }
    let machine = match std::fs::read_to_string(MACHINE) {
        Ok(machine) => machine.trim().to_ascii_lowercase(),
        Err(e) => {
            let _ = skyward_sys::kmsg(&format!("{SOC_NAME} stays unset, and {MACHINE} is not read to name it: {e}"));
            return Ok(());
        }
    };
    if machine.is_empty() {
        return Ok(());
    }
    match skyward_sys::set_prop(SOC_NAME, &machine) {
        Ok(()) => skyward_sys::kmsg(&format!("{SOC_NAME} is {machine}, named from {MACHINE} as the phone's own script would have named it")),
        Err(e) => {
            let _ = skyward_sys::kmsg(&format!("{SOC_NAME} stays unset, and {MACHINE} names the build {machine}: {e:#}"));
            Ok(())
        }
    }
}

/// The phone as the partitions of the slot's installed system describe it,
/// read with the properties its init has as it reads them: the
/// bootloader's, with those the recovery has set beside them as the
/// phone's init sets them, and the installed build's. `libraries` is as
/// [`found`] takes it.
fn read(slot: skyward_vab::Slot, libraries: Option<&Path>) -> Result<Phone> {
    let properties = skyward_info::installed_props(slot)?;
    let mounted = skyward_vab::mounted_partitions(slot)?;
    let mut partitions = Vec::new();
    for name in PARTITIONS {
        let named = format!("{name}{}", slot.suffix());
        let partition = mounted.iter().find(|m| m.partition == named).with_context(|| format!("{named} is not mounted"))?;
        partitions.push(Partition::mounted(name, &partition.mount_point));
    }
    Phone::read(partitions, properties, libraries)
}

/// Expand a property value as init does with the properties as they stand
/// when the phone's init sets the property. Where the phone's own script
/// that names the build left that name unset, as a script whose setprop
/// cannot run does, name it from the kernel as that script would have and
/// expand again. Where the script set the name, the recovery writes no
/// second time, which init would refuse on a property set for good.
fn expand_naming(value: &str, property: impl Fn(&str) -> Option<String>, name_build: impl FnOnce() -> Result<()>) -> Result<Option<String>> {
    let mut expanded = phone::expand(value, &property);
    if expanded.is_none() && value.contains(SOC_NAME) {
        name_build()?;
        expanded = phone::expand(value, &property);
    }
    Ok(expanded)
}

/// Do what the phone's init does to name the builds its partitions
/// describe: run each program to its end, and set each property to its
/// value as the properties stand by then, the programs having set theirs.
/// Init goes on however a program ends, and a property whose value names
/// one nobody has set stays unset, as init leaves it.
fn name(does: &[Does]) -> Result<()> {
    for one in does {
        match one {
            Does::Run(program) => {
                let status = crate::services::once(program)?;
                skyward_sys::kmsg(&format!("ran {} {}, which ended: {status}", program.service.path, program.service.args.join(" ")))?;
            }
            Does::Set { name, value } => match expand_naming(value, skyward_sys::prop, name_the_build)? {
                Some(value) => {
                    skyward_sys::set_prop(name, &value)?;
                    skyward_sys::kmsg(&format!("{name} is {value}, as the phone's init sets it"))?;
                }
                None => skyward_sys::kmsg(&format!("{name} stays unset, as the phone's init leaves it: nothing has set what {value} names"))?,
            },
        }
    }
    Ok(())
}

/// The programs among `steps`, as the recovery keeps them running.
pub fn programs(steps: &[Step]) -> Vec<Service> {
    secure::programs(steps).into_iter().map(|started| started.service.clone()).collect()
}

/// Whether the recovery serves the secure element service among `steps`.
pub fn serves_elements(steps: &[Step]) -> bool {
    steps.contains(&Step::ServeElements)
}

/// How long a driver may take to have its node made once its module is
/// loaded: it makes its device as it takes its chip up, and ueventd makes
/// the node once the kernel has told it of the device.
const NODE_MADE: Duration = Duration::from_secs(5);

/// Load the module of `driver` from the first of the `modules` folders
/// that has it, wait for the node it makes, and give the node the owner
/// and permissions the phone's own rules give it, which the secure
/// element's service opens it by.
fn drive(driver: &Driver, modules: &[PathBuf]) -> Result<()> {
    for path in skyward_modules::load(modules, &[driver.module.to_string()])? {
        skyward_sys::kmsg(&format!("loaded {}", path.display()))?;
    }
    skyward_sys::wait_file(Path::new(driver.node), NODE_MADE).with_context(|| format!("wait for the node {} makes", driver.module))?;
    skyward_sys::ueventd::apply_to(driver.node)?;
    skyward_sys::kmsg(&format!("{} is given the owner its phone describes", driver.node))
}

/// Do `steps` in order: start each program and wait until it is ready,
/// load the driver of the chip a secure element is in where one stands
/// among them, from the `modules` folders, and serve the secure element
/// service where it stands among them, which is after the secure elements'
/// own services have registered and before the weaver that reaches its
/// secure element through it starts. Each program names every folder its
/// libraries are looked for in.
///
/// Each step is done on its own: the phone's programs are what the phone's
/// own init starts one after another without minding how any of them ends,
/// and a chain that stopped at its first failure would leave every later
/// step undone. The first step here is the one this phone cannot do, so a
/// chain that stopped there has never started the directory for the
/// hardware services, and with it neither the credential service nor the
/// boot control; a phone whose supplicant registers with that directory is
/// then left with no way to reach it, and one whose only boot control is of
/// the older kind with no way to read its slots. What each step says of its
/// own failure is kept, and the whole of them is given back, so that a
/// caller can still tell that something did not come up.
pub fn start(steps: &[Step], modules: &[PathBuf]) -> Result<()> {
    let mut failed: Vec<String> = Vec::new();
    for step in steps {
        let done = match step {
            Step::Start(program) => crate::services::start(std::slice::from_ref(program.as_ref()), None),
            Step::Drive(driver) => drive(driver, modules),
            Step::ServeElements => skyward_omapi::start().map(|readers| {
                let _ = skyward_sys::kmsg(&format!("{} is served, with a reader for each of {} secure elements: {}", skyward_omapi::SERVICE, readers.len(), readers.join(", ")));
            }),
        };
        if let Err(e) = done {
            let said = format!("{e:#}");
            let _ = skyward_sys::kmsg(&format!("one step of the phone's keys is not done, and the rest are gone on with: {said}"));
            failed.push(said);
        }
    }
    match failed.len() {
        0 => Ok(()),
        _ => Err(anyhow::anyhow!("{} of the steps the phone's keys are used by are not done: {}", failed.len(), failed.join("; "))),
    }
}

/// What `steps` are, a line each, as the `keys` command prints them.
pub fn describe(steps: &[Step]) -> Vec<String> {
    let mut lines = Vec::new();
    for step in steps {
        let program = match step {
            Step::Start(program) => program,
            Step::Drive(driver) => {
                lines.push(format!("load {}, which makes {}", driver.module, driver.node));
                continue;
            }
            Step::ServeElements => {
                lines.push(format!("serve {}", skyward_omapi::SERVICE));
                continue;
            }
        };
        let s = &program.service;
        let mut line = format!("start {}", s.path);
        for word in &s.args {
            line.push_str(&format!(" {word}"));
        }
        line.push_str(&format!("\n  as {} in {}", s.user.as_deref().unwrap_or("root"), if s.groups.is_empty() { "root".to_string() } else { s.groups.join(" ") }));
        if !s.capabilities.is_empty() {
            line.push_str(&format!(", keeping {}", s.capabilities.join(" ")));
        }
        for socket in &program.sockets {
            let owner = format!("{}:{}", socket.user.as_deref().unwrap_or("root"), socket.group.as_deref().unwrap_or("root"));
            line.push_str(&format!("\n  with the socket {} ({:?}, {:o}, {owner})", socket.name, socket.kind, socket.mode));
        }
        for (name, value) in &program.environment {
            line.push_str(&format!("\n  with {name}={value}"));
        }
        for ready in s.ready_property.iter().chain(&s.ready_service).chain(&s.ready_hardware_service) {
            line.push_str(&format!("\n  ready with {ready}"));
        }
        for name in &s.registers {
            line.push_str(&format!("\n  registering {name} as well"));
        }
        if program.anew {
            line.push_str("\n  started anew where an earlier recovery service left it running");
        }
        lines.push(line);
    }
    lines
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_build_is_named_only_when_the_phones_own_script_left_it_unnamed() {
        let build = Cell::new(Some("cape"));
        let named = Cell::new(0);
        let read = |name: &str| if name == SOC_NAME { build.get().map(str::to_string) } else { None };
        let got = expand_naming("${ro.vendor.qti.soc_name}", read, || {
            named.set(named.get() + 1);
            Ok(())
        }).unwrap();
        assert_eq!(got.as_deref(), Some("cape"));
        assert_eq!(named.get(), 0, "the script named it and the recovery writes no second time");

        let build = Cell::new(None::<&str>);
        let named = Cell::new(0);
        let read = |name: &str| if name == SOC_NAME { build.get().map(str::to_string) } else { None };
        let got = expand_naming("${ro.vendor.qti.soc_name}", read, || {
            named.set(named.get() + 1);
            build.set(Some("cape"));
            Ok(())
        }).unwrap();
        assert_eq!(got.as_deref(), Some("cape"));
        assert_eq!(named.get(), 1, "the kernel named it when the script could not");

        let build = Cell::new(None::<&str>);
        let named = Cell::new(0);
        let read = |name: &str| if name == "other" { build.get().map(str::to_string) } else { None };
        let got = expand_naming("${other}", read, || {
            named.set(named.get() + 1);
            Ok(())
        }).unwrap();
        assert_eq!(got, None);
        assert_eq!(named.get(), 0, "a name that is not the build does not name it");
    }
}

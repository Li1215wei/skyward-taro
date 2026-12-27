use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use skyward_config::{ramdisk, DeviceConfig};
#[cfg(target_os = "android")]
use skyward_programs::secure::{Started, Step};
use skyward_sys::{bcb, Power};
use skyward_vab::SnapshotState;
use std::path::{Path, PathBuf};

#[cfg(any(target_os = "android", test))]
mod apex_image;
#[cfg(target_os = "android")]
mod backup;
#[cfg(target_os = "android")]
mod decrypt;
#[cfg(target_os = "android")]
mod filework;
#[cfg(target_os = "android")]
mod haptics;
#[cfg(target_os = "android")]
mod input;
#[cfg(target_os = "android")]
mod keys;
#[cfg(target_os = "android")]
mod merge;
#[cfg(target_os = "android")]
mod partwork;
#[cfg(target_os = "android")]
mod pty;
#[cfg(target_os = "android")]
mod readings;
#[cfg(target_os = "android")]
mod relabel;
#[cfg(target_os = "android")]
mod secure;
#[cfg(target_os = "android")]
mod services;
#[cfg(target_os = "android")]
mod settings;
#[cfg(target_os = "android")]
mod systems;
#[cfg(target_os = "android")]
mod ui;
#[cfg(target_os = "android")]
mod updates;
#[cfg(any(target_os = "android", test))]
mod waveform;
#[cfg(target_os = "android")]
mod wipe;
#[cfg(target_os = "android")]
mod wlan;

#[derive(Parser)]
#[command(name = "skyward", version, about = "Skyward recovery")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print what the About page shows, plus a partition summary.
    Info {
        /// Device configuration, e.g. devices/nezha.toml.
        #[arg(long)]
        config: String,
    },
    /// Print the suffix of the slot the phone runs from and, where the
    /// phone's boot control runs, what it holds of each slot.
    Slot,
    /// List modules in dependency load order from a source directory.
    Modules {
        #[arg(long, default_value = "/vendor/lib/modules")]
        source: String,
    },
    /// Load kernel modules and their dependencies from the configured
    /// sources; with no names, the configuration's own list.
    Load {
        #[arg(long, default_value = "/skyward/device.toml")]
        config: String,
        names: Vec<String>,
    },
    /// Run as the recovery service (what init starts as /system/bin/recovery).
    Recovery,
    /// Reboot through init: system, recovery, fastboot, bootloader, edl, or
    /// off.
    Reboot { target: String },
    /// Print the bootloader control block in misc.
    Bcb,
    /// Print the logical partition metadata in super.
    Lp {
        /// The super partition, or an image of its start.
        #[arg(long = "super", default_value = "/dev/block/by-name/super")]
        super_dev: PathBuf,
        /// Metadata slot: 0 for _a, 1 for _b. Defaults to the booted slot.
        #[arg(long)]
        slot: Option<u32>,
    },
    /// Tell what a package or image is, the way the installer reads it.
    Identify { file: PathBuf },
    /// Discard all a block device holds and write zeros over its start, as
    /// a factory reset erases the data partition.
    #[cfg(target_os = "android")]
    Discard { device: PathBuf },
    /// Make a filesystem on a block device, f2fs or ext4, as a factory
    /// reset makes /metadata afresh.
    #[cfg(target_os = "android")]
    Mkfs { device: PathBuf, filesystem: String },
    /// Map the booted slot's partitions from super and mount them read-only.
    Mount,
    /// Unmount what `mount` mounted and remove its device-mapper devices.
    Umount,
    /// Print where an update stands: its state, the slot it came from, each
    /// snapshot as libsnapshot keeps it and as the kernel maps it, and the
    /// kernel's snapshot targets.
    Update,
    /// Merge the update into the slot the phone runs from, starting the
    /// merge where it has not begun, and follow it to its end.
    #[cfg(target_os = "android")]
    Merge,
    /// Keep the configuration's programs that this phone runs, and those
    /// its partitions name for its keys, going until stopped.
    #[cfg(target_os = "android")]
    Services {
        #[arg(long, default_value = "/skyward/device.toml")]
        config: String,
    },
    /// Print what the installed system's partitions say to do to use the
    /// phone's keys, in order, and do none of it. A build of the hardware
    /// the phone's init names as the phone starts is named first where it
    /// has no name yet.
    #[cfg(target_os = "android")]
    Keys,
    /// List the display connectors, their modes, CRTCs and planes.
    #[cfg(target_os = "android")]
    Kms {
        #[arg(long, default_value = "/dev/dri/card0")]
        card: String,
    },
    /// Play the vibration motor's click once, or the ticks of the screen
    /// going off by the power key, saying how strongly and for how long.
    #[cfg(target_os = "android")]
    Haptic {
        #[arg(long, default_value = "/skyward/device.toml")]
        config: String,
        /// Where on the strength slider, from 0 at its left end to 1 at its
        /// right.
        #[arg(long, default_value_t = skyward_ui::app::SLIDER_START)]
        position: f32,
        /// Play the ticks of the screen going off instead of the click.
        #[arg(long)]
        ticks: bool,
    },
    /// Save what the panel shows, as raw RGBA files cap-000.rgba onwards.
    #[cfg(target_os = "android")]
    Capture {
        out: PathBuf,
        #[arg(long, default_value_t = 1)]
        count: u32,
        /// Pause between captures, in milliseconds.
        #[arg(long, default_value_t = 100)]
        interval: u64,
        #[arg(long, default_value = "/dev/dri/card0")]
        card: String,
    },
    /// Set the system clock from the RTC and the offset Android keeps on
    /// persist, as the recovery does when it starts, and print the time in
    /// China, whose zone the clock keeps until the installed system's is
    /// known or another is chosen.
    #[cfg(target_os = "android")]
    Clock,
    /// Say whether a service has registered with the phone's service
    /// directory, such as android.hardware.security.keymint.IKeyMintDevice/default.
    #[cfg(target_os = "android")]
    Service { name: String },
    /// Report the phone's key service and, given a key directory Android
    /// wrote, unwrap the key it holds and say how long it is.
    #[cfg(target_os = "android")]
    Keymint {
        #[arg(long, default_value = "/metadata/vold/metadata_encryption/key")]
        key: PathBuf,
        /// Report instead what the key service keeps under this name, such
        /// as profile_key_name_decrypt_999.
        #[arg(long)]
        alias: Option<String>,
    },
    /// Say what the phone's credential service answers, which takes no
    /// credential and changes nothing.
    #[cfg(target_os = "android")]
    Gatekeeper,
    /// Say what the phone's weaver says of itself, which reads no slot and
    /// changes nothing.
    #[cfg(target_os = "android")]
    Weaver,
    /// Open the data partition with the key the phone keeps for it, check
    /// it and mount it writable as the phone does, and open each user's
    /// files that open; the owner's shared storage then shows at /sdcard.
    #[cfg(target_os = "android")]
    Data {
        /// What a user would type at their screen lock, where one is set.
        /// A wrong one is counted against that user by the phone's secure
        /// world, the same as a wrong try on the screen itself.
        #[arg(long)]
        credential: Option<String>,
        /// Close the data partition instead, as a factory reset does before
        /// it erases it: every other program holding it ends first.
        #[arg(long, conflicts_with = "credential")]
        close: bool,
    },
    /// Drive the panel and touchscreen with the recovery UI.
    #[cfg(target_os = "android")]
    Ui {
        #[arg(long, default_value = "/skyward/device.toml")]
        config: std::path::PathBuf,
        #[arg(long, default_value = "/skyward/MiSansVF.ttf")]
        font: std::path::PathBuf,
        /// The terminal's monospaced typeface.
        #[arg(long, default_value = "/skyward/KirkMono-Regular.ttf")]
        mono: std::path::PathBuf,
        /// Open on the unlock page instead of the home page.
        #[arg(long)]
        unlock: bool,
        /// After each frame, also write it as raw RGBA to this file.
        #[arg(long)]
        dump: Option<std::path::PathBuf>,
    },
}

fn main() -> Result<()> {
    // init starts the recovery service by path with no arguments.
    let started_as = std::env::args_os().next().unwrap_or_default();
    let name = Path::new(&started_as).file_name().unwrap_or_default();
    if name == "recovery" {
        return recovery();
    }
    // Install scripts run the commands linked to this binary by their names.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = skyward_install::commands::run(name, &args) {
        std::process::exit(code);
    }
    match Cli::parse().cmd {
        Cmd::Info { config } => info(&config),
        Cmd::Slot => slot(),
        Cmd::Modules { source } => modules(&source),
        Cmd::Load { config, names } => {
            let cfg = DeviceConfig::load(&config)?;
            let names = if names.is_empty() { cfg.modules.load.clone() } else { names };
            for path in load_modules(&cfg, &names)? {
                println!("{}", path.display());
            }
            Ok(())
        }
        Cmd::Recovery => recovery(),
        Cmd::Reboot { target } => {
            let p = Power::parse(&target).ok_or_else(|| anyhow!("unknown target {target:?}"))?;
            skyward_sys::power(p)
        }
        Cmd::Bcb => {
            let b = bcb::read(&bcb::misc())?;
            println!("command = {:?}", b.command);
            println!("args    = {:?}", b.args);
            println!("request = {:?}", b.request());
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Discard { device } => skyward_block::erase::discard(&device),
        #[cfg(target_os = "android")]
        Cmd::Mkfs { device, filesystem } => skyward_block::erase::make(&device, &filesystem, &[], false),
        Cmd::Lp { super_dev, slot } => lp(&super_dev, slot),
        Cmd::Update => update(),
        #[cfg(target_os = "android")]
        Cmd::Merge => {
            let slot = booted_slot()?;
            let start = skyward_vab::standing(slot)? == skyward_vab::Standing::Waiting;
            let end = merge::run(slot, start, &mut |m| println!("{m:?}"))?;
            println!("ended {end:?}");
            Ok(())
        }
        Cmd::Identify { file } => identify(&file),
        Cmd::Mount => {
            let mounts = skyward_vab::mount_partitions(booted_slot()?)?;
            for d in &mounts.damaged {
                println!("damaged: {d}");
            }
            for m in &mounts.partitions {
                println!("{:<14} {:<16} {:<18} {}", m.partition, m.device.display(), m.mount_point.display(), m.filesystem);
            }
            Ok(())
        }
        Cmd::Umount => skyward_vab::unmount_partitions(booted_slot()?),
        #[cfg(target_os = "android")]
        Cmd::Services { config } => {
            let slot = booted_slot()?;
            let props = skyward_info::installed_props(slot)?;
            let cfg = DeviceConfig::load(&config)?;
            let services: Vec<Started> = cfg.services.iter().filter(|s| s.runs_on(&props)).cloned().map(Started::from).collect();
            let libraries = secure::libraries()?;
            services::start(&services, libraries.as_deref())?;
            keys::start(&keys::found(slot, libraries.as_deref())?.steps?, &module_folders(&cfg)?)?;
            loop {
                std::thread::park();
            }
        }
        #[cfg(target_os = "android")]
        Cmd::Keys => {
            for line in keys::describe(&keys::found(booted_slot()?, secure::libraries()?.as_deref())?.steps?) {
                println!("{line}");
            }
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Kms { card } => {
            print!("{}", skyward_ui::surface::kms::report(&card)?);
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Haptic { config, position, ticks } => {
            let haptics = DeviceConfig::load(&config)?.haptics.context("the configuration describes no vibration motor")?;
            haptics::probe(&haptics, position, ticks)
        }
        #[cfg(target_os = "android")]
        Cmd::Capture { out, count, interval, card } => {
            std::fs::create_dir_all(&out).with_context(|| format!("create {}", out.display()))?;
            for i in 0..count {
                let t0 = std::time::Instant::now();
                let c = skyward_ui::surface::kms::capture(&card)?;
                let path = out.join(format!("cap-{i:03}.rgba"));
                std::fs::write(&path, &c.data).with_context(|| format!("write {}", path.display()))?;
                println!("{} {}x{} in {} ms", path.display(), c.w, c.h, t0.elapsed().as_millis());
                std::thread::sleep(std::time::Duration::from_millis(interval));
            }
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Clock => {
            let ms = skyward_sys::clock::set_from_rtc()?;
            let china = skyward_ui::app::listed(skyward_ui::app::FIRST_ZONE).context("the first zone is one listed")?;
            println!("{}", skyward_ui::fmt::datetime(skyward_ui::Lang::En, (ms / 1000) as i64, skyward_ui::fmt::rules(china)));
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Service { name } => {
            let binder = skyward_binder::driver::Binder::open()?;
            let described = if skyward_binder::service::declared(&binder, &name)? { "described" } else { "not described" };
            let running = match skyward_binder::service::find(&binder, &name)? {
                Some(_) => "registered",
                None => "not registered",
            };
            println!("{name} is {described} and {running}");
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Keymint { key, alias } => {
            let binder = skyward_binder::driver::Binder::open()?;
            let service = skyward_crypto::keymint::KeyMint::open(&binder)?;
            let hw = service.hardware()?;
            println!("keymint {} version {} at security level {} by {}", hw.name, hw.version, hw.security_level, hw.author);
            if let Some(alias) = alias {
                let held = skyward_crypto::keystore2::key_blob(Path::new(skyward_crypto::keystore2::DATABASE), &alias)?;
                println!("{alias} is a key of {} bytes", held.len());
                for (tag, value) in service.authorizations(&held, &[])? {
                    println!("  tag {tag} = {value} ({value:#x})");
                }
                match service.usable(&held, &[]) {
                    Ok(()) => println!("the key service unwraps it and will use it"),
                    Err(e) => println!("the key service will not use it: {e:#}"),
                }
                return Ok(());
            }
            let stored = skyward_crypto::keystore::StoredKey::load(&key)?;
            for (tag, value) in stored.authorizations(&service)? {
                println!("  tag {tag} = {value}");
            }
            let raw = stored.unwrap(skyward_crypto::keystore::Unwrap::Hardware(&service))?;
            println!("{} holds a key of {} bytes", key.display(), raw.len());
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Gatekeeper => {
            let (binder, hardware) = (skyward_binder::driver::Binder::open()?, skyward_binder::driver::Binder::hardware()?);
            let gatekeeper = skyward_crypto::gatekeeper::Gatekeeper::open(&binder, &hardware)?;
            println!("the credential service answers for {}", gatekeeper.serves()?);
            match gatekeeper.version() {
                Ok(Some(version)) => println!("it serves version {version} of that interface"),
                Ok(None) => println!("it numbers its version in its own name"),
                Err(e) => println!("it will not say which version it serves: {e:#}"),
            }
            // A credential belonging to no one, which the secure world
            // cannot recognise and counts against nobody. What comes back
            // says whether the service takes a check at all, apart from
            // whether it recognises what it is given.
            match gatekeeper.verify(NOBODY, &[], &[]) {
                Ok(_) => println!("it took a credential belonging to no one"),
                Err(e) => println!("asked about a credential belonging to no one it says: {e:#}"),
            }
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Weaver => {
            let binder = skyward_binder::driver::Binder::open()?;
            let c = skyward_crypto::weaver::Weaver::open(&binder)?.config()?;
            println!("the weaver has {} slots, keeps keys of {} bytes and values of {} bytes", c.slots, c.key_bytes, c.value_bytes);
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Data { close: true, .. } => {
            wipe::release_data()?;
            println!("the data partition is closed");
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Data { credential, close: false } => {
            use skyward_crypto::data;
            let opened = |service: Option<&dyn skyward_crypto::KeyService>| -> anyhow::Result<()> {
                let opening = data::open_without_credential(service)?;
                match &opening.mounted {
                    Some(mounted) => {
                        if let Some(checked) = &mounted.checked {
                            print!("{}", checked.said);
                            println!("the check of {} ended with {}", mounted.mapped.display(), checked.status);
                        }
                        println!("{} holds {} at {}", mounted.mapped.display(), mounted.filesystem, data::MOUNT);
                    }
                    None => println!("{} is mounted already", data::MOUNT),
                }
                let mut closed = opening.closed;
                let asked = closed.iter().find(|c| !c.made_up).map(|c| c.user);
                if let (Some(credential), Some(user), Some(service)) = (&credential, asked, service) {
                    closed = data::unlock(service, &closed, user, credential.as_bytes())?;
                }
                for c in &closed {
                    match &c.why {
                        Some(why) => println!("user {}'s own files stay closed: {why}", c.user),
                        None => println!("user {}'s own files stay closed", c.user),
                    }
                }
                if closed.is_empty() {
                    println!("every user's own files can be read");
                }
                Ok(())
            };
            // A partition the phone's table has encrypted in no way opens
            // with no key service.
            match data::keyed()? {
                true => skyward_crypto::with_key_service(|service| opened(Some(service)))?,
                false => opened(None)?,
            }
            Ok(())
        }
        #[cfg(target_os = "android")]
        Cmd::Ui { config, font, mono, unlock, dump } => {
            let cfg = DeviceConfig::load(&config)?;
            let start = if unlock { skyward_ui::app::Screen::Decrypt } else { skyward_ui::app::Screen::Home };
            // The programs the recovery service started for the phone's
            // keys are read from the partitions again, as it read them;
            // where they do not show, it started none.
            let mut programs = cfg.services.clone();
            match booted_slot().and_then(|slot| keys::found(slot, secure::libraries()?.as_deref())?.steps) {
                Ok(steps) => programs.extend(keys::programs(&steps)),
                Err(e) => eprintln!("the programs of the phone's keys are not known: {e:#}"),
            }
            ui::run(&cfg, &programs, &font, &mono, bcb::Request::default(), start, dump.as_deref())
        }
    }
}

fn booted_slot() -> Result<skyward_vab::Slot> {
    skyward_vab::current_slot()?.context("not an A/B device")
}

fn lp(super_dev: &Path, slot: Option<u32>) -> Result<()> {
    let slot = match slot {
        Some(n) => n,
        None => booted_slot()?.number(),
    };
    let md = skyward_lp::read(super_dev, slot)?;
    let g = md.geometry;
    println!("slot {slot}: version {}.{}, flags {:#x}", md.major_version, md.minor_version, md.header_flags);
    println!(
        "geometry: {} metadata slots of {} bytes, logical block {} bytes",
        g.metadata_slot_count, g.metadata_max_size, g.logical_block_size
    );
    for d in &md.damaged {
        println!("damaged: {d}");
    }
    for d in &md.block_devices {
        println!(
            "device {}: first sector {}, {} bytes, alignment {} offset {}",
            d.partition_name, d.first_logical_sector, d.size, d.alignment, d.alignment_offset
        );
    }
    for gr in &md.groups {
        println!("group {}: max {} bytes", gr.name, gr.maximum_size);
    }
    for p in &md.partitions {
        println!(
            "partition {} group {} attributes {:#x}, {} bytes",
            p.name, md.groups[p.group].name, p.attributes, p.bytes()
        );
        let mut start = 0;
        for e in &p.extents {
            let end = start + e.sectors() - 1;
            match *e {
                skyward_lp::Extent::Linear { device, sector, .. } => {
                    println!("  {start} .. {end} linear {} {sector}", md.block_devices[device].partition_name)
                }
                skyward_lp::Extent::Zero { .. } => println!("  {start} .. {end} zero"),
            }
            start = end + 1;
        }
    }
    Ok(())
}

/// The folders of the module sources the configuration lists, in the
/// order a module is looked for in them.
fn module_folders(cfg: &DeviceConfig) -> Result<Vec<PathBuf>> {
    cfg.modules.sources.iter().map(|s| skyward_modules::source_dir(s)).collect()
}

/// Load `names` from the module sources the configuration lists.
fn load_modules(cfg: &DeviceConfig, names: &[String]) -> Result<Vec<PathBuf>> {
    skyward_modules::load(&module_folders(cfg)?, names)
}

/// Start the recovery's own logd where it needs libraries of the installed
/// system, make the phone's firmware reachable to its drivers, mount the
/// partitions its own programs and drivers use where it mounts them, load
/// the configured kernel modules, hand the files the phone's init hands
/// over as it boots to their accounts, and start the phone's own programs,
/// read from the partitions just mounted: on the 13 Ultra, the touchscreen
/// driver and the touch processing. Of the programs the configuration
/// names, only those this phone's build of the hardware runs are started.
/// The programs that use the phone's keys come after them, as `found`
/// among the phone's partitions: where what the partitions say could not
/// be made out, the phone's devices are up before that is said.
#[cfg(target_os = "android")]
fn bring_up(cfg: &DeviceConfig, slot: skyward_vab::Slot, found: Result<keys::Found>) -> Result<()> {
    // The drivers come first: without them the phone has no display and no
    // touch, whatever else comes up, and every step below can fail on its
    // own. Each failure is kept to the log rather than ending the recovery
    // service, so a phone whose partitions will not be read still shows its
    // pages.
    match load_modules(cfg, &cfg.modules.load) {
        Ok(paths) => {
            for path in &paths {
                skyward_sys::kmsg(&format!("loaded {}", path.display()))?;
            }
        }
        Err(e) => skyward_sys::kmsg(&format!("the drivers are not loaded, so this phone has no display: {e:#}"))?,
    }
    match skyward_sys::ueventd::apply() {
        Ok(nodes) => skyward_sys::kmsg(&format!("{nodes} device nodes given the owner their phone describes"))?,
        Err(e) => skyward_sys::kmsg(&format!("the device nodes keep the owner the kernel made them with: {e:#}"))?,
    }
    let props = match skyward_info::installed_props(slot) {
        Ok(props) => props,
        Err(e) => {
            skyward_sys::kmsg(&format!("the installed system says nothing of itself, so this phone's build is taken from the boot loader: {e:#}"))?;
            skyward_sys::props("ro.boot.").into_iter().collect()
        }
    };
    match adopt_installed_version(&props) {
        Ok(()) => {}
        Err(e) => skyward_sys::kmsg(&format!("the build this recovery tells of itself is left as it was: {e:#}"))?,
    }
    // Without logd the phone's own programs still run, and only what they
    // log is lost, so why it did not start goes to the kernel log.
    if let Some(logd) = &cfg.logd
        && let Err(e) = start_logd(logd)
    {
        skyward_sys::kmsg(&format!("logd not started: {e:#}"))?;
    }
    let services: Vec<Started> = cfg.services.iter().filter(|s| s.runs_on(&props)).cloned().map(Started::from).collect();
    // The drivers ask for their firmware by name, and the kernel looks only
    // in folders of its own unless told to pass on what it does not find
    // there to ueventd, which looks in the recovery's firmware folders.
    if let Err(e) = std::fs::write(FIRMWARE_FALLBACK, "1") {
        skyward_sys::kmsg(&format!("the drivers are not given the firmware the recovery carries: {e}"))?;
    }
    if let Some(firmware) = &cfg.firmware {
        match mount_firmware(&firmware.partition) {
            Ok(()) => {
                if let Err(e) = start_remoteprocs(&firmware.remoteprocs) {
                    skyward_sys::kmsg(&format!("the processors the firmware is for are not started: {e:#}"))?;
                }
            }
            Err(e) => skyward_sys::kmsg(&format!("the firmware is not mounted: {e:#}"))?,
        }
    }
    for name in &cfg.partitions.mounted {
        match skyward_block::fstab::mount(name) {
            Ok(at) => skyward_sys::kmsg(&format!("{name} is mounted on {}", at.display()))?,
            Err(e) => skyward_sys::kmsg(&format!("{name} is not mounted: {e:#}"))?,
        }
    }
    if !cfg.owners.is_empty() {
        let handed = hand_over(&cfg.owners)?;
        skyward_sys::kmsg(&format!("{handed} of the phone's own files handed to the accounts its init gives them"))?;
    }
    // What the phone describes is known wherever its partitions could be
    // read at all; what they say of its keys may still not be.
    let (described, found) = match found {
        Ok(found) => (found.described, found.steps),
        Err(e) => (Vec::new(), Err(e)),
    };
    // A boot control the recovery runs itself takes the place of the
    // phone's own, which is left out here so that nothing waits on it and
    // the directory for the older kind of service is not told of it.
    let found = found.map(|steps| not_the_phones_boot_control(cfg, steps));
    // What either service directory has to know of, it has to know before
    // anything registers with it, so both are told of the configuration's
    // programs and of those that use the phone's keys together.
    // A program that registers with the hardware services' directory is one
    // the directory has to be prepared for, so which ones there are is asked
    // before that is done and again once the steps that cannot run are gone.
    let hardware: Vec<String> = services
        .iter()
        .map(|p| &p.service)
        .chain(found.as_deref().map(keys::programs).unwrap_or_default().iter())
        .filter_map(|s| s.ready_hardware_service.clone())
        .collect();
    // The directory for the older kind of hardware service is the installed
    // system's own program, and preparing it needs a loader and labels that
    // only the installed system carries. A phone with no system installed at
    // all has neither: the programs that would register with that directory
    // then cannot be started either, and this is told of and left at that.
    // The programs that need none of it -- the boot control this recovery
    // runs itself is one -- are still started below, so a phone whose
    // storage holds no system keeps the page that switches slots.
    let directory = if hardware.is_empty() {
        true
    } else {
        match secure::prepare_hardware_directory(&hardware) {
            Ok(()) => {
                skyward_sys::kmsg("the directory for the phone's hardware services can run")?;
                true
            }
            Err(e) => {
                skyward_sys::kmsg(&format!(
                    "the directory for the phone's hardware services cannot run, so the programs that register with it are not started: {e:#}"
                ))?;
                false
            }
        }
    };
    // A program that registers with that directory is not started where the
    // directory could not be prepared: it would wait out its whole timeout
    // for a registration that nothing is there to receive.
    let found = match (directory, found) {
        (false, Ok(steps)) => {
            let steps = without_the_hardware_steps(steps);
            skyward_sys::kmsg(&format!(
                "{} of the steps the phone's keys are used by are left, the rest needing the directory for its hardware services",
                steps.len()
            ))?;
            Ok(steps)
        }
        (_, found) => found,
    };
    let key_programs = found.as_deref().map(keys::programs).unwrap_or_default();
    let programs = || services.iter().map(|p| &p.service).chain(&key_programs);
    // A program that registers with the service directory needs the
    // directory to know the phone describes what it registers, and so does
    // the secure element service where the recovery serves it. The WLAN's
    // supplicant registers whenever the WLAN is turned on, and the
    // directory can no longer start again by then: the key service
    // registers with it below, and nothing would register that again.
    let mut registering: Vec<String> = programs().flat_map(|s| s.ready_service.iter().chain(&s.registers).cloned()).collect();
    if found.as_deref().is_ok_and(keys::serves_elements) {
        registering.push(skyward_omapi::SERVICE.to_string());
    }
    registering.extend(cfg.wlan.iter().map(|w| w.service.clone()));
    // A program may register more than the recovery waits for, as the
    // WLAN's supplicant registers its maker's own service beside
    // Android's, and ends where the directory turns one of them away. So
    // the directory is told of all the phone describes, as the phone's
    // own is.
    let mut told = registering.clone();
    told.extend(described.into_iter().filter(|name| !registering.contains(name)));
    if !told.is_empty() {
        secure::publish_descriptions(&told)?;
        skyward_sys::kmsg(&format!("the service directory is told of {} of the phone's own services", told.len()))?;
    }
    let libraries = secure::libraries()?;
    if let Some(dir) = &libraries {
        skyward_sys::kmsg(&format!("the phone's own libraries are at {}", dir.display()))?;
    }
    // The chip's calibration daemon is started by the service directory
    // below, and leaves at once where the folder its socket belongs in is
    // not there. That folder is made here, before the directory starts,
    // where the phone's own init makes it: left to the WLAN page, every
    // start of the daemon in between ended before it began.
    if cfg.wlan.is_some() {
        match wlan::calibration() {
            Ok(()) => skyward_sys::kmsg("the folders the WLAN's calibration asks are answered through are there")?,
            Err(e) => skyward_sys::kmsg(&format!("the WLAN's calibration folders are not made: {e:#}"))?,
        }
    }
    services::start(&services, libraries.as_deref())?;
    let steps = found.context("make out from the phone's partitions how its keys are used")?;
    for line in keys::describe(&steps) {
        skyward_sys::kmsg(&format!("for the phone's keys: {}", line.replace("\n  ", ", ")))?;
    }
    keys::start(&steps, &module_folders(cfg)?)?;
    agree_on_the_notes_key(&registering)
}

/// The boot control of the newer kind, as the phone's service directory
/// knows it, and the start of the name of one of the older kind.
const BOOT_CONTROL: &str = "android.hardware.boot.IBootControl/default";
const BOOT_CONTROL_OLDER: &str = "android.hardware.boot@";

/// The steps to take with the phone's own boot control left out where the
/// recovery runs one of its own.
///
/// The boot control a phone of this build keeps is of the older kind, a
/// passthrough program that registers on the hardware binder: in a
/// recovery it never registers, as the service directory it would register
/// with is not there, and waiting for it holds up the start by the whole of
/// the wait. A recovery that carries a boot control of the newer kind in
/// its own ramdisk -- the phone maker's own, built against the recovery's
/// copies of the libraries -- starts that one from the configuration
/// instead, and it is the one the slot pages ask, so the phone's is left
/// out rather than waited on.
fn not_the_phones_boot_control(cfg: &DeviceConfig, steps: Vec<Step>) -> Vec<Step> {
    let own = cfg.services.iter().any(|s| s.ready_service.as_deref() == Some(BOOT_CONTROL));
    if !own {
        return steps;
    }
    steps
        .into_iter()
        .filter(|step| match step {
            Step::Start(program) => !program.service.ready_hardware_service.as_deref().is_some_and(|name| name.starts_with(BOOT_CONTROL_OLDER)),
            Step::Drive(_) | Step::ServeElements => true,
        })
        .collect()
}

/// The steps left where the directory for the older kind of hardware service
/// could not be prepared: every step that is a program registering with that
/// directory goes, as does the one that serves the secure elements through
/// it. The listeners and the openers of the secure world register nothing,
/// and they stay.
fn without_the_hardware_steps(steps: Vec<Step>) -> Vec<Step> {
    steps
        .into_iter()
        .filter(|step| match step {
            Step::Start(program) => program.service.ready_hardware_service.is_none(),
            Step::Drive(_) => true,
            Step::ServeElements => false,
        })
        .collect()
}

/// How long a file handed over may take to be there once the modules are
/// loaded: a driver makes its files as it takes its device up, and ueventd
/// makes the device's node once the kernel has told it of the device,
/// either of which may come after the load of the module returns.
#[cfg(target_os = "android")]
const FILES_MADE: std::time::Duration = std::time::Duration::from_secs(5);

/// Give each file the phone's own init hands over as it boots to the
/// account it names, with the mode it gives, as its chown and chmod lines
/// do. The files are the ones the modules just loaded make, which the
/// phone's own programs open as those accounts; one not there yet is
/// waited for.
#[cfg(target_os = "android")]
fn hand_over(owners: &[skyward_config::Owners]) -> Result<usize> {
    use skyward_sys::ueventd;
    use std::os::unix::fs::PermissionsExt;
    let known = ueventd::accounts(&ueventd::PASSWD_FILES.iter().chain(&ueventd::GROUP_FILES).copied().collect::<Vec<_>>());
    let id = |name: &str| ueventd::account(&known, name).with_context(|| format!("the phone has no account named {name}"));
    let mut handed = 0;
    for run in owners {
        let (uid, gid) = (id(&run.user)?, id(&run.group)?);
        for path in &run.paths {
            skyward_sys::wait_file(Path::new(path), FILES_MADE).context("wait for a file the modules just loaded make")?;
            std::os::unix::fs::chown(path, Some(uid), Some(gid)).with_context(|| format!("give {path} to {}:{}", run.user, run.group))?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(run.mode))
                .with_context(|| format!("give {path} the mode {:o}", run.mode))?;
            handed += 1;
        }
    }
    Ok(handed)
}

/// The folder the recovery's own programs load their libraries from.
#[cfg(target_os = "android")]
const RECOVERY_LIBRARIES: &str = "/system/lib64";

/// How long logd may take to say it is ready once started.
#[cfg(target_os = "android")]
const LOGD_READY: std::time::Duration = std::time::Duration::from_secs(5);

/// Give the recovery's own logd the libraries of the installed system it
/// loads, and start it at once rather than on init's next try, so that it
/// keeps what the phone's own programs log from their start. Each library
/// is copied beside the recovery's own under a name of its own and then
/// renamed into place, so a logd an earlier run of the recovery service
/// started keeps the copy it has open.
#[cfg(target_os = "android")]
fn start_logd(logd: &skyward_config::Logd) -> Result<()> {
    for library in &logd.libraries {
        services::place(Path::new(library), Path::new(RECOVERY_LIBRARIES))?;
    }
    skyward_sys::set_prop("ctl.start", "logd")?;
    skyward_sys::wait_prop("logd.ready", "true", LOGD_READY)?;
    skyward_sys::kmsg(&format!("logd runs with {} libraries of the installed system", logd.libraries.len()))
}

/// Have the parts of the secure world that keep keys agree on the key they
/// sign their notes with, where the phone has any that do. Android's key
/// service has them agree as the phone starts; until they have, the
/// credential service cannot write a note the key service will take, and
/// the keys the phone guards behind a screen lock stay unusable.
#[cfg(target_os = "android")]
fn agree_on_the_notes_key(registered: &[String]) -> Result<()> {
    let interface = format!("{}/", skyward_crypto::sharedsecret::INTERFACE);
    let names: Vec<String> = registered.iter().filter(|n| n.starts_with(&interface)).cloned().collect();
    if names.is_empty() {
        return Ok(());
    }
    let binder = skyward_binder::driver::Binder::open()?;
    let agreed = skyward_crypto::sharedsecret::agree(&binder, &names)?;
    skyward_sys::kmsg(&format!("{agreed} of the secure world agreed on the key it signs its notes with"))
}

/// A slot of the credential service that belongs to no user, which the
/// phone numbers its own from nothing upwards.
#[cfg(target_os = "android")]
const NOBODY: u32 = u32::MAX;

/// The switch that has the kernel pass the firmware requests it cannot
/// answer itself on to ueventd.
#[cfg(target_os = "android")]
const FIRMWARE_FALLBACK: &str = "/proc/sys/kernel/firmware_config/force_sysfs_fallback";

/// Where the firmware partition is shown as well: the recovery's own
/// ueventd looks in the image folder inside it.
#[cfg(target_os = "android")]
const FIRMWARE_SHOWN: &str = "/firmware";

/// Mount the partition holding the firmware images where and as the
/// phone's own table mounts it, which is where the loaders of the secure
/// world's apps look for theirs, and show it where the recovery's ueventd
/// looks for the rest. Both stay when the recovery service starts again.
#[cfg(target_os = "android")]
fn mount_firmware(partition: &str) -> Result<()> {
    let shown = Path::new(FIRMWARE_SHOWN);
    if skyward_block::mount::is_mount_point(shown)? {
        return Ok(());
    }
    let at = skyward_block::fstab::mount(partition)?;
    std::fs::create_dir_all(shown).with_context(|| format!("make {}", shown.display()))?;
    skyward_block::mount::bind(&at, shown)?;
    skyward_sys::kmsg(&format!("{partition} is mounted on {}, shown at {}", at.display(), shown.display()))
}

/// Where the kernel lists its remoteprocs.
#[cfg(target_os = "android")]
const REMOTEPROCS: &str = "/sys/class/remoteproc";

/// Start each processor the configuration names that is not running, now
/// that the firmware partition is in reach: the kernel asked the firmware
/// loader for its images as it started, before the partition was mounted,
/// and does not ask again, so the processor stayed offline. A processor
/// that cannot be started leaves the recovery usable, so the reason goes
/// to the kernel log.
#[cfg(target_os = "android")]
fn start_remoteprocs(names: &[String]) -> Result<()> {
    start_remoteprocs_in(Path::new(REMOTEPROCS), names, |line| skyward_sys::kmsg(line))
}

fn start_remoteprocs_in(root: &Path, names: &[String], mut say: impl FnMut(&str) -> Result<()>) -> Result<()> {
    for name in names {
        let wanted = format!("remoteproc-{name}");
        let dir = match std::fs::read_dir(root) {
            Ok(entries) => entries.filter_map(|e| e.ok()).map(|e| e.path()).find(|d| {
                std::fs::read_to_string(d.join("name")).is_ok_and(|n| n.trim().ends_with(&wanted))
            }),
            Err(e) => {
                say(&format!("no processors to start: {e}"))?;
                return Ok(());
            }
        };
        let Some(dir) = dir else {
            say(&format!("no {name} processor to start"))?;
            continue;
        };
        if std::fs::read_to_string(dir.join("state")).is_ok_and(|s| s.trim() == "running") {
            continue;
        }
        match std::fs::write(dir.join("state"), "start") {
            Ok(()) => say(&format!("{name} started with its firmware in reach"))?,
            Err(e) => say(&format!("{name} not started: {e}"))?,
        }
    }
    Ok(())
}

/// What the phone's own secure services read to tell the secure world which
/// build is running: the system's version and patch level, and the vendor
/// partition's patch level. A recovery image carries its own, older build's
/// values; the secure world then sees keys the installed system made as
/// made under a build it does not know, and refuses them. The recovery's
/// property files leave these out so that they can be set here instead.
#[cfg(target_os = "android")]
const BUILD_VERSION: [&str; 3] = ["ro.build.version.release", "ro.build.version.security_patch", "ro.vendor.build.security_patch"];

/// Set each of [`BUILD_VERSION`] to the installed system's value. An earlier
/// run of the recovery service may have set it already, and init sets such
/// a property only once.
#[cfg(target_os = "android")]
fn adopt_installed_version(props: &std::collections::HashMap<String, String>) -> Result<()> {
    for name in BUILD_VERSION {
        let value = props.get(name).with_context(|| format!("the installed system says no {name}"))?;
        if skyward_sys::prop(name).as_ref() != Some(value) {
            skyward_sys::set_prop(name, value)?;
        }
        skyward_sys::kmsg(&format!("{name} is the installed system's {value}"))?;
    }
    // The vendor interface's level is not a build version the secure world
    // reads, but the recovery looks for the bundle of libraries built for
    // it: the recovery image leaves it out, and an earlier generation of
    // this value would send the recovery looking for a bundle the phone
    // does not carry. It is set where the installed system gives it,
    // without making its absence an error.
    use crate::secure::VENDOR_INTERFACE;
    if let Some(value) = props.get(VENDOR_INTERFACE) {
        if skyward_sys::prop(VENDOR_INTERFACE).as_ref() != Some(value) {
            skyward_sys::set_prop(VENDOR_INTERFACE, value)?;
        }
        skyward_sys::kmsg(&format!("{VENDOR_INTERFACE} is the installed system's {value}"))?;
    }
    Ok(())
}

/// The recovery service. Its own folder is made and its log kept there from
/// the start, and adb comes up first so a failure later on can be
/// inspected, file transfer joining it
/// once the screen starts; then the boot request in misc is read. A
/// request whose work
/// goes on stays in misc until the work is done; any other is cleared at
/// once, so that any reboot from here boots the system. Failures go to the
/// kernel log and still end the process, which init then starts again.
fn recovery() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let run = || -> Result<()> {
        // Open to the programs the recovery runs as other users, the
        // supplicant among them, whatever the umask.
        std::fs::create_dir_all(skyward_sys::RUN).with_context(|| format!("make {}", skyward_sys::RUN))?;
        std::fs::set_permissions(skyward_sys::RUN, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("open {} to the recovery's other users", skyward_sys::RUN))?;
        skyward_sys::keep_log(Path::new(skyward_sys::LOG))?;
        // The folder the log is kept in is in the ramdisk, which the phone
        // takes with it when it starts again: a start that ends before the
        // screen comes up leaves nothing there to read. The phone's own log
        // partition outlives it, so the log is kept there as well.
        keep_log_across_boots();
        // A recovery that ended with a function of its own in the port took
        // the port with it; going through "none" takes that function off.
        // A port that will not go through it leaves file transfer only, and
        // the pages come up either way.
        if skyward_sys::prop("sys.usb.state").is_some_and(|s| s != "adb")
            && let Err(e) = skyward_sys::usb::set("none", std::time::Duration::from_secs(5))
        {
            skyward_sys::kmsg(&format!("the port is not taken back from the function it ended with: {e:#}"))?;
        }
        if let Err(e) = skyward_sys::set_prop("sys.usb.config", "adb") {
            skyward_sys::kmsg(&format!("adb is not asked to come up: {e:#}"))?;
        }
        // The request in misc is what the bootloader left for this start. A
        // misc that cannot be read asks for nothing, and the pages come up
        // rather than the recovery ending before they do.
        let misc = bcb::misc();
        let message = match bcb::read(&misc) {
            Ok(message) => message,
            Err(e) => {
                skyward_sys::kmsg(&format!("misc asks for nothing this start, as it was not read: {e:#}"))?;
                bcb::Bcb::default()
            }
        };
        let request = message.request();
        if !request.work.lasts()
            && let Err(e) = bcb::clear(&misc)
        {
            skyward_sys::kmsg(&format!("misc is left as it was, so the next start comes back here: {e:#}"))?;
        }
        let cfg = DeviceConfig::load(Path::new("/").join(ramdisk::CONFIG))?;
        skyward_sys::kmsg(&format!(
            "{} {} recovery up, misc command {:?} args {:?}, asking for {:?}",
            cfg.device.codename,
            skyward_info::VERSION,
            message.command,
            message.args,
            request.work
        ))?;
        if !request.unknown.is_empty() {
            skyward_sys::kmsg(&format!("misc arguments this recovery does not know: {:?}", request.unknown))?;
        }
        if request.work == bcb::Work::Exit {
            return skyward_sys::power(if request.shutdown_after { Power::Off } else { Power::System });
        }
        // An update the system asked for starts counting its starts in misc,
        // as Android's own recovery counts them, so that one a restart cuts
        // off is taken up again as a retry; one that follows the kernel
        // stopping is not started at all.
        #[cfg(target_os = "android")]
        if let bcb::Work::Update(update) = &request.work
            && update.retry == 0
            && !ui::panicked()
        {
            bcb::write(&misc, &message.with_retry(1))?;
        }
        // The kernel starts the clock from the RTC, days after 1970 on these
        // phones; the screen and the files written still work without the
        // real time, so a failure goes to the kernel log.
        #[cfg(target_os = "android")]
        match skyward_sys::clock::set_from_rtc() {
            Ok(ms) => skyward_sys::kmsg(&format!("clock set to {} ms from the RTC and persist", ms))?,
            Err(e) => skyward_sys::kmsg(&format!("clock not set: {e:#}"))?,
        }
        // The kernel starts every core at its top frequency, and keeps idle
        // ones from powering down, until the phone's own system boots and
        // changes that; left so, the phone drains its battery with the
        // screen off. The recovery works either way, so a failure goes to
        // the kernel log.
        #[cfg(target_os = "android")]
        match skyward_sys::cpu::run_as_system() {
            Ok(done) => skyward_sys::kmsg(&format!("the CPUs run as the system runs them: {}", done.join(", ")))?,
            Err(e) => skyward_sys::kmsg(&format!("the CPUs run as the kernel started them: {e:#}"))?,
        }
        #[cfg(target_os = "android")]
        {
            use skyward_ui::app::Screen;
            // fastbootd rewrites super, which it cannot do while the slot's
            // partitions are mapped and mounted, so fastboot runs without
            // them and without what runs from them. So does work on whole
            // partitions the system asks for, as in Android's own recovery:
            // erasing them, which may take super with them, and undoing
            // shared blocks, which writes to the slot's own.
            let mut programs = cfg.services.clone();
            if !matches!(request.work, bcb::Work::Fastboot | bcb::Work::WipeAb { .. } | bcb::Work::UnshareBlocks) {
                // A phone whose slot cannot be made out still shows its pages:
                // the partitions then stay unmapped, and what runs from them
                // does not start, which is worse than a recovery that cannot be
                // seen but better than one that will not come up at all.
                match booted_slot() {
                    Ok(slot) => match prepare(&cfg, slot) {
                        Ok(prepared) => programs.extend(prepared),
                        Err(e) => skyward_sys::kmsg(&format!("the recovery runs without what the slot holds: {e:#}"))?,
                    },
                    Err(e) => skyward_sys::kmsg(&format!("the slot this phone boots from is not known: {e:#}"))?,
                }
            }
            // Everything the drivers were asked for has been answered by now:
            // a start that ends before the pages come up leaves what they said
            // only in the kernel's log, which the phone takes with it.
            keep_kernel_log();
            // From here on the pages run, and what fails in them is mostly
            // the kernel's to say: the chip calibrating, the driver making
            // its interface, a program started again and again. The log is
            // taken every so often from here until the recovery ends, so
            // that a failure late in the pages can be read out afterwards.
            keep_kernel_log_meanwhile();
            let root = Path::new("/");
            ui::run(&cfg, &programs, &root.join(ramdisk::FONT), &root.join(ramdisk::MONO), request, Screen::Home, None)
        }
        #[cfg(not(target_os = "android"))]
        {
            anyhow::bail!("the recovery service runs only on Android")
        }
    };
    run().inspect_err(|e| {
        let _ = skyward_sys::kmsg(&format!("recovery failed: {e:#}"));
        keep_kernel_log();
    })
}

/// Where the phone's own log partition is mounted, and the file the
/// recovery keeps its log in there beside the one in its ramdisk folder.
const ACROSS: &str = "/skyward/across";
const ACROSS_LOG: &str = "/skyward/across/skyward.log";

/// Keep the recovery's log on the phone's log partition as well, which
/// outlives the ramdisk the recovery runs from. Nothing here fails the
/// recovery: a phone without that partition, or one whose filesystem
/// will not mount, only goes without the copy.
#[cfg(target_os = "android")]
fn keep_log_across_boots() {
    use std::ffi::CString;
    let device = Path::new("/dev/block/by-name/logfs");
    if !device.exists() {
        let _ = skyward_sys::kmsg("no log partition on this phone: the log is kept in the ramdisk only");
        return;
    }
    if let Err(e) = std::fs::create_dir_all(ACROSS) {
        let _ = skyward_sys::kmsg(&format!("the folder for the log partition is not made: {e}"));
        return;
    }
    let (Some(source), Some(at)) = (CString::new(device.as_os_str().as_encoded_bytes()).ok(), CString::new(ACROSS).ok()) else {
        return;
    };
    let fstype = CString::new("vfat").expect("no NUL");
    // Read and write, so the log can be appended; the partition holds
    // nothing the phone needs to start, so a copy of the log cannot hurt it.
    let mounted = unsafe {
        libc::mount(
            source.as_ptr(),
            at.as_ptr(),
            fstype.as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
            std::ptr::null(),
        )
    };
    if mounted != 0 {
        let e = std::io::Error::last_os_error();
        let _ = skyward_sys::kmsg(&format!("the log partition is not mounted, so the log is kept in the ramdisk only: {e}"));
        return;
    }
    // The screenshots, the programs' output and the kernel's log go beside it,
    // so where it is has to be known before any of them is written.
    skyward_sys::keep_across(Some(PathBuf::from(ACROSS)));
    // What an earlier start left there grows with every start on a partition
    // of a few megabytes: only the end of it is worth keeping.
    let _ = skyward_sys::keep_tail_of(Path::new(ACROSS_LOG), ACROSS_LOG_MOST);
    match skyward_sys::also_keep_log_at_most(Path::new(ACROSS_LOG), ACROSS_LOG_MOST) {
        Ok(()) => {
            let _ = skyward_sys::kmsg(&format!("the log is kept across starts on the phone's log partition as well, the last {ACROSS_LOG_MOST} bytes of it that are"));
        }
        Err(e) => {
            let _ = skyward_sys::kmsg(&format!("the log partition is mounted but the log is not kept in it: {e:#}"));
        }
    }
}

/// The most the recovery's log keeps on the log partition, and the most the
/// kernel's does: together a few megabytes fit the partition the phone has,
/// with room for the screenshots beside them.
const ACROSS_LOG_MOST: u64 = 1024 * 1024;
const ACROSS_KERNEL_MOST: u64 = 768 * 1024;

/// Keep the kernel's log on the log partition, cut down to what fits there.
/// Nothing here fails the recovery: a phone that keeps no copy of it only
/// goes without the copy.
///
/// The log is written whole first and cut down afterwards. Cutting down
/// before the write looked right and was not: the write opens the file with
/// `File::create`, which empties it, so the file went back to the whole of
/// the kernel's log and the limit was never kept.
fn keep_kernel_log() {
    use std::io::Write;
    let Some(folder) = skyward_sys::across() else {
        return;
    };
    let log = match skyward_sys::kernel_log() {
        Ok(log) => log,
        Err(e) => {
            let _ = skyward_sys::kmsg(&format!("the kernel keeps no log this recovery can read: {e:#}"));
            return;
        }
    };
    let path = folder.join("kernel.log");
    let mut file = match std::fs::File::create(&path) {
        Ok(file) => file,
        Err(e) => {
            let _ = skyward_sys::kmsg(&format!("the kernel log is not kept on the log partition: {e}"));
            return;
        }
    };
    if let Err(e) = file.write_all(log.as_bytes()).and_then(|()| file.sync_all()) {
        let _ = skyward_sys::kmsg(&format!("the kernel log is not written to the log partition: {e}"));
        return;
    }
    drop(file);
    let _ = skyward_sys::keep_tail_of(&path, ACROSS_KERNEL_MOST);
    let _ = skyward_sys::kmsg(&format!("the kernel's log is kept in {}, {} bytes of it", path.display(), log.len()));
}

/// How often the kernel's log is copied to the log partition while the
/// recovery runs.
///
/// Once was not enough: the copy was taken before the pages came up, so
/// everything the kernel said after that -- the chip's calibration, the
/// driver making its interface or not, a program the service directory
/// started again and again -- was only in the kernel's own buffer, which
/// the phone takes with it when it restarts. A failure in the pages could
/// not be read out of any log at all.
const KERNEL_LOG_EVERY: std::time::Duration = std::time::Duration::from_secs(20);

/// Copy the kernel's log to the log partition every so often, on a thread
/// of its own, for as long as the recovery runs. A phone with no log
/// partition is left without the copies, and the thread ends.
#[cfg(target_os = "android")]
fn keep_kernel_log_meanwhile() {
    let Some(_) = skyward_sys::across() else {
        return;
    };
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(KERNEL_LOG_EVERY);
            keep_kernel_log();
            // The log that outlives the start is cut down while it grows, so
            // one long session cannot fill the log partition and crowd out
            // the programs' logs and the screenshots beside it.
            let _ = skyward_sys::trim_kept_logs();
        }
    });
}



/// Hosts have no log partition.
#[cfg(not(target_os = "android"))]
fn keep_log_across_boots() {}

/// Map and mount the slot's partitions from super, then bring up what runs
/// from them, and give the programs the partitions name for the phone's
/// keys, which the recovery keeps running from then on. Recovery has to
/// stay usable when super cannot be mounted, as after it is wiped, so the
/// reason goes to the kernel log instead.
#[cfg(target_os = "android")]
fn prepare(cfg: &DeviceConfig, slot: skyward_vab::Slot) -> Result<Vec<skyward_config::Service>> {
    // The loop driver reads bundle files in a kernel thread, which the
    // phone's rules stop from using recovery's open file. Leave the rules
    // unenforced before any bundle is opened, and for the rest of the run.
    secure::leave_rules_unenforced();
    match skyward_vab::mount_partitions(slot) {
        Ok(mounts) => {
            for d in &mounts.damaged {
                skyward_sys::kmsg(&format!("super: {d}"))?;
            }
            for m in &mounts.partitions {
                skyward_sys::kmsg(&format!("mounted {} on {} ({})", m.partition, m.mount_point.display(), m.filesystem))?;
            }
            let found = secure::libraries().and_then(|libraries| keys::found(slot, libraries.as_deref()));
            let steps = found.as_ref().ok().and_then(|found| found.steps.as_deref().ok());
            let programs = steps.map(keys::programs).unwrap_or_default();
            // Without them the screen still shows and the keys still work,
            // so this reason goes to the kernel log as well.
            if let Err(e) = bring_up(cfg, slot, found) {
                skyward_sys::kmsg(&format!("devices not brought up: {e:#}"))?;
            }
            Ok(programs)
        }
        Err(e) => {
            skyward_sys::kmsg(&format!("partitions not mounted: {e:#}"))?;
            Ok(Vec::new())
        }
    }
}

fn info(config: &str) -> Result<()> {
    let cfg = DeviceConfig::load(config)?;
    let i = skyward_info::collect(&cfg)?;
    println!("model         = {} ({})", i.model, i.codename);
    println!("soc           = {:?}", i.soc);
    println!("cpu           = {} cores, max {:?} kHz", i.cpu.cores, i.cpu.max_khz);
    println!("ram           = {} KiB", i.ram_kib);
    println!("panel         = {:?}", i.panel);
    println!("screen        = {:?} in", i.screen);
    println!("os_version    = {:?}", i.os_version);
    println!("android       = {:?}", i.android);
    println!("patch         = {:?}", i.security_patch);
    println!("kernel        = {}", i.kernel);
    println!("storage       = {} bytes, free {:?}", i.storage.total, i.storage.free);
    println!("battery       = {:?}", i.battery);
    println!("boot          = {:?}", i.boot);
    println!("recovery      = {}", skyward_info::VERSION);
    match i.slot {
        Some(s) => println!("current_slot  = {}", s.suffix()),
        None => println!("current_slot  = (not A/B)"),
    }
    let snap = i.snapshot;
    println!("snapshot      = {snap:?}");
    match snap {
        SnapshotState::None => {}
        SnapshotState::Unknown => println!("  -> /metadata is not mounted; dynamic-partition writes stay refused"),
        _ => println!("  -> dynamic-partition writes are refused while a snapshot is outstanding"),
    }
    let parts = skyward_block::list_by_name(skyward_block::BY_NAME)?;
    println!("partitions    = {} under {}", parts.len(), skyward_block::BY_NAME);
    Ok(())
}

fn identify(path: &Path) -> Result<()> {
    use skyward_install::package::{self, Package};
    let file = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    match package::identify(std::io::BufReader::new(file))? {
        Package::Update(u) => {
            println!("an A/B update to {}", u.version().unwrap_or("an unnamed version"));
            println!("payload.bin at byte {}, {} bytes", u.payload_offset, u.payload_size);
            for key in ["ota-type", "pre-device", "post-build", "post-timestamp", "post-security-patch-level", "pre-build"] {
                if let Some(v) = u.metadata.get(key) {
                    println!("{key:<26} {v}");
                }
            }
            if u.wipes() {
                println!("all user data is erased once it is in, after the user agrees");
            }
        }
        Package::Image(image) => {
            let how = if image.layout.sparse { ", in the sparse format" } else { "" };
            println!("an image of {:?}, {} bytes in its partition{how}", image.kind, image.layout.size);
            #[cfg(target_os = "android")]
            {
                use skyward_install::image::{named, targets};
                let name = path.file_name().and_then(|name| name.to_str()).map(named);
                let logical = skyward_vab::slot_names(booted_slot()?)?;
                for target in targets(image.kind, name, Path::new(skyward_block::BY_NAME), &logical)? {
                    println!("for {}, {:?}", target.name, target.place);
                }
            }
        }
        Package::Script => println!("a zip that installs itself with a script"),
        Package::System(c) => {
            println!("the system {} {} ({}), to install beside the installed one", c.manifest.name, c.manifest.version, c.manifest.id);
            println!("a boot image of {} bytes, a root image of {} bytes ({}), starting {}", c.boot, c.root, c.manifest.filesystem, c.manifest.init);
            println!("its root takes at least {} bytes", c.least());
            if c.init_boot {
                println!("it brings its own init_boot image");
            }
        }
        Package::Unknown => println!("nothing this recovery installs"),
    }
    Ok(())
}

fn slot() -> Result<()> {
    match skyward_vab::current_slot()? {
        Some(s) => println!("{}", s.suffix()),
        None => println!("(not A/B)"),
    }
    #[cfg(target_os = "android")]
    {
        use skyward_vab::boot::BootControl;
        let (binder, hardware) = (skyward_binder::driver::Binder::open()?, skyward_binder::driver::Binder::hardware()?);
        let opened = BootControl::open(&binder, &hardware);
        match opened {
            Ok(control) => {
                let slots = control.slots()?;
                println!("next {}", slots.active.suffix());
                for slot in [skyward_vab::Slot::A, skyward_vab::Slot::B] {
                    let k = slot.number() as usize;
                    println!("{} bootable {} successful {}", slot.suffix(), slots.bootable[k], slots.successful[k]);
                }
                println!("update {:?}", control.merge_status()?);
            }
            Err(e) => println!("{e:#}"),
        }
    }
    Ok(())
}

fn update() -> Result<()> {
    let slot = booted_slot()?;
    println!("standing {:?}", skyward_vab::standing(slot)?);
    for kind in ["snapshot", "snapshot-merge", "user"] {
        println!("target {kind} {:?}", skyward_block::dm::target_version(kind)?);
    }
    let Some(snaps) = skyward_vab::snapshots::Snapshots::lock(false)? else {
        println!("no update was ever applied");
        return Ok(());
    };
    let u = snaps.update()?;
    println!("state {:?} phase {:?} failure {:?}", snaps.state()?, u.merge_phase, u.merge_failure_code);
    println!("snapuserd {} userspace {} allocated {} total {} metadata {}", u.using_snapuserd, u.userspace_snapshots, u.sectors_allocated, u.total_sectors, u.metadata_sectors);
    println!("from {:?}, {:?} for {}, built {:?}", snaps.source()?, snaps.side(slot)?, slot.suffix(), u.source_build_fingerprint);
    println!("needed {}", snaps.needed(slot)?);
    for name in snaps.list()? {
        let s = snaps.status(&name)?;
        println!(
            "{name}: {:?} device {} snapshot {} cow {} + {} allocated {} metadata {} snapuserd {} old {}",
            s.part_state()?,
            s.device_size,
            s.snapshot_size,
            s.cow_partition_size,
            s.cow_file_size,
            s.sectors_allocated,
            s.metadata_sectors,
            s.using_snapuserd,
            s.old_partition_size
        );
        for dev in [name.clone(), format!("{name}-base"), format!("{name}-cow"), format!("{name}-cow-img")] {
            if skyward_block::dm::status(&dev)?.is_some() {
                for line in skyward_block::dm::table_status(&dev)? {
                    println!("  {dev}: {} {}+{} {}", line.kind, line.start, line.sectors, line.text);
                }
            }
        }
    }
    Ok(())
}

fn modules(source: &str) -> Result<()> {
    let graph = skyward_modules::parse_dep(source)?;
    let order = graph.load_order(&[]);
    println!("{} modules in dependency order", order.len());
    for m in &order {
        println!("  {m}");
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_processor_is_started_from_its_remoteproc_folder_unless_it_already_runs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let make = |number: &str, name: &str, state: &str| {
            let d = root.join(number);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("name"), format!("{name}\n")).unwrap();
            std::fs::write(d.join("state"), format!("{state}\n")).unwrap();
            d
        };
        let adsp = make("remoteproc1", "3000000.remoteproc-adsp", "offline");
        let mss = make("remoteproc3", "4080000.remoteproc-mss", "offline");
        let logs = RefCell::new(Vec::new());
        start_remoteprocs_in(root, &["adsp".into()], |line| {
            logs.borrow_mut().push(line.to_string());
            Ok(())
        }).unwrap();
        assert_eq!(std::fs::read_to_string(adsp.join("state")).unwrap().trim(), "start");
        assert_eq!(std::fs::read_to_string(mss.join("state")).unwrap().trim(), "offline", "MSS is not asked to start");
        assert!(logs.borrow().iter().any(|l| l.contains("adsp started")));
        std::fs::write(adsp.join("state"), "running\n").unwrap();
        logs.borrow_mut().clear();
        start_remoteprocs_in(root, &["adsp".into()], |line| {
            logs.borrow_mut().push(line.to_string());
            Ok(())
        }).unwrap();
        assert_eq!(std::fs::read_to_string(adsp.join("state")).unwrap().trim(), "running");
        assert!(logs.borrow().is_empty(), "a running processor is left alone");
        logs.borrow_mut().clear();
        start_remoteprocs_in(root, &["cdsp".into()], |line| {
            logs.borrow_mut().push(line.to_string());
            Ok(())
        }).unwrap();
        assert!(logs.borrow().iter().any(|l| l.contains("no cdsp processor to start")));
    }
}

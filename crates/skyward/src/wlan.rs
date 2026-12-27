//! The phone's WLAN inside the recovery, on a thread of its own: the driver
//! brought up, the phone's own wpa_supplicant joining networks, and an
//! address asked for over DHCP and kept. The screen is told how things
//! stand each time that changes.

use anyhow::{bail, ensure, Context, Result};
use skyward_config::{Firmware, Wlan as Config};
use skyward_net::dhcp::{self, Kept, Lease};
use skyward_net::http::Servers;
use skyward_net::iface;
use skyward_net::reach::{self, Reach};
use skyward_net::supplicant::{self, Bss, Control, Event as Told, Security};
use skyward_net::wlan::{self, Joined, Link, Next, Power, Stage, Traffic, Wlan};
use skyward_sys::worker::{self, Teller};
use std::fs;
use std::net::Ipv4Addr;
use std::os::fd::RawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process, Stdio};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// The first folder the firmware loader looks in that a recovery can
/// write.
const FIRMWARE: &str = "/etc/firmware";

/// The supplicant's settings, and the folder of its control socket, in the
/// recovery service's own folder.
const HOME: &str = "/skyward/run/supplicant";

/// The user the supplicant takes on as it starts, who has to be able to
/// make its socket.
const WIFI: u32 = 1010;

/// How long the driver may take to make its interface, the chip's firmware
/// loading meanwhile.
///
/// Twenty seconds is what upstream has, and it is enough on the platforms
/// it was written for. On this phone it is not: the interface is made only
/// after the chip's driver has given up waiting for the modem's service to
/// answer, which takes about seventy seconds, and the interface then
/// appears with a default address. The ports that have WLAN working on a
/// phone of this make all wait longer -- 45, 45, 30 and 30 seconds -- and
/// none of them still waits twenty.
const INTERFACE_WAIT: Duration = Duration::from_secs(70);

/// How long the interface may take to be raised once the chip has been told
/// to start: the driver turns the request away until the chip answers, and
/// on a phone whose calibration daemon has not run yet it never does.
const UP_WAIT: Duration = Duration::from_secs(70);

/// How long the switch the kernel keeps for the radio is waited for, where
/// the configuration says it starts blocked: the driver registers it as
/// its chip is probed, which is after the modules are loaded.
const UNBLOCK_WAIT: Duration = Duration::from_secs(10);

/// The folder the kernel keeps a switch for each radio it has under.
const RFKILL: &str = "/sys/class/rfkill";

/// How often the interface is raised again while it will not take it.
const UP_POLL: Duration = Duration::from_millis(250);

/// The name of the file the platform driver takes as the word that the
/// phone's file systems are ready, which it waits for before it takes the
/// chip up.
const READY_SWITCH: &str = "fs_ready";

/// How long the chip is given between being told the file system is ready
/// and being told to start, as the phone's own init gives it.
const READY_SETTLE: Duration = Duration::from_secs(2);

/// The switch the driver is turned on through. The kernel's handler for it
/// copies three bytes from the caller's buffer and reads the first two, so
/// the word is written with the byte after it, as the phone's own supplicant
/// writes it: writing two bytes leaves the driver reading one byte past
/// what was written.
const SWITCH: &str = "/dev/wlan";

/// The phone's own daemon that answers the firmware's calibration asks, and
/// how long it is given to be running once the folder its sockets are in is
/// there. It leaves at once where that folder is not, and a chip told to
/// start before it runs is never calibrated: the driver then turns the order
/// away, and the interface never opens.
const DAEMON: &str = "/vendor/bin/cnss-daemon";
const DAEMON_WAIT: Duration = Duration::from_secs(30);

/// How long the daemon has to stay up before it is believed to be running:
/// on this phone one start of it ends within about five milliseconds while
/// the folder its socket belongs in is not there, and one that ends that
/// quickly would otherwise be read as running.
const DAEMON_STEADY: Duration = Duration::from_secs(5);

/// How often the daemon is looked for while it is waited for.
const DAEMON_POLL: Duration = Duration::from_millis(100);

/// The folder the phone's calibration daemon keeps its socket in, which it
/// looks for before it starts and leaves without: the phone's own init makes
/// it, and a recovery that starts the daemon has to make it too. It is in the
/// data partition, so the partition has to be open before the WLAN can come
/// up on a phone whose chip is calibrated by that daemon.
const CALIBRATION: &str = "/data/vendor/wifi";

/// The socket folder inside it, which the daemon makes its own socket in and
/// leaves at once where the folder is not there.
const CALIBRATION_SOCKETS: &str = "/data/vendor/wifi/sockets";

/// The partition the folders above are in, open or not.
const DATA: &str = "/data";

/// The account the folder and the socket belong to.
const WIFI_GROUP: u32 = 1010;

/// What has been written this start. The chip is told to start once, as the
/// phone's own init tells it once: told again it calibrates again, and the
/// calibration it took is thrown away.
static WRITTEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

/// How long the supplicant may take to open its control socket.
const SOCKET_WAIT: Duration = Duration::from_secs(10);

/// How long the supplicant gets to end once asked to.
const END_WAIT: Duration = Duration::from_secs(3);

/// How often a network joined is read for its signal.
const POLL: Duration = Duration::from_secs(5);

/// How often what went over the interface is counted, for how fast it
/// goes.
const TRAFFIC: Duration = Duration::from_secs(1);

/// How long after the network gave no address it is asked again.
const RETRY: Duration = Duration::from_secs(10);

/// What the screen asks of the WLAN.
pub enum Command {
    On,
    Off,
    Scan,
    Join { ssid: Vec<u8>, name: String, security: Security, password: String },
    Leave,
}

/// What comes to the thread: a command, how asking for an address went,
/// how far the network joined reaches, or that the screen has let the
/// thread go.
enum Inbox {
    Command(Command),
    Address(u64, Result<Asked>),
    Reach(u64, Reach),
    End,
}

enum Asked {
    Got(Lease),
    Kept(Kept),
}

/// What the thread tells the screen: how the WLAN stands, or how fast data
/// went over it in the last second.
enum Report {
    Wlan(Wlan),
    Traffic(Traffic),
}

pub struct Worker {
    /// What the thread is asked, each of which wakes it.
    inbox: Teller<Inbox>,
    /// What the screen is told. The thread is waited for once it has been
    /// asked to end.
    worker: worker::Worker<Report>,
}

impl Worker {
    /// Start the thread, with the WLAN off. `modules` are the folders the
    /// driver's modules are found in, `libraries` the bundle of the vendor
    /// interface's libraries, and `servers` where the DNS servers the
    /// network gives are kept for whoever looks names up.
    pub fn start(cfg: Config, modules: Vec<PathBuf>, libraries: Option<PathBuf>, servers: Servers) -> Result<Worker> {
        let (inbox, asked) = worker::telling().context("make the WLAN thread's inbox")?;
        let back = inbox.clone();
        let worker = worker::Worker::start("wlan", move |tell| {
            let mut s = Station { cfg, modules, libraries, servers, state: Wlan::default(), running: None, back, tell };
            s.run(&asked);
        })?;
        Ok(Worker { inbox, worker })
    }

    pub fn send(&self, c: Command) {
        self.inbox.tell(Inbox::Command(c));
    }

    /// Readable while the screen has something to be told.
    pub fn fd(&self) -> RawFd {
        self.worker.fd()
    }

    /// How the WLAN stands now, and how fast data went over it in the last
    /// second, each if told since the last call.
    pub fn told(&self) -> (Option<Wlan>, Option<Traffic>) {
        let (mut wlan, mut traffic) = (None, None);
        for report in self.worker.events() {
            match report {
                Report::Wlan(w) => wlan = Some(w),
                Report::Traffic(t) => traffic = Some(t),
            }
        }
        (wlan, traffic)
    }
}

impl Drop for Worker {
    /// The WLAN goes off with the thread.
    fn drop(&mut self) {
        self.inbox.tell(Inbox::End);
    }
}

/// The supplicant running, and the address the network gave.
struct Running {
    child: Child,
    control: Control,
    monitor: Control,
    mac: [u8; 6],
    found: Vec<Bss>,
    lease: Option<Held>,
    /// The thread asking for an address or to keep one, and its number;
    /// what an earlier one answers is let go.
    asking: Option<(u64, Arc<AtomicBool>)>,
    asked: u64,
    /// The number of the last look at how far the network reaches; what an
    /// earlier one finds is let go.
    probed: u64,
    /// When to ask for an address again after the network gave none.
    retry_at: Option<Instant>,
    polled_at: Instant,
    /// What had gone over the interface when last counted, while it has an
    /// address.
    counted: Option<Counted>,
}

/// The interface's totals in and out, in bytes, and when they were read.
#[derive(Clone, Copy)]
struct Counted {
    at: Instant,
    rx: u64,
    tx: u64,
}

/// A lease, when it was given, and how far keeping it has come: 0 asks its
/// server at the renewal time, 1 any server at the rebinding time, 2 lets
/// it go when it runs out.
struct Held {
    lease: Lease,
    at: Instant,
    phase: u8,
}

impl Held {
    fn due(&self) -> Instant {
        let after = match self.phase {
            0 => self.lease.renew,
            1 => self.lease.rebind,
            _ => self.lease.seconds,
        };
        self.at + Duration::from_secs(after.into())
    }
}

struct Station {
    cfg: Config,
    modules: Vec<PathBuf>,
    libraries: Option<PathBuf>,
    servers: Servers,
    state: Wlan,
    running: Option<Running>,
    /// What a thread asking for an address, or looking how far the
    /// network reaches, answers to: the thread's own inbox.
    back: Teller<Inbox>,
    tell: Teller<Report>,
}

impl Station {
    fn run(&mut self, asked: &worker::Told<Inbox>) {
        let mut told = self.state.clone();
        loop {
            let mut fds = vec![libc::pollfd { fd: asked.fd(), events: libc::POLLIN, revents: 0 }];
            if let Some(r) = &self.running {
                fds.push(libc::pollfd { fd: r.monitor.fd(), events: libc::POLLIN, revents: 0 });
            }
            let timeout = self.next().map_or(-1, |at| at.saturating_duration_since(Instant::now()).as_millis().min(60_000) as i32);
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) } < 0 {
                let e = std::io::Error::last_os_error();
                assert_eq!(e.kind(), std::io::ErrorKind::Interrupted, "poll the WLAN thread's inputs: {e}");
            }
            for message in asked.take() {
                match message {
                    Inbox::Command(c) => self.command(c),
                    Inbox::Address(n, answer) => self.addressed(n, answer),
                    Inbox::Reach(n, reach) => self.reached(n, reach),
                    Inbox::End => return self.off(),
                }
            }
            self.listen();
            self.timers();
            if self.state != told {
                told = self.state.clone();
                self.tell.tell(Report::Wlan(told.clone()));
            }
        }
    }

    /// The soonest a timer is due.
    fn next(&self) -> Option<Instant> {
        let r = self.running.as_ref()?;
        let poll = matches!(self.state.joined, Some(Joined { stage: Stage::Connected(_), .. })).then(|| r.polled_at + POLL);
        let count = r.lease.as_ref().map(|_| r.counted.map_or_else(Instant::now, |c| c.at + TRAFFIC));
        [r.lease.as_ref().filter(|_| r.asking.is_none()).map(Held::due), r.retry_at, poll, count].into_iter().flatten().min()
    }

    fn command(&mut self, c: Command) {
        match c {
            Command::On => self.on(),
            Command::Off => self.off(),
            Command::Scan => {
                if let Some(r) = &self.running {
                    // A scan under way answers FAIL-BUSY, and its results
                    // come all the same.
                    if let Err(e) = r.control.ask("SCAN") {
                        self.lost(e);
                    }
                }
            }
            Command::Join { ssid, name, security, password } => {
                self.unaddress();
                let mut joined = Joined { ssid, name, security, stage: Stage::Joining };
                if let Err(e) = self.join(&joined, &password) {
                    let _ = skyward_sys::kmsg(&format!("joining {} failed: {e:#}", joined.name));
                    joined.stage = Stage::Failed;
                }
                self.state.joined = Some(joined);
            }
            Command::Leave => {
                self.unaddress();
                if let Some(r) = &self.running
                    && let Err(e) = r.control.order("REMOVE_NETWORK all")
                {
                    self.lost(e);
                }
                self.state.joined = None;
            }
        }
    }

    fn on(&mut self) {
        if self.running.is_some() {
            return;
        }
        self.state.power = Power::Starting;
        self.tell.tell(Report::Wlan(self.state.clone()));
        match self.start() {
            Ok(r) => {
                self.running = Some(r);
                self.state.power = Power::On;
                self.command(Command::Scan);
            }
            Err(e) => {
                let _ = skyward_sys::kmsg(&format!("the WLAN did not come up: {e:#}"));
                self.state.power = Power::Failed(format!("{e:#}"));
            }
        }
    }

    fn start(&self) -> Result<Running> {
        bring_up(&self.cfg, &self.modules)?;
        let mut child = start_supplicant(&self.cfg, self.libraries.as_deref())?;
        let socket = Path::new(HOME).join("sockets").join(&self.cfg.interface);
        let connected = (|| -> Result<(Control, Control)> {
            let control = Control::open(&socket)?;
            ensure!(control.ask("PING")?.trim_end() == "PONG", "wpa_supplicant does not answer PING");
            let monitor = Control::open(&socket)?;
            monitor.attach()?;
            Ok((control, monitor))
        })();
        let (control, monitor) = match connected {
            Ok(both) => both,
            Err(e) => {
                end(&mut child, None);
                return Err(e);
            }
        };
        let mac = iface::hardware_address(&self.cfg.interface)?;
        Ok(Running {
            child,
            control,
            monitor,
            mac,
            found: Vec::new(),
            lease: None,
            asking: None,
            asked: 0,
            probed: 0,
            retry_at: None,
            polled_at: Instant::now(),
            counted: None,
        })
    }

    fn off(&mut self) {
        self.unaddress();
        if let Some(mut r) = self.running.take() {
            end(&mut r.child, Some(&r.control));
        }
        if let Err(e) = iface::set_up(&self.cfg.interface, false) {
            let _ = skyward_sys::kmsg(&format!("{e:#}"));
        }
        self.state = Wlan::default();
    }

    /// The supplicant no longer answers: the WLAN is off, and why is said.
    fn lost(&mut self, e: anyhow::Error) {
        let _ = skyward_sys::kmsg(&format!("the WLAN went away: {e:#}"));
        self.off();
        self.state.power = Power::Failed(format!("{e:#}"));
    }

    fn join(&self, joined: &Joined, password: &str) -> Result<()> {
        let r = self.running.as_ref().context("the WLAN is off")?;
        r.control.order("REMOVE_NETWORK all")?;
        let id: u32 = r.control.ask("ADD_NETWORK")?.trim().parse().context("wpa_supplicant numbered the network with no number")?;
        // One the last scan did not see may hide its name, as one added by
        // hand may.
        let hidden = !r.found.iter().any(|b| b.ssid == joined.ssid);
        for c in supplicant::network_commands(id, &joined.ssid, joined.security, password, hidden)? {
            r.control.order(&c)?;
        }
        r.control.order(&format!("SELECT_NETWORK {id}"))
    }

    /// Read what the supplicant has told.
    fn listen(&mut self) {
        let Some(r) = &self.running else { return };
        let messages = match r.monitor.messages() {
            Ok(m) => m,
            Err(e) => return self.lost(e),
        };
        for m in messages {
            let Some(told) = supplicant::event(&m) else { continue };
            match told {
                Told::ScanResults => {
                    if let Err(e) = self.read_scan() {
                        return self.lost(e);
                    }
                }
                Told::ScanFailed => {}
                Told::Terminating => return self.lost(anyhow::anyhow!("wpa_supplicant ended")),
                other => self.joining(&other),
            }
        }
    }

    fn read_scan(&mut self) -> Result<()> {
        let r = self.running.as_mut().expect("scan results come from a supplicant running");
        let mut found = Vec::new();
        let mut first = 0;
        loop {
            let page = supplicant::bss_list(&r.control.ask(&supplicant::bss_command(first))?)?;
            let Some(last) = page.last() else { break };
            first = last.id + 1;
            found.extend(page);
        }
        self.state.networks = wlan::networks(&found);
        r.found = found;
        Ok(())
    }

    fn joining(&mut self, told: &Told) {
        let Some(j) = &mut self.state.joined else { return };
        match j.on(told) {
            Next::Show => {}
            Next::Address => self.ask_address(),
            Next::Unaddress => self.unaddress(),
            Next::Forget => {
                if let Some(r) = &self.running
                    && let Err(e) = r.control.order("REMOVE_NETWORK all")
                {
                    self.lost(e);
                }
            }
        }
    }

    /// Ask the network for an address, on a thread of its own.
    fn ask_address(&mut self) {
        let interface = self.cfg.interface.clone();
        let back = self.back.clone();
        let Some(r) = &mut self.running else { return };
        r.retry_at = None;
        if let Some((_, stop)) = r.asking.take() {
            stop.store(true, Ordering::Relaxed);
        }
        r.asked += 1;
        let n = r.asked;
        let stop = Arc::new(AtomicBool::new(false));
        r.asking = Some((n, stop.clone()));
        let mac = r.mac;
        let keeping = r.lease.as_ref().map(|h| (h.lease.clone(), h.phase));
        thread::spawn(move || {
            let answer = match keeping {
                None => dhcp::obtain(&interface, mac, &stop).map(Asked::Got),
                Some((lease, phase)) => dhcp::keep(&interface, mac, &lease, phase > 0, &stop).map(Asked::Kept),
            };
            back.tell(Inbox::Address(n, answer));
        });
    }

    fn addressed(&mut self, n: u64, answer: Result<Asked>) {
        let Some(r) = &mut self.running else { return };
        if r.asking.as_ref().map(|(m, _)| *m) != Some(n) {
            return;
        }
        r.asking = None;
        let lease = match answer {
            Ok(Asked::Got(lease)) | Ok(Asked::Kept(Kept::Kept(lease))) => lease,
            Ok(Asked::Kept(Kept::Unanswered)) => {
                if let Some(h) = &mut r.lease {
                    h.phase += 1;
                }
                return;
            }
            Ok(Asked::Kept(Kept::Refused)) => {
                self.unaddress();
                return self.ask_address();
            }
            Err(e) if e.is::<skyward_net::Stopped>() => return,
            Err(e) => {
                let _ = skyward_sys::kmsg(&format!("no address: {e:#}"));
                r.retry_at = Some(Instant::now() + RETRY);
                if let Some(j) = &mut self.state.joined {
                    j.stage = Stage::NoAddress(format!("{e:#}"));
                }
                return;
            }
        };
        let same = r.lease.as_ref().is_some_and(|h| (h.lease.address, h.lease.mask, h.lease.router) == (lease.address, lease.mask, lease.router));
        if !same
            && let Err(e) = iface::configure(&self.cfg.interface, lease.address, lease.mask, lease.router)
        {
            let _ = skyward_sys::kmsg(&format!("{e:#}"));
            r.retry_at = Some(Instant::now() + RETRY);
            if let Some(j) = &mut self.state.joined {
                j.stage = Stage::NoAddress(format!("{e:#}"));
            }
            return;
        }
        let _ = skyward_sys::kmsg(&format!(
            "{} has {} ({}) through {:?} for {} s, kept again after {} s",
            self.cfg.interface, lease.address, lease.mask, lease.router, lease.seconds, lease.renew
        ));
        *self.servers.lock().expect("the DNS servers are not held by a thread that panicked") = lease.dns.clone();
        let mut link = Link::new(&lease, r.mac);
        // An address kept keeps how far its network was found to reach; a
        // new one has it looked at.
        link.reach = match &self.state.joined {
            Some(Joined { stage: Stage::Connected(had), .. }) if same => had.reach.clone(),
            _ => None,
        };
        let look = link.reach.is_none().then(|| lease.dns.clone());
        r.lease = Some(Held { lease, at: Instant::now(), phase: 0 });
        if let Some(j) = &mut self.state.joined {
            j.stage = Stage::Connected(link);
        }
        if let Some(dns) = look {
            self.probe(dns);
        }
        self.poll_link();
    }

    /// Look how far the network joined reaches, on a thread of its own, the
    /// page's name looked up in the network's own DNS servers, `dns`.
    fn probe(&mut self, dns: Vec<Ipv4Addr>) {
        let (page, back) = (self.cfg.probe.clone(), self.back.clone());
        let Some(r) = &mut self.running else { return };
        r.probed += 1;
        let n = r.probed;
        thread::spawn(move || {
            let reach = reach::probe(&page, &dns);
            back.tell(Inbox::Reach(n, reach));
        });
    }

    fn reached(&mut self, n: u64, reach: Reach) {
        if self.running.as_ref().is_none_or(|r| r.probed != n) {
            return;
        }
        let Some(Joined { stage: Stage::Connected(link), .. }) = &mut self.state.joined else { return };
        let _ = skyward_sys::kmsg(&format!("the network on {} {reach}", self.cfg.interface));
        link.reach = Some(reach);
    }

    /// Give the address back, and stop asking for one or keeping it.
    fn unaddress(&mut self) {
        let Some(r) = &mut self.running else { return };
        r.retry_at = None;
        if let Some((_, stop)) = r.asking.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if r.lease.take().is_some()
            && let Err(e) = iface::unconfigure(&self.cfg.interface)
        {
            let _ = skyward_sys::kmsg(&format!("{e:#}"));
        }
        // Nothing goes over a network left, and counting starts afresh on
        // the next one.
        if r.counted.take().is_some() {
            self.tell.tell(Report::Traffic(Traffic::default()));
        }
        self.servers.lock().expect("the DNS servers are not held by a thread that panicked").clear();
    }

    fn timers(&mut self) {
        let now = Instant::now();
        let Some(r) = &mut self.running else { return };
        if r.retry_at.is_some_and(|at| now >= at) {
            r.retry_at = None;
            return self.ask_address();
        }
        if r.asking.is_none()
            && let Some(h) = &r.lease
            && now >= h.due()
        {
            if h.phase >= 2 {
                // The lease ran out with no server to keep it.
                self.unaddress();
                if let Some(j) = &mut self.state.joined {
                    j.stage = Stage::Addressing;
                }
            }
            return self.ask_address();
        }
        if now >= r.polled_at + POLL {
            self.poll_link();
        }
        if let Some(r) = &self.running
            && r.lease.is_some()
            && r.counted.is_none_or(|c| now >= c.at + TRAFFIC)
        {
            self.count(now);
        }
    }

    /// Read what has gone over the interface, and tell how fast it went
    /// since the last reading.
    fn count(&mut self, now: Instant) {
        let stats = Path::new("/sys/class/net").join(&self.cfg.interface).join("statistics");
        let read = |name: &str| -> Result<u64> {
            let path = stats.join(name);
            let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
            text.trim().parse().with_context(|| format!("{} holds no count", path.display()))
        };
        let (rx, tx) = match (read("rx_bytes"), read("tx_bytes")) {
            (Ok(rx), Ok(tx)) => (rx, tx),
            (Err(e), _) | (_, Err(e)) => return self.lost(e),
        };
        let Some(r) = &mut self.running else { return };
        if let Some(c) = r.counted {
            let secs = now.duration_since(c.at).as_secs_f64();
            let rate = |total: u64, before: u64| (total.saturating_sub(before) as f64 / secs).round() as u64;
            self.tell.tell(Report::Traffic(Traffic { rx: rate(rx, c.rx), tx: rate(tx, c.tx) }));
        }
        r.counted = Some(Counted { at: now, rx, tx });
    }

    /// Read the network joined for its signal and speed.
    fn poll_link(&mut self) {
        let Some(r) = &mut self.running else { return };
        r.polled_at = Instant::now();
        let Some(Joined { stage: Stage::Connected(link), .. }) = &mut self.state.joined else { return };
        // A plain STATUS has Android's supplicant tell every listener again
        // that the network is connected; this one leaves that out.
        let (signal, status) = match (r.control.ask("SIGNAL_POLL"), r.control.ask("STATUS-NO_EVENTS")) {
            (Ok(signal), Ok(status)) => (signal, status),
            (Err(e), _) | (_, Err(e)) => return self.lost(e),
        };
        let fields = supplicant::fields(&signal);
        if let Some(rssi) = fields.get("RSSI").and_then(|v| v.parse().ok()) {
            link.signal = rssi;
        }
        if let Some(f) = fields.get("FREQUENCY").and_then(|v| v.parse().ok()) {
            link.frequency = f;
        }
        link.speed = fields.get("LINKSPEED").and_then(|v| v.parse().ok());
        link.generation = supplicant::fields(&status).get("wifi_generation").and_then(|v| v.parse().ok());
    }
}

/// Load the driver where its interface is not there yet, tell the chip to
/// start, and bring the interface up.
fn bring_up(cfg: &Config, modules: &[PathBuf]) -> Result<()> {
    // The chip is calibrated by the phone's own daemon, which looks for its
    // socket folder before it does anything and leaves at once where the
    // folder is not there. The phone's own init makes that folder, and so
    // does this: it is in the data partition, so the partition has to be
    // open before the WLAN can come up, which is said plainly here rather
    // than left to fail later as a chip that will not answer.
    calibration().with_context(|| {
        format!("the WLAN is calibrated through {CALIBRATION}, which the data partition holds and which has to be open first")
    })?;
    let net = Path::new("/sys/class/net").join(&cfg.interface);
    if !net.exists() {
        for file in &cfg.firmware {
            place(file)?;
        }
        for path in skyward_modules::load(modules, &cfg.modules)? {
            skyward_sys::kmsg(&format!("loaded {}", path.display()))?;
        }
        // The firmware's calibration asks are answered by the phone's own
        // daemon, which leaves at once where the folder made above is not
        // there and is started again by the service directory each time.
        // Calibrating with no one to answer leaves the chip waiting, and
        // the driver turns the order to start away, so it is waited for.
        if let Err(e) = wait_for_daemon() {
            skyward_sys::kmsg(&format!("{e:#}"))?;
        }
    }
    tell_the_chip(cfg)?;
    let until = Instant::now() + INTERFACE_WAIT;
    while !net.exists() {
        if Instant::now() >= until {
            // The chip was told and made no interface: what it was told is
            // taken back, so that the retry the pages offer tells it again
            // instead of passing the telling over as already done and
            // waiting out the same twenty seconds for nothing.
            tell_the_chip_again();
            bail!("the driver made no {} in {} seconds", cfg.interface, INTERFACE_WAIT.as_secs());
        }
        thread::sleep(Duration::from_millis(100));
    }
    if cfg.unblock {
        unblock()?;
    }
    raise(cfg)
}

/// Lift the block the kernel keeps on the radios, for the driver whose radio
/// starts blocked.
///
/// On these phones the switch's two files disagree on what they mean: on a
/// phone whose WLAN is not blocked the `soft` file reads 0 and the `state`
/// file reads 1, so writing 0 to `state` leaves the radio blocked and the
/// interface then refuses to be raised with "Operation not possible due to
/// RF-kill". Writing 0 to `soft` is what lifts it, and `state` is then read
/// back to check that it took.
///
/// Only the WLAN's switch is written: the bluetooth radio has one of its
/// own in the same folder, and lifting that one would turn bluetooth on,
/// which the recovery has no use for and the user did not ask for. Measured
/// on this phone: rfkill0 is bt_power with soft=1 (blocked), rfkill1 is the
/// WLAN's phy0 with soft=0 and state=1 (not blocked).
fn unblock() -> Result<()> {
    let until = Instant::now() + UNBLOCK_WAIT;
    loop {
        let mut found = 0usize;
        let mut still_blocked = Vec::new();
        if let Ok(entries) = fs::read_dir(RFKILL) {
            for entry in entries.flatten() {
                let kind = fs::read_to_string(entry.path().join("type")).unwrap_or_default();
                if kind.trim() != "wlan" {
                    continue;
                }
                let soft = entry.path().join("soft");
                let state = entry.path().join("state");
                if !soft.exists() && !state.exists() {
                    continue;
                }
                found += 1;
                let name = fs::read_to_string(entry.path().join("name")).unwrap_or_default();
                if soft.exists() {
                    if let Err(e) = fs::write(&soft, "0") {
                        still_blocked.push(format!("{name}: writing 0 to {} failed: {e}", soft.display()));
                        continue;
                    }
                }
                // The state file is the one the kernel itself writes, and on
                // these phones 1 is unblocked and 0 is blocked, the inverse
                // of the soft file's sense. It is read back rather than
                // trusted, since writing soft is allowed and silently does
                // nothing on some phones.
                match fs::read_to_string(&state) {
                    Ok(v) if v.trim() == "0" => still_blocked.push(format!("{name}: still blocked after writing 0 to {}", soft.display())),
                    Ok(_) => {}
                    Err(e) => still_blocked.push(format!("{name}: {} is not readable: {e}", state.display())),
                }
            }
        }
        if found > 0 {
            if still_blocked.is_empty() {
                skyward_sys::kmsg(&format!("the {found} switch the WLAN is blocked through was written unblocked"))?;
                return Ok(());
            }
            // A switch that stays blocked is told of and the WLAN goes on to
            // be brought up all the same: the interface then says plainly
            // that it was turned away for RF-kill, which is a better failure
            // to show than one this recovery guessed at.
            skyward_sys::kmsg(&format!("some radios are still blocked: {}", still_blocked.join("; ")))?;
            return Ok(());
        }
        if Instant::now() >= until {
            skyward_sys::kmsg(&format!("the kernel has no switch for the radios under {RFKILL} after {} seconds, so none was unblocked", UNBLOCK_WAIT.as_secs()))?;
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Make the folder the phone's calibration daemon keeps its socket in, with
/// the owner and the mode the phone's own init gives it, where it is not
/// there yet.
///
/// This is called before the service directory starts, and not when the WLAN
/// page first tries to bring the chip up: the daemon is started by that
/// directory as soon as it runs, looks for this folder, and leaves at once
/// where it is not there. Left to the page, every start of the daemon in
/// between ended that way -- 82 of them before the page was opened on this
/// phone -- and the chip was then told to start with no one to answer its
/// calibration. The phone's own init makes these folders in post-fs-data,
/// before it starts the daemon at all, and this now does the same.
pub(crate) fn calibration() -> Result<()> {
    let mut missing: Vec<&str> = Vec::new();
    for folder in [CALIBRATION, CALIBRATION_SOCKETS] {
        if !Path::new(folder).is_dir() {
            missing.push(folder);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    // Where the data partition is itself open, the phone's own system has
    // made these folders at every start it has taken, and one that is not
    // there is left alone: the partition holds what the phone keeps, and a
    // recovery writes none of it. Where the partition is not open, the path
    // is in the recovery's own file systems, which go away with the start,
    // and the folders are made there so that the chip can be calibrated
    // before the phone's data has been unlocked.
    ensure!(
        !skyward_block::mount::is_mount_point(Path::new(DATA))?,
        "{} is not there though the data partition is open, and a recovery writes none of that partition",
        missing[0]
    );
    let accounts = skyward_sys::ueventd::accounts(&skyward_sys::ueventd::PASSWD_FILES);
    let id = skyward_sys::ueventd::account(&accounts, "wifi").with_context(|| format!("the phone has no account named wifi, which has to own {}", missing[0]))?;
    for folder in &missing {
        let at = Path::new(folder);
        fs::create_dir_all(at).with_context(|| format!("make {folder}"))?;
        open_the_way_to(Path::new(DATA), at, &[CALIBRATION, CALIBRATION_SOCKETS])?;
        std::os::unix::fs::chown(at, Some(id), Some(WIFI_GROUP)).with_context(|| format!("give {folder} to the account the phone's own init gives it"))?;
        fs::set_permissions(at, fs::Permissions::from_mode(0o770)).with_context(|| format!("close {folder} as the phone's own init closes it"))?;
    }
    Ok(())
}

/// Give the folders on the way from the data partition to `leaf` the right
/// to be walked through by accounts other than their owner, up to the first
/// folder that is one of `leaves` or the data partition itself: a folder the
/// recovery makes on that way is made as root with the recovery's own umask,
/// and the phone's calibration daemon runs as the phone's own system
/// account, which then cannot reach the socket folder. The data partition
/// keeps the mode the recovery's image gives it, and the folder the wifi
/// account owns is left to the ownership that lets the daemon in.
fn open_the_way_to(root: &Path, leaf: &Path, leaves: &[&str]) -> Result<()> {
    let mut at = leaf.parent();
    while let Some(folder) = at {
        if folder == root {
            return Ok(());
        }
        if !leaves.iter().any(|l| Path::new(l) == folder) {
            let mode = fs::metadata(folder).with_context(|| format!("read the mode of {}", folder.display()))?.permissions().mode() & 0o777;
            if mode & 0o001 == 0 {
                fs::set_permissions(folder, fs::Permissions::from_mode(0o755))
                    .with_context(|| format!("open {} to the accounts that walk through it", folder.display()))?;
            }
        }
        at = folder.parent();
    }
    Ok(())
}

/// Wait until the phone's own calibration daemon is running, which the
/// service directory starts again after each time it left: until the folder
/// of its sockets is there, every start of it ends at once, and the chip
/// told to start before it runs is never calibrated. A daemon that does not
/// come up is said plainly rather than waited out, and the chip is told to
/// start all the same: a phone whose daemon the recovery cannot run may
/// still have a chip that needs no calibration.
fn wait_for_daemon() -> Result<()> {
    let until = Instant::now() + DAEMON_WAIT;
    // Found once is not enough. On this phone the daemon is started again by
    // the service directory each time it leaves, and it leaves within a few
    // milliseconds of starting while the folder its socket belongs in is not
    // there: a run that ended four milliseconds after it began was read as
    // "running, and answers the chip's calibration asks", and the chip was
    // then told to start with no one to answer it. So the daemon has to be
    // the same one across a stretch of time before it is believed.
    loop {
        let Some(first) = crate::services::running(DAEMON) else {
            if Instant::now() >= until {
                return Err(anyhow::anyhow!("{DAEMON} is not running, so the chip is left to calibrate with no one to answer it"));
            }
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        // The same process has to still be there after the stretch: another
        // one taking its place means it left and was started again, which is
        // the failure this waits for the end of.
        let steady_until = Instant::now() + DAEMON_STEADY;
        loop {
            thread::sleep(DAEMON_POLL);
            match crate::services::running(DAEMON) {
                Some(pid) if pid == first => {
                    if Instant::now() >= steady_until {
                        return skyward_sys::kmsg(&format!(
                            "{DAEMON} has run for {} seconds without leaving, and answers the chip's calibration asks",
                            DAEMON_STEADY.as_secs()
                        ));
                    }
                }
                _ if Instant::now() >= until => {
                    return Err(anyhow::anyhow!("{DAEMON} keeps leaving before it stays up, so the chip is left to calibrate with no one to answer it"));
                }
                _ => {
                    thread::sleep(Duration::from_millis(100));
                    break;
                }
            }
        }
    }
}

/// Write what the configuration says tells the chip to start, once this
/// start: the chip is told the file system is ready, calibrates, and is told
/// to start after that. Told to start in the same breath it passes the order
/// by, and the interface it makes will not open.
fn tell_the_chip(cfg: &Config) -> Result<()> {
    let told = WRITTEN.get_or_init(|| Mutex::new(HashSet::new()));
    for w in &cfg.writes {
        let already = match told.lock() {
            Ok(written) => written.contains(&w.path),
            Err(e) => e.into_inner().contains(&w.path),
        };
        if already {
            continue;
        }
        // The driver's own handler for the switch copies three bytes from
        // the caller's buffer and looks at the first two, so what is written
        // to it is the word and the byte after it, as the phone's own
        // supplicant writes it. Another file takes the value as it stands.
        let wrote = if w.path == SWITCH {
            let mut bytes = w.value.clone().into_bytes();
            bytes.push(0);
            fs::write(&w.path, bytes)
        } else {
            fs::write(&w.path, &w.value)
        };
        wrote.with_context(|| format!("write {} to {}", w.value, w.path))?;
        match told.lock() {
            Ok(mut was) => was.insert(w.path.clone()),
            Err(e) => e.into_inner().insert(w.path.clone()),
        };
        if Path::new(&w.path).file_name().is_some_and(|name| name == READY_SWITCH) {
            skyward_sys::kmsg(&format!("the chip is given {} seconds to take {} before it is told to start", READY_SETTLE.as_secs(), w.value))?;
            thread::sleep(READY_SETTLE);
        }
    }
    Ok(())
}

/// Have the chip told to start again on the next try, for a try in which the
/// interface would not open even though the chip was told.
fn tell_the_chip_again() {
    if let Some(told) = WRITTEN.get()
        && let Ok(mut written) = told.lock()
    {
        written.clear();
    }
}

/// Bring the interface up, asking again while the driver turns it away: the
/// driver does so until the chip answers, and the chip answers only after it
/// has calibrated.
fn raise(cfg: &Config) -> Result<()> {
    let until = Instant::now() + UP_WAIT;
    let mut said = false;
    loop {
        match iface::set_up(&cfg.interface, true) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if Instant::now() >= until {
                    tell_the_chip_again();
                    return Err(e).with_context(|| {
                        format!("bring {} up, which it would not take in {} seconds", cfg.interface, UP_WAIT.as_secs())
                    });
                }
                if !said {
                    said = true;
                    skyward_sys::kmsg(&format!("{} is not open to being raised yet, and is asked again: {e:#}", cfg.interface))?;
                }
            }
        }
        thread::sleep(UP_POLL);
    }
}

/// Put a file the driver asks for where the firmware loader looks. One the
/// phone may be without is passed over where the phone has none, and the
/// loader then tells the driver so, as it does in the phone's own system.
/// Where the partition `name` shows, and whether this call took it up:
/// the phone's own table's mount point, mounted as that table mounts it
/// when nothing shows there yet.
fn reach(name: &str) -> Result<(PathBuf, bool)> {
    let entry = skyward_block::fstab::partition(name)?
        .with_context(|| format!("the phone's own table does not mount {name}"))?;
    let at = PathBuf::from(&entry.mount_point);
    if skyward_block::mount::is_mount_point(&at)? {
        return Ok((at, false));
    }
    skyward_block::fstab::mount(name)?;
    Ok((at, true))
}

fn place(file: &Firmware) -> Result<()> {
    place_in(file, Path::new(FIRMWARE))
}

fn place_in(file: &Firmware, root: &Path) -> Result<()> {
    let to = root.join(&file.name);
    let dir = to.parent().expect("a firmware file is in a folder");
    fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
    match read_firmware(file)? {
        Some((from, bytes)) => {
            let count = bytes.len();
            fs::write(&to, bytes).with_context(|| format!("write {}", to.display()))?;
            skyward_sys::kmsg(&format!(
                "{} came from {}, {} bytes, and is written at {}",
                file.name,
                from.display(),
                count,
                to.display()
            ))
            .unwrap_or(());
            Ok(())
        }
        None => skyward_sys::kmsg(&format!("the phone has no {}, and the driver starts without it", file.path)),
    }
}

/// Read the first source of `file` that exists, falling back to its second
/// path where the phone has no file at the first. A partition is mounted
/// only while its file is read; one that will not open is treated as a
/// source without the file when there is a fallback to read instead.
fn read_firmware(file: &Firmware) -> Result<Option<(PathBuf, Vec<u8>)>> {
    match &file.partition {
        None => {
            let path = Path::new(&file.path);
            match fs::read(path) {
                Ok(bytes) => Ok(Some((path.to_path_buf(), bytes))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing_source(e, file, path),
                Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
            }
        }
        Some(partition) => {
            // The phone's own table says where this partition shows, and the
            // recovery has usually mounted it there already for the programs
            // that read it: mounting it a second time would fail with the
            // partition busy. It is read where it is, and taken down again
            // only when this took it up.
            let at = Path::new(skyward_block::BY_NAME).join(partition);
            match reach(partition) {
                Ok((mount_point, ours)) => {
                    let path = mount_point.join(&file.path);
                    let read = fs::read(&path);
                    if ours {
                        skyward_block::mount::umount(&mount_point).ok();
                    }
                    match read {
                        Ok(bytes) => Ok(Some((path, bytes))),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing_source(e, file, &path),
                        Err(e) => Err(e).with_context(|| format!("read {} on {partition}", file.path)),
                    }
                }
                // A phone whose table names this partition but whose storage
                // keeps it from opening still has a driver that starts, as
                // its own system starts it, when the file is one it may be
                // without -- or when the installed system carries another
                // copy of the file to read instead.
                Err(e) => {
                    if let Some(fallback) = &file.fallback {
                        skyward_sys::kmsg(&format!(
                            "{at:?} is not open; reading {} instead for {}: {e:#}",
                            fallback, file.path
                        ))
                        .unwrap_or(());
                        read_fallback(file)
                    } else if file.optional {
                        skyward_sys::kmsg(&format!("{at:?} is not open, and the driver starts without {}: {e:#}", file.path))?;
                        Ok(None)
                    } else {
                        Err(e).with_context(|| format!("reach {partition}, which holds {}", file.path))
                    }
                }
            }
        }
    }
}

fn missing_source(
    error: std::io::Error,
    file: &Firmware,
    primary: &Path,
) -> Result<Option<(PathBuf, Vec<u8>)>> {
    if file.fallback.is_some() {
        return read_fallback(file);
    }
    if file.optional {
        return Ok(None);
    }
    Err(anyhow::Error::new(error)).with_context(|| format!("read {}", primary.display()))
}

fn read_fallback(file: &Firmware) -> Result<Option<(PathBuf, Vec<u8>)>> {
    let Some(fallback) = file.fallback.as_deref() else { return Ok(None) };
    let path = Path::new(fallback);
    match fs::read(path) {
        Ok(bytes) => Ok(Some((path.to_path_buf(), bytes))),
        Err(e) if file.optional && e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {} as the fallback for {}", path.display(), file.path)),
    }
}

/// Start the supplicant on the interface, and wait for its control socket.
fn start_supplicant(cfg: &Config, libraries: Option<&Path>) -> Result<Child> {
    let home = Path::new(HOME);
    let sockets = home.join("sockets");
    fs::create_dir_all(&sockets).with_context(|| format!("make {}", sockets.display()))?;
    fs::set_permissions(home, fs::Permissions::from_mode(0o755)).with_context(|| format!("open {} to the supplicant", home.display()))?;
    std::os::unix::fs::chown(&sockets, Some(WIFI), Some(WIFI)).with_context(|| format!("give {} to the supplicant", sockets.display()))?;
    fs::set_permissions(&sockets, fs::Permissions::from_mode(0o770)).with_context(|| format!("keep {} to the supplicant", sockets.display()))?;
    let settings = home.join("wpa_supplicant.conf");
    fs::write(&settings, format!("ctrl_interface={}\nupdate_config=0\np2p_disabled=1\npmf=1\nsae_pwe=2\n", sockets.display()))
        .with_context(|| format!("write {}", settings.display()))?;
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o644)).with_context(|| format!("open {} to the supplicant", settings.display()))?;
    let socket = sockets.join(&cfg.interface);
    // One an earlier run left would answer nothing.
    if socket.exists() {
        fs::remove_file(&socket).with_context(|| format!("take away {}", socket.display()))?;
    }
    let mut path: Vec<String> = cfg.libraries.clone();
    if let Some(dir) = libraries {
        path.push(dir.to_string_lossy().into_owned());
    }
    // What the supplicant says as it leaves is the only account of why it
    // did, and with its output gone nowhere it says nothing at all. It is
    // kept in the log the phone's own programs are kept in, which outlives
    // the start.
    let said = crate::services::log_file(&cfg.supplicant);
    let _ = skyward_sys::kmsg(match &said {
        Some(_) => "the supplicant is started, and what it says is kept with the phone's other programs for this start",
        None => "the supplicant is started, and what it says goes nowhere for this start: the log is not there",
    });
    let out = match &said {
        Some(file) => file.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null()),
        None => Stdio::null(),
    };
    let err = match &said {
        Some(file) => file.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null()),
        None => Stdio::null(),
    };
    let mut child = Process::new(&cfg.supplicant)
        .args(["-i", &cfg.interface, "-D", "nl80211", "-c"])
        .arg(&settings)
        .env("LD_LIBRARY_PATH", path.join(":"))
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .with_context(|| format!("start {}", cfg.supplicant))?;
    let until = Instant::now() + SOCKET_WAIT;
    while !socket.exists() {
        if let Some(status) = child.try_wait().context("look at wpa_supplicant")? {
            bail!("wpa_supplicant ended as it started: {status}");
        }
        if Instant::now() >= until {
            end(&mut child, None);
            bail!("wpa_supplicant opened no control socket in {} seconds", SOCKET_WAIT.as_secs());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(child)
}

/// End the supplicant: asked to, where it can be, and killed after a while.
fn end(child: &mut Child, control: Option<&Control>) {
    if let Some(c) = control {
        let _ = c.ask("TERMINATE");
        let until = Instant::now() + END_WAIT;
        while Instant::now() < until {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn a_missing_firmware_source_is_read_from_its_fallback() {
        let dir = tempdir().unwrap();
        let fallback = dir.path().join("vendor.ini");
        fs::write(&fallback, b"vendor-settings").unwrap();
        let file = Firmware {
            name: "wlan/WCNSS_qcom_cfg.ini".into(),
            path: dir.path().join("missing-persist.ini").display().to_string(),
            fallback: Some(fallback.display().to_string()),
            partition: None,
            optional: false,
        };
        let root = dir.path().join("firmware");
        place_in(&file, &root).unwrap();
        assert_eq!(fs::read(root.join("wlan/WCNSS_qcom_cfg.ini")).unwrap(), b"vendor-settings");
    }

    #[test]
    fn the_folders_on_the_way_to_the_calibration_sockets_are_opened_for_the_daemons_account() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let vendor = root.join("vendor");
        let wifi = vendor.join("wifi");
        let sockets = wifi.join("sockets");
        fs::create_dir_all(&sockets).unwrap();
        // What the recovery's umask leaves the folder it makes on the way.
        fs::set_permissions(&vendor, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&wifi, fs::Permissions::from_mode(0o770)).unwrap();
        let leaves = [wifi.to_str().unwrap(), sockets.to_str().unwrap()];
        open_the_way_to(root, &sockets, &leaves).unwrap();
        assert_eq!(fs::metadata(&vendor).unwrap().permissions().mode() & 0o777, 0o755, "the folder the recovery made on the way can be walked through");
        assert_eq!(fs::metadata(&wifi).unwrap().permissions().mode() & 0o777, 0o770, "the folder the daemon's own account owns is left as the phone's init closes it");
    }

    #[test]
    fn the_first_firmware_source_wins_where_it_exists() {
        let dir = tempdir().unwrap();
        let first = dir.path().join("persist.ini");
        let fallback = dir.path().join("vendor.ini");
        fs::write(&first, b"persist-settings").unwrap();
        fs::write(&fallback, b"vendor-settings").unwrap();
        let file = Firmware {
            name: "wlan/WCNSS_qcom_cfg.ini".into(),
            path: first.display().to_string(),
            fallback: Some(fallback.display().to_string()),
            partition: None,
            optional: false,
        };
        let root = dir.path().join("firmware");
        place_in(&file, &root).unwrap();
        assert_eq!(fs::read(root.join("wlan/WCNSS_qcom_cfg.ini")).unwrap(), b"persist-settings");
    }
}

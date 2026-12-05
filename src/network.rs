//! Wi-Fi: the chip start, `wpa_supplicant`, the saved network, DHCP and the clock.
//!
//! Adapted from amazing-a32-os. The J2 Prime differs in these ways, all found by
//! running the steps by hand on the console:
//!
//! - The launcher is `6620_launcher -p /system/etc/firmware/`.
//! - The driver loads its firmware from the fixed path `/etc/firmware`, and reads
//!   its MAC address from `/efs/wifi/.mac.info` on the `EFS` partition. Without the
//!   firmware the power on fails; without the file the address is all zeros.
//! - Samsung's `wpa_supplicant` skips every scan and connection, logging
//!   `bUseNetwork false`, until it receives the private command `USE_NETWORK ON`,
//!   which the Android framework normally sends.
//! - The stock `dhcpcd` is a cut-down build that takes neither `-1` nor `-B`, so
//!   the DHCP client is the one in `dhcp.rs`.

use crate::dhcp::{self, MessageType};
use crate::pid1::{cstring, heartbeat, log, logged_command, make_char_device, run_child, stock_command, write_private_file};
use crate::watchdog::Service;
use crate::{sntp, usb, wifi};
use std::fs;
use std::io::{self, Read};
use std::net::{Ipv4Addr, ToSocketAddrs, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::raw::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

extern "C" {
    fn mount(
        source: *const c_char,
        target: *const c_char,
        fstype: *const c_char,
        flags: c_ulong,
        data: *const c_void,
    ) -> c_int;
    fn setsockopt(socket: c_int, level: c_int, name: c_int, value: *const c_void, length: c_uint) -> c_int;
    fn syscall(number: c_long, ...) -> c_long;
    fn ioctl(fd: c_int, request: c_int, ...) -> c_int;
}

const MS_RDONLY: c_ulong = 1;
const SOL_SOCKET: c_int = 1;
const SO_BINDTODEVICE: c_int = 25;
const SYS_SETTIMEOFDAY: c_long = 79;

pub const INTERFACE: &str = "wlan0";
const OPERSTATE: &str = "/sys/class/net/wlan0/operstate";
pub const STATE_FILE: &str = "/run/wifi-state";
pub const READY: &str = "ready";

/// `EFS` holds the MAC address. Like the other partitions that cannot be restored,
/// it is only mounted read-only, and `noload` keeps the journal from being replayed.
const EFS_DEVICE: &str = "/dev/EFS";
const EFS_DIR: &str = "/efs";

const FIRMWARE_PATH_PARAMETER: &str = "/sys/module/firmware_class/parameters/path";
const FIRMWARE_DIR: &str = "/system/etc/firmware";
const SYS_CHAR_DEVICES: &str = "/sys/dev/char";
/// Made from `/sys/dev/char` once the kernel lists them; the later ones appear
/// after `wmt_loader`.
const WMT_DEVICES: &[&str] = &["wmtdetect", "btif", "ttyMT2", "stpwmt", "wmtWifi", "stpbt"];
const WMT_WIFI_DEVICE: &str = "/dev/wmtWifi";
const WMT_LOADER: &str = "/system/bin/wmt_loader";
const WMT_LOADER_LOG: &str = "/run/wmt_loader.log";
const WMT_LOADER_WAIT: Duration = Duration::from_secs(10);
const LAUNCHER: &str = "/system/bin/6620_launcher";
const LAUNCHER_LOG: &str = "/run/6620_launcher.log";
const LAUNCHER_DELAY: Duration = Duration::from_secs(8);
const POWER_ATTEMPTS: u32 = 3;
const INTERFACE_WAIT: Duration = Duration::from_secs(10);

const WPA_SUPPLICANT: &str = "/system/bin/wpa_supplicant";
const WPA_SUPPLICANT_LOG: &str = "/run/wpa.out";
const WPA_CLI: &str = "/system/bin/wpa_cli";
const WPA_CONFIG: &str = "/run/wpa.conf";
const WPA_CONTROL_DIR: &str = "/run/wpa";
/// Android's `wpa_supplicant` drops to this user and exits if it cannot then create
/// its control socket.
const WIFI_UID: u32 = 1010;
const WIFI_DIRS: &[&str] = &["/data/misc/wifi", "/data/misc/wifi/sockets", WPA_CONTROL_DIR];
const WPA_PING_WAIT: Duration = Duration::from_secs(10);
const WPA_COMPLETED: &str = "COMPLETED";
const SCAN_DELAY: Duration = Duration::from_secs(6);
const JOIN_WAIT: Duration = Duration::from_secs(30);
const LEAVE_WAIT: Duration = Duration::from_secs(3);
/// Time for the deauthentication to go out before the radio scans other channels.
const DEAUTH_SETTLE: Duration = Duration::from_secs(1);

/// The passphrase is kept unencrypted, readable only by root.
const SAVED_NETWORK: &str = "/data/j2/wifi-network";
const STOCK_IP: &str = "/system/bin/ip";
const RESOLV_CONF: &str = "/run/resolv.conf";
const DHCP_CLIENT_PORT: u16 = 68;
const DHCP_SERVER_PORT: u16 = 67;
const DHCP_ATTEMPTS: u32 = 4;
const DHCP_REPLY_WAIT: Duration = Duration::from_secs(3);
const LEASE_RETRY: Duration = Duration::from_secs(30);
const CHECK_INTERVAL: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

const TIME_SERVERS: &[&str] = &["time.google.com:123", "pool.ntp.org:123", "216.239.35.0:123"];
const TIME_REPLY_WAIT: Duration = Duration::from_secs(5);
const TIME_SYNC_INTERVAL: Duration = Duration::from_secs(6 * 3600);
const TIME_SYNC_RETRY: Duration = Duration::from_secs(60);
/// RTC_SET_TIME, _IOW('p', 0x0a, struct rtc_time): nine ints. The stock toybox
/// `hwclock` crashes, which left the RTC counting from 2019.
const RTC_SET_TIME: c_int = 0x4024_700a;
const SYS_RTC: &str = "/sys/class/rtc/rtc0/dev";
const RTC_DEVICE: &str = "/dev/rtc0";

/// Whether /data is mounted, so the network can be saved there.
pub static DATA_READY: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct LeaseState {
    /// The address and prefix length set on the interface.
    applied: Option<(Ipv4Addr, u32)>,
    renew_at: Option<Instant>,
}

static LEASE: Mutex<LeaseState> = Mutex::new(LeaseState { applied: None, renew_at: None });

fn lease_state() -> MutexGuard<'static, LeaseState> {
    LEASE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts Wi-Fi, then keeps the saved network joined. Never returns once started.
pub fn run() {
    set_state("starting");
    heartbeat(Service::Network);
    let start = Instant::now();
    if let Err(err) = start_chip() {
        set_state(&format!("failed: {err}"));
        crate::pid1::retire(Service::Network);
        return;
    }
    log(&format!("wifi: started in {} s", start.elapsed().as_secs()));
    set_state(READY);
    keep_working()
}

fn set_state(state: &str) {
    log(&format!("wifi: {state}"));
    let _ = fs::write(STATE_FILE, format!("{state}\n"));
}

/// Runs the steps found by hand, in the same order.
fn start_chip() -> io::Result<()> {
    mount_efs()?;
    fs::write(FIRMWARE_PATH_PARAMETER, FIRMWARE_DIR)?;
    make_wmt_devices()?;
    let loader = run_child(&mut logged_command(WMT_LOADER, WMT_LOADER_LOG)?)?;
    if !loader.success() {
        // It ended with 255 on every start seen, also when Wi-Fi then worked.
        log(&format!("wifi: wmt_loader ended with {loader}"));
    }
    let loaded = wait_until(WMT_LOADER_WAIT, || make_wmt_devices().is_ok() && Path::new(WMT_WIFI_DEVICE).exists());
    if !loaded {
        return Err(io::Error::other("wmt_loader did not add wmtWifi"));
    }
    logged_command(LAUNCHER, LAUNCHER_LOG)?.args(["-p", "/system/etc/firmware/"]).spawn()?;
    thread::sleep(LAUNCHER_DELAY);
    power_on()?;
    run_ip(&["link", "set", INTERFACE, "up"])?;

    prepare_wpa_directories()?;
    logged_command(WPA_SUPPLICANT, WPA_SUPPLICANT_LOG)?
        .args(["-i", INTERFACE, "-Dnl80211"])
        .arg(format!("-c{WPA_CONFIG}"))
        .spawn()?;
    let answers = wait_until(WPA_PING_WAIT, || wpa_cli(&["ping"]).is_ok_and(|reply| reply.trim() == "PONG"));
    if !answers {
        return Err(io::Error::other("wpa_supplicant did not answer"));
    }
    wpa_command(&["raw", "USE_NETWORK", "ON"])
}

fn mount_efs() -> io::Result<()> {
    fs::create_dir_all(EFS_DIR)?;
    mount_read_only(EFS_DEVICE, EFS_DIR)
}

/// Mounts an ext4 partition read-only, without replaying its journal.
pub(crate) fn mount_read_only(device: &str, dir: &str) -> io::Result<()> {
    let source = cstring(device)?;
    let target = cstring(dir)?;
    let fstype = cstring("ext4")?;
    let options = cstring("noload")?;
    // SAFETY: all pointers are valid NUL-terminated strings for the call duration.
    let rc = unsafe { mount(source.as_ptr(), target.as_ptr(), fstype.as_ptr(), MS_RDONLY, options.as_ptr().cast()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("mount {dir}: {}", io::Error::last_os_error())))
    }
}

/// Creates the devices the kernel lists now and that do not exist yet.
fn make_wmt_devices() -> io::Result<()> {
    for entry in fs::read_dir(SYS_CHAR_DEVICES)? {
        let Ok(uevent) = fs::read_to_string(entry?.path().join("uevent")) else {
            continue;
        };
        let Some(device) = wifi::parse_uevent(&uevent) else {
            continue;
        };
        let path = format!("/dev/{}", device.name);
        if WMT_DEVICES.contains(&device.name.as_str()) && !Path::new(&path).exists() {
            make_char_device(&path, device.major, device.minor, 0o600)?;
        }
    }
    Ok(())
}

/// Asks for Wi-Fi power until the interface appears.
fn power_on() -> io::Result<()> {
    let interface = format!("/sys/class/net/{INTERFACE}");
    for attempt in 1..=POWER_ATTEMPTS {
        if let Err(err) = fs::write(WMT_WIFI_DEVICE, "1\n") {
            log(&format!("wifi: power on attempt {attempt} failed: {err}"));
        }
        if wait_until(INTERFACE_WAIT, || Path::new(&interface).exists()) {
            log(&format!("wifi: {INTERFACE} appeared after power on attempt {attempt}"));
            return Ok(());
        }
    }
    Err(io::Error::other(format!("{INTERFACE} did not appear")))
}

fn prepare_wpa_directories() -> io::Result<()> {
    for directory in WIFI_DIRS {
        fs::create_dir_all(directory)?;
        std::os::unix::fs::chown(directory, Some(WIFI_UID), Some(WIFI_UID))?;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o770))?;
    }
    for directory in ["/data", "/data/misc"] {
        if Path::new(directory).exists() {
            fs::set_permissions(directory, fs::Permissions::from_mode(0o755))?;
        }
    }
    fs::write(WPA_CONFIG, format!("ctrl_interface={WPA_CONTROL_DIR}\nupdate_config=0\n"))?;
    fs::set_permissions(WPA_CONFIG, fs::Permissions::from_mode(0o644))
}

/// Polls a condition once a second. It is checked at least once.
fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Runs `wpa_cli` directly, without a shell, so that a passphrase needs no
/// escaping. Its arguments are not logged for the same reason.
fn wpa_cli(arguments: &[&str]) -> io::Result<String> {
    let mut command = stock_command(WPA_CLI);
    command
        .args(["-p", WPA_CONTROL_DIR, "-i", INTERFACE])
        .args(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut output = Vec::new();
    crate::pid1::with_child_waited(|| {
        let mut child = command.spawn()?;
        if let Some(mut stdout) = child.stdout.take() {
            stdout.read_to_end(&mut output)?;
        }
        child.wait().map(|_| ())
    })?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

/// Runs a `wpa_cli` command that answers `OK`. Only its name reaches an error.
fn wpa_command(arguments: &[&str]) -> io::Result<()> {
    let reply = wpa_cli(arguments)?;
    if reply.trim() == "OK" {
        Ok(())
    } else {
        let name = arguments.first().copied().unwrap_or_default();
        Err(io::Error::other(format!("wpa_cli {name} answered: {}", reply.trim())))
    }
}

fn connected_to_access_point() -> bool {
    wifi::wpa_state(&wpa_cli(&["status"]).unwrap_or_default()) == Some(WPA_COMPLETED)
}

/// Leaves the current network, giving the deauthentication time to go out first.
fn leave_network() -> io::Result<()> {
    if connected_to_access_point() {
        wpa_command(&["disconnect"])?;
        if !wait_until(LEAVE_WAIT, || !connected_to_access_point()) {
            log("wifi: still connected after disconnect");
        }
        thread::sleep(DEAUTH_SETTLE);
        log("wifi: left the network");
    }
    wpa_command(&["remove_network", "all"])
}

fn join_network(credentials: &wifi::Credentials) -> io::Result<()> {
    leave_network()?;
    // `disconnect` above stops automatic connections until `reconnect`.
    wpa_command(&["reconnect"])?;
    let id = wpa_cli(&["add_network"])?.trim().to_string();
    if id.parse::<u32>().is_err() {
        return Err(io::Error::other(format!("wpa_cli add_network answered: {id}")));
    }
    wpa_command(&["set_network", &id, "ssid", &credentials.ssid])?;
    wpa_command(&["set_network", &id, "psk", &credentials.psk])?;
    wpa_command(&["set_network", &id, "key_mgmt", "WPA-PSK"])?;
    // Probes for the SSID by name, so that hidden networks are found too.
    wpa_command(&["set_network", &id, "scan_ssid", "1"])?;
    wpa_command(&["enable_network", &id])?;
    wpa_command(&["select_network", &id])?;
    // `select_network` usually starts a scan itself, and then this one answers
    // FAIL-BUSY, which is fine.
    let _ = wpa_cli(&["scan"]);
    thread::sleep(SCAN_DELAY);

    let mut state = String::new();
    let joined = wait_until(JOIN_WAIT, || {
        let status = wpa_cli(&["status"]).unwrap_or_default();
        state = wifi::wpa_state(&status).unwrap_or("unknown").to_string();
        state == WPA_COMPLETED
    });
    if joined {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::TimedOut, format!("did not join the network, last state {state}")))
    }
}

fn load_saved_network() -> Option<wifi::Credentials> {
    if !DATA_READY.load(Ordering::Acquire) {
        return None;
    }
    let text = fs::read_to_string(SAVED_NETWORK).ok()?;
    let credentials = wifi::Credentials::from_saved(&text);
    if credentials.is_none() {
        log("wifi: the saved network is damaged");
    }
    credentials
}

/// The saved network's name, for the panel. Never the passphrase, and nothing is
/// logged, because the panel asks every few seconds.
pub fn saved_network_name() -> Option<String> {
    if !DATA_READY.load(Ordering::Acquire) {
        return None;
    }
    let credentials = wifi::Credentials::from_saved(&fs::read_to_string(SAVED_NETWORK).ok()?)?;
    Some(wifi::display_ssid(&credentials.ssid_bytes()))
}

/// Rejoins the saved network, renews the lease and keeps the clock set.
/// `wpa_supplicant` itself reconnects after a lost connection.
fn keep_working() -> ! {
    heartbeat(Service::Network);
    if let Some(credentials) = load_saved_network() {
        log("wifi: joining the saved network");
        // On a failure `wpa_supplicant` keeps the network and goes on trying.
        if let Err(err) = join_network(&credentials) {
            log(&format!("wifi: saved network not joined yet: {err}"));
        }
    }
    let mut connected = false;
    let mut next_time_sync = Instant::now();
    loop {
        heartbeat(Service::Network);
        let now_connected = fs::read_to_string(OPERSTATE).is_ok_and(|state| state.trim() == "up");
        if now_connected != connected {
            log(if now_connected { "wifi: connected" } else { "wifi: connection lost" });
            connected = now_connected;
        }
        if !connected {
            // The next connection may be to a different network.
            lease_state().renew_at = None;
        } else {
            renew_lease_if_due();
            if lease_state().applied.is_some() && Instant::now() >= next_time_sync {
                next_time_sync = Instant::now()
                    + match sync_clock() {
                        Ok(()) => TIME_SYNC_INTERVAL,
                        Err(err) => {
                            log(&format!("time: {err}"));
                            TIME_SYNC_RETRY
                        }
                    };
            }
        }
        thread::sleep(CHECK_INTERVAL);
    }
}

fn renew_lease_if_due() {
    let due = lease_state().renew_at.is_none_or(|time| Instant::now() >= time);
    if !due {
        return;
    }
    match renew_lease() {
        Ok(text) => log(&format!("dhcp: {text}")),
        Err(err) => {
            log(&format!("dhcp: {err}"));
            lease_state().renew_at = Some(Instant::now() + LEASE_RETRY);
        }
    }
}

/// Gets a lease and applies it. The address is left alone if it did not change,
/// because removing it would break open connections.
pub fn renew_lease() -> io::Result<String> {
    let mut state = lease_state();
    let lease = acquire_lease()?;
    let netmask = lease.netmask.unwrap_or(Ipv4Addr::new(255, 255, 255, 0));
    let prefix = dhcp::prefix_length(netmask).ok_or_else(|| io::Error::other(format!("bad netmask: {netmask}")))?;
    if state.applied != Some((lease.address, prefix)) {
        run_ip(&["-4", "addr", "flush", "dev", INTERFACE])?;
        run_ip(&["addr", "add", &format!("{}/{prefix}", lease.address), "dev", INTERFACE])?;
        state.applied = Some((lease.address, prefix));
    }
    if let Some(router) = lease.router {
        run_ip(&["route", "replace", "default", "via", &router.to_string(), "dev", INTERFACE])?;
    }
    if let Some(dns) = lease.dns {
        fs::write(RESOLV_CONF, format!("nameserver {dns}\n"))?;
    }
    let renew_seconds = wifi::renew_after(lease.lease_seconds);
    state.renew_at = Some(Instant::now() + Duration::from_secs(renew_seconds));
    Ok(format!(
        "address {}/{prefix} router {:?} dns {:?} lease {:?} s, renewing in {renew_seconds} s",
        lease.address, lease.router, lease.dns, lease.lease_seconds
    ))
}

fn acquire_lease() -> io::Result<dhcp::Reply> {
    let mac_text = fs::read_to_string(format!("/sys/class/net/{INTERFACE}/address"))?;
    let mac = dhcp::parse_mac(&mac_text).ok_or_else(|| io::Error::other(format!("bad MAC address: {mac_text}")))?;
    let socket = UdpSocket::bind(("0.0.0.0", DHCP_CLIENT_PORT))?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(DHCP_REPLY_WAIT))?;
    bind_to_device(&socket, INTERFACE)?;
    let xid = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0x6a32_0001, |elapsed| elapsed.subsec_nanos() ^ elapsed.as_secs() as u32);
    let offer = exchange(&socket, &dhcp::build_message(xid, mac, None), xid, mac, MessageType::Offer)?;
    let server = offer.server.ok_or_else(|| io::Error::other("offer has no server identifier"))?;
    let request = dhcp::build_message(xid, mac, Some((offer.address, server)));
    exchange(&socket, &request, xid, mac, MessageType::Ack)
}

/// Sends a message until the wanted reply arrives or the attempts run out.
fn exchange(socket: &UdpSocket, message: &[u8], xid: u32, mac: [u8; 6], wanted: MessageType) -> io::Result<dhcp::Reply> {
    let mut buffer = [0u8; 1500];
    for _ in 0..DHCP_ATTEMPTS {
        socket.send_to(message, ("255.255.255.255", DHCP_SERVER_PORT))?;
        while let Ok((length, _)) = socket.recv_from(&mut buffer) {
            match dhcp::parse_reply(&buffer[..length], xid, mac) {
                Some(reply) if reply.kind == wanted => return Ok(reply),
                Some(reply) if reply.kind == MessageType::Nak => {
                    return Err(io::Error::other("server refused the request"));
                }
                _ => {}
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, format!("no DHCP {wanted:?} received")))
}

fn bind_to_device(socket: &UdpSocket, interface: &str) -> io::Result<()> {
    // SAFETY: the pointer and length describe `interface` for the call duration,
    // and the kernel only reads from it.
    let rc = unsafe {
        setsockopt(socket.as_raw_fd(), SOL_SOCKET, SO_BINDTODEVICE, interface.as_ptr().cast(), interface.len() as c_uint)
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn run_ip(arguments: &[&str]) -> io::Result<()> {
    let status =
        run_child(Command::new(STOCK_IP).args(arguments).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()))?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("ip {arguments:?} failed: {status}")))
    }
}

/// Sets the clock from the first time server that answers, then saves it in the
/// RTC, so that the time is about right after a restart with no network.
fn sync_clock() -> io::Result<()> {
    let mut last_error = io::Error::other("no time server configured");
    for server in TIME_SERVERS {
        match ask_time_server(server) {
            Ok(unix) => {
                set_clock(unix)?;
                let saved = save_clock_to_rtc();
                log(&format!("time: set to {unix} from {server}, rtc saved: {saved:?}"));
                return Ok(());
            }
            Err(err) => last_error = io::Error::other(format!("{server}: {err}")),
        }
    }
    Err(last_error)
}

fn ask_time_server(server: &str) -> io::Result<u64> {
    let target = server.to_socket_addrs()?.next().ok_or_else(|| io::Error::other("the name has no address"))?;
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    socket.set_read_timeout(Some(TIME_REPLY_WAIT))?;
    socket.connect(target)?;
    let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0x6a32_0003, |elapsed| elapsed.as_nanos() as u64);
    socket.send(&sntp::build_request(nonce))?;
    let mut reply = [0u8; sntp::MESSAGE_LEN];
    let length = socket.recv(&mut reply)?;
    sntp::parse_reply(&reply[..length], nonce).ok_or_else(|| io::Error::other("unusable reply"))
}

fn set_clock(unix: u64) -> io::Result<()> {
    // This kernel's 32-bit `struct timeval`. `sntp::parse_reply` keeps `unix` in range.
    let time: [i32; 2] = [unix as i32, 0];
    // SAFETY: `time` is a valid timeval for the call duration, and the time zone
    // argument may be null.
    let rc = unsafe { syscall(SYS_SETTIMEOFDAY, time.as_ptr(), ptr::null::<c_void>()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn save_clock_to_rtc() -> io::Result<()> {
    if !Path::new(RTC_DEVICE).exists() {
        let dev = fs::read_to_string(SYS_RTC)?;
        let (major, minor) = usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
        make_char_device(RTC_DEVICE, major, minor, 0o600)?;
    }
    let unix = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(io::Error::other)?.as_secs();
    let time = rtc_time(unix);
    let rtc = fs::OpenOptions::new().read(true).write(true).open(RTC_DEVICE)?;
    // SAFETY: `time` is a valid struct rtc_time for the call's duration.
    if unsafe { ioctl(rtc.as_raw_fd(), RTC_SET_TIME, time.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// A Unix time as the kernel's struct rtc_time, in UTC: seconds, minutes, hours,
/// day of the month, month from 0, years since 1900, and three fields left 0.
fn rtc_time(unix: u64) -> [c_int; 9] {
    let (days, seconds) = ((unix / 86_400) as i64, (unix % 86_400) as c_int);
    let (year, month, day) = crate::home::civil_date(days);
    [seconds % 60, seconds / 60 % 60, seconds / 3600, day as c_int, month as c_int - 1, year as c_int - 1900, 0, 0, 0]
}

/// Whether a network is saved, so that it is expected to work.
pub fn has_saved_network() -> bool {
    Path::new(SAVED_NETWORK).exists()
}

/// Whether the network works: an address applied and `wlan0` up. `None` while the
/// lease is busy, such as during a DHCP exchange, because the watchdog must not wait.
pub fn working() -> Option<bool> {
    let lease = LEASE.try_lock().ok()?;
    let applied = lease.applied.is_some();
    drop(lease);
    Some(applied && fs::read_to_string(OPERSTATE).is_ok_and(|state| state.trim() == "up"))
}

/// The address on the interface, for the status page.
pub fn address() -> Option<String> {
    lease_state().applied.map(|(address, prefix)| format!("{address}/{prefix}"))
}

/// The startup state, and `wpa_cli status` once Wi-Fi is ready.
pub fn status() -> io::Result<String> {
    let state = fs::read_to_string(STATE_FILE)?;
    let state = state.trim();
    if state != READY {
        return Ok(format!("startup: {state}"));
    }
    let address = lease_state().applied.map_or_else(|| "none".to_string(), |(address, prefix)| format!("{address}/{prefix}"));
    Ok(format!("startup: {state}\naddress: {address}\n{}", wpa_cli(&["status"])?.trim_end()))
}

/// Joins a network and gets an address. The details are saved only after both
/// work, so that a mistyped passphrase does not replace a good one.
pub fn join(credentials: &wifi::Credentials) -> io::Result<String> {
    let state = fs::read_to_string(STATE_FILE)?;
    if state.trim() != READY {
        return Err(io::Error::other(format!("Wi-Fi is not ready: {}", state.trim())));
    }
    let text = match join_network(credentials).and_then(|()| renew_lease()) {
        Ok(text) => text,
        Err(err) => {
            // Also clears the passphrase from `wpa_supplicant`, and stops its retries.
            let _ = wpa_command(&["remove_network", "all"]);
            return Err(err);
        }
    };
    let saved = if DATA_READY.load(Ordering::Acquire) {
        write_private_file(SAVED_NETWORK, &credentials.to_saved()).map_or_else(|err| format!("not saved: {err}"), |()| "saved".to_string())
    } else {
        "not saved: /data is not mounted".to_string()
    };
    Ok(format!("{text}\n{saved}"))
}

/// Scans for the WPA2 personal networks that `join` can use, strongest first.
pub fn scan() -> io::Result<Vec<wifi::Network>> {
    let state = fs::read_to_string(STATE_FILE)?;
    if state.trim() != READY {
        return Err(io::Error::other(format!("Wi-Fi is not ready: {}", state.trim())));
    }
    // Refused with FAIL-BUSY while a scan runs, whose results are just as good.
    let _ = wpa_cli(&["scan"]);
    thread::sleep(SCAN_DELAY);
    Ok(wifi::parse_scan_results(&wpa_cli(&["scan_results"])?))
}

/// Leaves the network and erases its saved details.
pub fn forget() -> io::Result<String> {
    match fs::remove_file(SAVED_NETWORK) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    leave_network()?;
    let mut state = lease_state();
    state.renew_at = None;
    state.applied = None;
    run_ip(&["-4", "addr", "flush", "dev", INTERFACE])?;
    Ok("left the network and erased its saved details".to_string())
}

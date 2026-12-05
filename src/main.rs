//! Userspace entry point for the Samsung Galaxy J2 Prime.
//!
//! Running as PID 1 boots the system. Running as any other PID only prints a
//! read-only device report, so the binary is safe to try under stock Android.

#[cfg(target_os = "linux")]
mod alpine;
// Host builds use only the pure parts.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod audio;
#[cfg(any(target_os = "linux", test))]
mod battery;
#[cfg(any(target_os = "linux", test))]
mod supply;
#[cfg(target_os = "linux")]
mod camera;
#[cfg(any(target_os = "linux", test))]
mod bluetooth;
#[cfg(any(target_os = "linux", test))]
mod identify;
#[cfg(any(target_os = "linux", test))]
// The DHCP server half is for a USB network, not ported yet.
#[allow(dead_code)]
mod dhcp;
#[cfg(any(target_os = "linux", test))]
mod charger;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod devices;
// Copied from amazing-a32-os, which uses more of its drawing helpers.
#[allow(dead_code)]
mod display;
#[cfg(target_os = "linux")]
mod fb;
#[cfg(any(target_os = "linux", test))]
mod files;
#[cfg(any(target_os = "linux", test))]
mod gallery;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod fm;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod gps;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod gpu;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod modem;
#[cfg(any(target_os = "linux", test))]
mod input;
#[cfg(any(target_os = "linux", test))]
mod level;
#[cfg(any(target_os = "linux", test))]
mod mdns;
#[cfg(target_os = "linux")]
mod network;
#[cfg(target_os = "linux")]
mod pid1;
#[cfg(any(target_os = "linux", test))]
mod photo;
mod probe;
#[cfg(any(target_os = "linux", test))]
mod properties;
#[cfg(any(target_os = "linux", test))]
mod home;
#[cfg(any(target_os = "linux", test))]
mod screen;
mod shell;
#[cfg(any(target_os = "linux", test))]
mod sensors;
#[cfg(any(target_os = "linux", test))]
mod sntp;
#[cfg(any(target_os = "linux", test))]
mod storage;
#[cfg(any(target_os = "linux", test))]
mod terminal;
#[cfg(any(target_os = "linux", test))]
// Only the init uses it; host tests build the decisions alone.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod thermal;
#[cfg(any(target_os = "linux", test))]
mod transfer;
#[cfg(any(target_os = "linux", test))]
mod ui;
mod usb;
#[cfg(any(target_os = "linux", test))]
// Only the init uses it; host tests build the decisions alone.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod watchdog;
#[cfg(any(target_os = "linux", test))]
// The server loop is in the init; host tests check the text it serves.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod web;
// The signal level and gratuitous ARP helpers from amazing-a32-os are not used yet.
#[allow(dead_code)]
mod wifi;

fn main() {
    #[cfg(target_os = "linux")]
    if std::process::id() == 1 {
        pid1::run();
    }

    // A debugging tool, run from the init's console with `sh` while the init is
    // not using the camera: which focus motor driver moves the rear lens.
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("lens-test") {
        let named: Vec<String> = std::env::args().skip(2).collect();
        let all = ["DW9714AF", "DW9807AF", "AD5820AF", "LC898212AF"];
        let drivers: Vec<&str> =
            if named.is_empty() { all.to_vec() } else { named.iter().map(String::as_str).collect() };
        match camera::lens_test(&drivers) {
            Ok(text) => print!("{text}"),
            Err(err) => println!("lens test failed: {err}"),
        }
        return;
    }

    print!("{}", probe::report());
}

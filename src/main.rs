//! Userspace entry point for the Samsung Galaxy J2 Prime.
//!
//! Running as PID 1 boots the system. Running as any other PID only prints a
//! read-only device report, so the binary is safe to try under stock Android.

// Copied from amazing-a32-os, which uses more of its drawing helpers.
#[allow(dead_code)]
mod display;
#[cfg(target_os = "linux")]
mod fb;
#[cfg(target_os = "linux")]
mod pid1;
mod probe;
#[cfg(any(target_os = "linux", test))]
mod screen;
mod shell;
#[cfg(any(target_os = "linux", test))]
mod storage;
mod usb;

fn main() {
    #[cfg(target_os = "linux")]
    if std::process::id() == 1 {
        pid1::run();
    }

    print!("{}", probe::report());
}

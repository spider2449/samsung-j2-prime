//! Userspace entry point for the Samsung Galaxy J2 Prime.
//!
//! Running as PID 1 boots the system. Running as any other PID only prints a
//! read-only device report, so the binary is safe to try under stock Android.

#[cfg(target_os = "linux")]
mod pid1;
mod probe;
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

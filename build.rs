//! Embeds the GPU probe when it has been built (tools/gpu-probe, which needs the
//! phone's own libraries in its sysroot). Without it the init builds without GPU
//! drawing.

use std::path::Path;

fn main() {
    const PROBE: &str = "tools/gpu-probe/target/armv7-linux-androideabi/release/gpu-probe";
    println!("cargo::rustc-check-cfg=cfg(gpu_probe)");
    println!("cargo::rerun-if-changed={PROBE}");
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("linux") && Path::new(PROBE).exists() {
        let path = Path::new(PROBE).canonicalize().expect("probe path");
        println!("cargo::rustc-cfg=gpu_probe");
        println!("cargo::rustc-env=GPU_PROBE={}", path.display());
    }
}

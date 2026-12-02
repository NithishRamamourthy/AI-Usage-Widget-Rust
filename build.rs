// Embeds the icon and version information (assets/app.rc) with windres from the
// GNU toolchain. Without windres the exe builds as before, just without an icon.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app-res.o");
    let target = std::env::var("TARGET").unwrap_or_default();
    let candidates: &[&str] = if target.starts_with("x86_64") {
        &["x86_64-w64-mingw32-windres", "windres", "llvm-windres"]
    } else {
        &["windres", "llvm-windres"]
    };
    for tool in candidates {
        let ok = Command::new(tool)
            .args(["--input", "assets/app.rc", "--output-format=coff", "--output"])
            .arg(&out)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            println!("cargo:rustc-link-arg-bins={}", out.display());
            return;
        }
    }
    println!("cargo:warning=windres not found: building without the icon");
}

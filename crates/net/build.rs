//! Fetches libcurl-impersonate and tells the linker about it.

use sha2::{Digest, Sha256};
use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const RELEASES: &str = "https://github.com/lexiforest/curl-impersonate/releases/download";
const VERSION: &str = "2.5.0";
const LIBRARY: &str = "libcurl-impersonate.a";

fn main() -> Result<(), Box<dyn Error>> {
    let target = env::var("TARGET")?;
    let (build, sha256, libraries, frameworks): (_, _, &[&str], &[&str]) = match target.as_str() {
        "x86_64-unknown-linux-gnu" => {
            ("x86_64-linux-gnu", "8bc741efc6f69b3b695f0ae96301ce49e21ff80762de431db0fa75adb93c92be", &[], &[])
        }
        "aarch64-apple-darwin" => (
            "arm64-macos",
            "4ff4df4624f86faa3c50936d097b0ca141c47edeaf2943b095ddd836c6fdb106",
            &["static:-bundle=clang_rt.osx", "c++", "icucore", "iconv", "resolv"],
            &["Security", "CoreFoundation", "CoreServices", "SystemConfiguration"],
        ),
        _ => return Err(format!("Katik builds for x86-64 Linux and Apple silicon, not for {target}.").into()),
    };
    // Outside target/, so that `cargo clean` and new checkouts don't cost another download.
    let folder = cache()?.join(format!("curl-impersonate-{VERSION}-{build}"));
    if !folder.join(LIBRARY).exists() {
        let archive = format!("{RELEASES}/v{VERSION}/libcurl-impersonate-v{VERSION}.{build}.tar.gz");
        download(&archive, sha256, &folder)?;
    }

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", folder.join(LIBRARY).display());
    let linked = if target.contains("linux") {
        // This build contains a whole C++ runtime. The linker would take parts of it for Rust's own, such as those
        // that unwind the stack after a panic. The build for macOS uses the system's runtime.
        let private = PathBuf::from(env::var("OUT_DIR")?);
        let (from, to) = (folder.join(LIBRARY), private.join(LIBRARY));
        run(Command::new("objcopy").args(["--wildcard", "--keep-global-symbol=curl_*"]).args([from, to]))?;
        private
    } else {
        // The library asks for the version of macOS with a function of the compiler's runtime. Rust has a copy, but
        // link-time optimization drops it before the linker sees who needs it.
        let resources = run(Command::new("cc").arg("-print-resource-dir"))?;
        println!("cargo:rustc-link-search=native={}/lib/darwin", resources.trim());
        folder
    };
    println!("cargo:rustc-link-search=native={}", linked.display());
    println!("cargo:rustc-link-lib=static:-bundle=curl-impersonate");
    for library in libraries {
        println!("cargo:rustc-link-lib={library}");
    }
    for framework in frameworks {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    Ok(())
}

fn cache() -> Result<PathBuf, Box<dyn Error>> {
    let base = match env::var_os("XDG_CACHE_HOME") {
        Some(base) => PathBuf::from(base),
        None => PathBuf::from(env::var_os("HOME").ok_or("HOME isn't set.")?).join(".cache"),
    };
    Ok(base.join("katik-build"))
}

/// Puts the library into `folder` in one step, so that builds running at the same time never see half of it.
fn download(archive: &str, sha256: &str, folder: &Path) -> Result<(), Box<dyn Error>> {
    let work = folder.with_extension(std::process::id().to_string());
    fs::create_dir_all(&work)?;
    let file = work.join("archive.tar.gz");
    run(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&file).arg(archive))?;
    let digest: String = Sha256::digest(fs::read(&file)?).iter().map(|byte| format!("{byte:02x}")).collect();
    if digest != sha256 {
        return Err(format!("{archive} has the SHA-256 {digest} instead of {sha256}.").into());
    }
    run(Command::new("tar").arg("-xzf").arg(&file).arg("-C").arg(&work).arg(LIBRARY))?;
    fs::create_dir_all(folder)?;
    fs::rename(work.join(LIBRARY), folder.join(LIBRARY))?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// Returns what the command printed.
fn run(command: &mut Command) -> Result<String, Box<dyn Error>> {
    let done = command.stderr(Stdio::inherit()).output().map_err(|e| format!("{command:?} didn't start: {e}"))?;
    if !done.status.success() {
        return Err(format!("{command:?} failed: {}", done.status).into());
    }
    Ok(String::from_utf8(done.stdout)?)
}

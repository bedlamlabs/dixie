// Build script: compile vendored QuickJS (MIT, see vendor/quickjs/LICENSE)
// into a static library with the system C compiler. No crates, no downloads.
// Also locates OpenSSL/zlib shared libraries for FFI (TLS/inflate).
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let vdir = manifest.join("vendor/quickjs");
    println!("cargo:rerun-if-changed={}", vdir.display());

    let cc = env::var("CC").unwrap_or_else(|_| "cc".into());
    let mut objs = Vec::new();
    for src in ["quickjs.c", "cutils.c", "libregexp.c", "libunicode.c", "dtoa.c"] {
        let obj = out.join(format!("{}.o", src.trim_end_matches(".c")));
        let st = Command::new(&cc)
            .args(["-O2", "-DNDEBUG", "-D_GNU_SOURCE", "-DCONFIG_VERSION=\"2024-01-13\"", "-I"])
            .arg(&vdir)
            .arg("-c")
            .arg(vdir.join(src))
            .arg("-o")
            .arg(&obj)
            .status()
            .unwrap_or_else(|e| panic!("failed to run cc for {src}: {e}"));
        assert!(st.success(), "cc failed for {src}");
        objs.push(obj);
    }
    // FFI shim (real JS_DupValue/JS_FreeValue inline semantics for Rust).
    {
        let obj = out.join("ffi_shim.o");
        let st = Command::new(&cc)
            .args(["-O2", "-DNDEBUG", "-D_GNU_SOURCE", "-I"])
            .arg(&manifest)
            .arg("-c")
            .arg(manifest.join("ffi_shim.c"))
            .arg("-o")
            .arg(&obj)
            .status()
            .expect("failed to run cc for ffi_shim.c");
        assert!(st.success(), "cc failed for ffi_shim.c");
        objs.push(obj);
    }
    let lib = out.join("libdixie_quickjs.a");
    let st = Command::new("ar")
        .arg("rcs")
        .arg(&lib)
        .args(&objs)
        .status()
        .expect("ar failed");
    assert!(st.success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=dixie_quickjs");
    #[cfg(unix)]
    {
        println!("cargo:rustc-link-lib=dylib=m");
        println!("cargo:rustc-link-lib=dylib=pthread");
    }

    // OpenSSL (TLS) + zlib (gzip): system libraries via FFI only.
    let mut found_ssl = false;
    for cand in [
        "/opt/homebrew/opt/openssl@3/lib",
        "/usr/local/opt/openssl@3/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib",
        "/usr/local/lib",
    ] {
        if Path::new(cand).join("libssl.dylib").exists()
            || Path::new(cand).join("libssl.so").exists()
            || Path::new(cand).join("libssl.so.3").exists()
        {
            println!("cargo:rustc-link-search=native={cand}");
            found_ssl = true;
            break;
        }
    }
    if found_ssl {
        println!("cargo:rustc-link-lib=dylib=ssl");
        println!("cargo:rustc-link-lib=dylib=crypto");
        println!("cargo:rustc-cfg=has_openssl");
    } else {
        println!("cargo:warning=OpenSSL not found: https is unavailable in this build (has_openssl off)");
    }
    let mut found_z = false;
    for cand in [
        "/usr/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/local/lib",
        "/opt/homebrew/lib",
    ] {
        let has = std::fs::read_dir(cand).map(|rd| rd.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            // Accept the runtime soname (libz.so.1) as well as the -dev
            // symlink: worker images ship runtime libs, not headers.
            n == "libz.dylib" || n == "libz.so" || n.starts_with("libz.so.1") || (n.starts_with("libz.1") && n.ends_with(".dylib"))
        })).unwrap_or(false);
        if has {
            println!("cargo:rustc-link-search=native={cand}");
            found_z = true;
            break;
        }
    }
    if found_z {
        println!("cargo:rustc-link-lib=dylib=z");
        println!("cargo:rustc-cfg=has_zlib");
    } else {
        println!("cargo:warning=zlib not found: gzip responses will be passed through undecoded (has_zlib off)");
    }
}

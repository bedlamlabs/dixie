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
    // Cross-compiling for macOS (e.g. x86_64 on an Apple Silicon runner):
    // plain `cc` builds host-arch objects, which then fail to link.
    let target = env::var("TARGET").unwrap_or_default();
    let apple_arch: Option<&str> = match target.as_str() {
        "x86_64-apple-darwin" => Some("x86_64"),
        "aarch64-apple-darwin" => Some("arm64"),
        _ => None,
    };
    let mut objs = Vec::new();
    for src in ["quickjs.c", "cutils.c", "libregexp.c", "libunicode.c", "dtoa.c"] {
        let obj = out.join(format!("{}.o", src.trim_end_matches(".c")));
        let mut cmd = Command::new(&cc);
        cmd.args(["-O2", "-DNDEBUG", "-D_GNU_SOURCE", "-DCONFIG_VERSION=\"2024-01-13\"", "-I"])
            .arg(&vdir);
        if let Some(arch) = apple_arch { cmd.args(["-arch", arch]); }
        let st = cmd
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
        let mut cmd = Command::new(&cc);
        cmd.args(["-O2", "-DNDEBUG", "-D_GNU_SOURCE", "-I"]).arg(&manifest);
        if let Some(arch) = apple_arch { cmd.args(["-arch", arch]); }
        let st = cmd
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
    // DIXIE_STATIC_LINKS=1 (musl release builds): link the .a archives so the
    // binary is self-contained and runs in slim containers without libssl.
    // Static mode searches for the archives specifically (the musl CI build
    // installs source-built static OpenSSL/zlib under /usr/local/ssl-static).
    let link_kind = if env::var("DIXIE_STATIC_LINKS").ok().as_deref() == Some("1") {
        "static"
    } else {
        "dylib"
    };
    let static_mode = link_kind == "static";
    let mut found_ssl = false;
    let ssl_static_env = env::var("DIXIE_SSL_STATIC_DIR").ok();
    let mut ssl_candidates: Vec<String> = Vec::new();
    if let Some(dir) = &ssl_static_env { ssl_candidates.push(dir.clone()); }
    ssl_candidates.extend(["/usr/local/ssl-static/lib", "/opt/homebrew/opt/openssl@3/lib", "/usr/local/opt/openssl@3/lib", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/usr/lib", "/usr/local/lib"].iter().map(|s| s.to_string()));
    for cand in &ssl_candidates {
        let has = if static_mode {
            Path::new(cand).join("libssl.a").exists()
        } else {
            Path::new(cand).join("libssl.dylib").exists()
                || Path::new(cand).join("libssl.so").exists()
                || Path::new(cand).join("libssl.so.3").exists()
        };
        if has {
            println!("cargo:rustc-link-search=native={cand}");
            found_ssl = true;
            break;
        }
    }
    if found_ssl {
        println!("cargo:rustc-link-lib={link_kind}=ssl");
        println!("cargo:rustc-link-lib={link_kind}=crypto");
        println!("cargo:rustc-cfg=has_openssl");
    } else {
        println!("cargo:warning=OpenSSL not found: https is unavailable in this build (has_openssl off)");
    }
    // zlib: static .a in static mode; if none exists (macOS system zlib has
    // only the .tbd stub), fall back to the dynamic system zlib — an OS
    // library reference is fine for a self-contained binary on macOS.
    let mut z_candidates: Vec<String> = Vec::new();
    if let Some(dir) = &ssl_static_env { z_candidates.push(dir.clone()); }
    z_candidates.extend(["/usr/local/ssl-static/lib", "/usr/lib", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/usr/local/lib", "/opt/homebrew/lib"].iter().map(|s| s.to_string()));
    let mut found_z = false;
    let mut z_kind = link_kind;
    if static_mode {
        for cand in &z_candidates {
            if Path::new(cand).join("libz.a").exists() {
                println!("cargo:rustc-link-search=native={cand}");
                found_z = true;
                break;
            }
        }
    }
    if !found_z {
        for cand in &z_candidates {
            let has = std::fs::read_dir(cand).map(|rd| rd.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n == "libz.dylib" || n == "libz.so" || n.starts_with("libz.so.1") || n == "libz.tbd" || (n.starts_with("libz.1") && n.ends_with(".dylib")) || (n.starts_with("libz.") && n.ends_with(".tbd"))
            })).unwrap_or(false);
            if has {
                println!("cargo:rustc-link-search=native={cand}");
                found_z = true;
                z_kind = "dylib";
                break;
            }
        }
    }
    if found_z {
        println!("cargo:rustc-link-lib={z_kind}=z");
        println!("cargo:rustc-cfg=has_zlib");
    } else {
        println!("cargo:warning=zlib not found: gzip responses will be passed through undecoded (has_zlib off)");
    }
}

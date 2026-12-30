use std::env;
use std::process::Command;

fn ruby_config(ruby: &str, key: &str) -> String {
    let out = Command::new(ruby)
        .args([
            "-rrbconfig",
            "-e",
            &format!("print RbConfig::CONFIG[{key:?}].to_s"),
        ])
        .output()
        .expect("failed to execute ruby for RbConfig query");
    assert!(
        out.status.success(),
        "ruby RbConfig query failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("non-UTF-8 RbConfig output")
}

fn main() {
    println!("cargo:rerun-if-changed=csrc/ruby_shim.c");
    println!("cargo:rerun-if-env-changed=RUBY");
    println!("cargo:rerun-if-env-changed=RUBY_HDR_DIR");
    println!("cargo:rerun-if-env-changed=RUBY_ARCH_HDR_DIR");

    let (hdr_dir, arch_hdr_dir) = match (env::var("RUBY_HDR_DIR"), env::var("RUBY_ARCH_HDR_DIR")) {
        (Ok(h), Ok(a)) if !h.is_empty() && !a.is_empty() => (h, a),
        _ => {
            let ruby = env::var("RUBY").unwrap_or_else(|_| "ruby".to_string());
            (
                ruby_config(&ruby, "rubyhdrdir"),
                ruby_config(&ruby, "rubyarchhdrdir"),
            )
        }
    };

    let mut build = cc::Build::new();
    build
        .file("csrc/ruby_shim.c")
        .include(&hdr_dir)
        .include(&arch_hdr_dir)
        .opt_level(3)
        .flag_if_supported("-mno-outline")
        .warnings(false);
    build.compile("ruby_shim");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-undefined,dynamic_lookup");
    }
}

//! Link flags for mirad.

fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    // Packed relative relocations (DT_RELR, glibc >= 2.36). mirad has ~59k
    // of them (wasmtime and cranelift tables); as RELA entries their 1.4 MB
    // table is read on every exec, which made `mirad hook`, run on every
    // Claude Code tool call, spend most of its time in the dynamic loader.
    // The release binary already needs a far newer glibc (and OpenSSL 3).
    if os == "linux" && env == "gnu" {
        println!("cargo:rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    }
}

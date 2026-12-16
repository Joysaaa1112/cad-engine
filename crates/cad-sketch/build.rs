fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // `slvs` compiles bundled `mimalloc` (`os.c`) which references
        // `OpenProcessToken` / `AdjustTokenPrivileges` / `LookupPrivilegeValueA`.
        println!("cargo:rustc-link-lib=advapi32");
    }
}

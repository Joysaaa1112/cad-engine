use std::env;
use std::path::{Path, PathBuf};

fn resolve_occt_paths() -> (PathBuf, PathBuf) {
    let prefix = env::var_os("OCCT_PREFIX").map(PathBuf::from);
    let dir = env::var_os("OCCT_DIR").map(PathBuf::from);

    let mut candidates = Vec::new();
    if let Some(p) = prefix {
        candidates.push(p);
    }
    if let Some(d) = dir {
        for ancestor in d.ancestors().take(4) {
            candidates.push(ancestor.to_path_buf());
        }
    }

    for root in &candidates {
        let include_occt = root.join("include").join("opencascade");
        let include_plain = root.join("include");
        let lib_dir = root.join("lib");

        let include_dir = if include_occt.join("Standard_Version.hxx").exists() {
            Some(include_occt)
        } else if include_plain.join("Standard_Version.hxx").exists() {
            Some(include_plain)
        } else {
            None
        };

        if let Some(inc) = include_dir {
            if lib_dir.is_dir() {
                return (inc, lib_dir);
            }
        }
    }

    panic!(
        "Could not locate OCCT headers and libraries from OCCT_PREFIX or OCCT_DIR. \
         Dot-source scripts/env.ps1 or set OCCT_PREFIX to the OCCT installation prefix."
    );
}

fn lib_exists(lib_dir: &Path, name: &str) -> bool {
    let windows_lib = lib_dir.join(format!("{name}.lib"));
    let unix_so = lib_dir.join(format!("lib{name}.so"));
    let mac_dylib = lib_dir.join(format!("lib{name}.dylib"));
    let unix_a = lib_dir.join(format!("lib{name}.a"));
    windows_lib.exists() || unix_so.exists() || mac_dylib.exists() || unix_a.exists()
}

fn main() {
    println!("cargo:rerun-if-env-changed=OCCT_PREFIX");
    println!("cargo:rerun-if-env-changed=OCCT_DIR");
    println!("cargo:rerun-if-changed=src/ffi.rs");
    println!("cargo:rerun-if-changed=../../cpp/occt-shim/include/shim_common.hpp");
    println!("cargo:rerun-if-changed=../../cpp/occt-shim/include/shim_brep.hpp");
    println!("cargo:rerun-if-changed=../../cpp/occt-shim/src/shim_brep.cpp");
    println!("cargo:rerun-if-changed=../../cpp/occt-shim/include/shim_ops.hpp");
    println!("cargo:rerun-if-changed=../../cpp/occt-shim/src/shim_ops.cpp");
    println!("cargo:rerun-if-changed=../../cpp/occt-shim/include/shim_topology.hpp");
    println!("cargo:rerun-if-changed=../../cpp/occt-shim/src/shim_topology.cpp");

    let (occt_include, occt_lib) = resolve_occt_paths();

    cxx_build::bridge("src/ffi.rs")
        .file("../../cpp/occt-shim/src/shim_brep.cpp")
        .file("../../cpp/occt-shim/src/shim_ops.cpp")
        .file("../../cpp/occt-shim/src/shim_topology.cpp")
        .include("../../cpp/occt-shim/include")
        .include(&occt_include)
        .flag_if_supported("/std:c++20")
        .flag_if_supported("/EHsc")
        .flag_if_supported("-std=c++20")
        .compile("occt_shim");

    println!("cargo:rustc-link-search=native={}", occt_lib.display());

    let candidate_libs = [
        "TKernel",
        "TKMath",
        "TKG2d",
        "TKG3d",
        "TKGeomBase",
        "TKBRep",
        "TKGeomAlgo",
        "TKTopAlgo",
        "TKPrim",
        "TKBO",
        "TKBool",
        "TKFillet",
        "TKOffset",
        "TKFeat",
        "TKMesh",
        "TKShHealing",
        "TKXSBase",
        "TKDE",
        "TKDESTEP",
        "TKSTEP",
        "TKSTEPBase",
        "TKSTEPAttr",
        "TKSTEP209",
    ];

    let mut linked_any = false;
    for lib in candidate_libs {
        if lib_exists(&occt_lib, lib) {
            println!("cargo:rustc-link-lib=dylib={lib}");
            linked_any = true;
        }
    }

    assert!(
        linked_any,
        "No OCCT libraries found under {}",
        occt_lib.display()
    );
}

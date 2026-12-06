//! Shared by the host and panel build scripts: Cargo is the only version source.

use std::path::Path;

fn resource_path(path: &Path) -> String {
    path.canonicalize()
        .expect("resource path exists")
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
}

pub fn compile(require_manifest: bool) {
    let package = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numbers: Vec<u16> = version
        .split('.')
        .map(|s| s.parse().expect("numeric Windows release version"))
        .collect();
    assert_eq!(
        numbers.len(),
        3,
        "Windows releases require major.minor.patch"
    );
    let text = format!("{version}.0");
    let numeric = format!("{},{},{},0", numbers[0], numbers[1], numbers[2]);
    let mut rc = std::fs::read_to_string(package.join("grandhonor.rc"))
        .unwrap()
        .replace("@VERSION_NUM@", &numeric)
        .replace("@VERSION_STR@", &text);
    let icon_relative = if require_manifest {
        "../../Assets/GrandHonor.ico"
    } else {
        "../Assets/GrandHonor.ico"
    };
    rc = rc.replace(icon_relative, &resource_path(&package.join(icon_relative)));
    if require_manifest {
        let manifest = std::fs::read_to_string(package.join("grandhonor.manifest"))
            .unwrap()
            .replace("@VERSION_STR@", &text);
        let manifest_path = out.join("grandhonor.manifest");
        std::fs::write(&manifest_path, manifest).unwrap();
        rc = rc.replace(
            "\"grandhonor.manifest\"",
            &format!("\"{}\"", resource_path(&manifest_path)),
        );
    }
    let generated = out.join("grandhonor.rc");
    std::fs::write(&generated, rc).unwrap();
    let compiled = embed_resource::compile(generated, embed_resource::NONE);
    if require_manifest {
        compiled
            .manifest_required()
            .expect("GrandHonor resource compilation");
    } else {
        compiled
            .manifest_optional()
            .expect("GrandHonor panel resource compilation");
    }
    println!(
        "cargo:rerun-if-changed={}",
        package
            .join(if require_manifest {
                "../../tools/release/resource.rs"
            } else {
                "../tools/release/resource.rs"
            })
            .display()
    );
}

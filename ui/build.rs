fn main() {
    if std::env::var_os("CARGO_FEATURE_WINUI").is_some() {
        let out = std::env::var_os("OUT_DIR").unwrap();
        println!("cargo:rerun-if-changed=native");
        let status = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                "native/project.ps1",
                "-Output",
            ])
            .arg(&out)
            .status()
            .expect("start WinUI SDK projection");
        assert!(status.success(), "WinUI SDK projection failed");
        cc::Build::new()
            .cpp(true)
            .std("c++20")
            .flag("/EHsc")
            .flag("/bigobj")
            .define(
                "GH_VERSION",
                Some(concat!("L\"", env!("CARGO_PKG_VERSION"), "\"")),
            )
            .flag("/utf-8")
            .flag("/permissive-")
            .include(out)
            .files([
                "native/window.cpp",
                "native/photo.cpp",
                "native/controls.cpp",
                "native/sensors.cpp",
            ])
            .compile("grandhonor_winui");
        for lib in ["windowsapp", "onecoreuap", "dwmapi", "comctl32", "shcore", "d3d11"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
    println!("cargo:rerun-if-changed=grandhonor.rc");
    println!("cargo:rerun-if-changed=../Assets/GrandHonor.ico");
    embed_resource::compile("grandhonor.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("GrandHonor icon resource");
}

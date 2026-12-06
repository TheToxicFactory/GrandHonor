# Experimental video overlay

This crate is retained as an **unshipped experiment**. It is not a default workspace
member, and neither the ZIP nor the installer contains `grandhonor-video.exe`.
The current GrandHonor release does not provide global browser VSR/VFI through it.

The code uses Windows capture/D3D11 and the Intel VPL runtime. A successful compile
does not establish performance, image quality, runtime availability or compatibility
with an arbitrary browser, GPU or driver.

To type-check the experiment explicitly on Windows:

```powershell
cargo check -p grandhonor-video --locked --target x86_64-pc-windows-msvc
```

Before enabling it in a product build, define and validate the capture model,
runtime/model redistribution rights, exact versioned artifacts, memory/resource
lifetime, latency, frame pacing, image quality and supported devices. Optional
browser assets need an identified source and digest; an unversioned local directory
is not a reproducible release input. VPL sessions created during stage initialization
are now owned by a guard until the stage is fully initialized, including failure paths.

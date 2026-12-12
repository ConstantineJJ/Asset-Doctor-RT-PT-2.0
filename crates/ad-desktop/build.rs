fn main() {
    println!("cargo:rerun-if-changed=../../assets/app.ico");
    // ADR-0076 P9.5: 16 MB for the window's (main) thread instead of the
    // linker's 1 MB, a margin for deep UI and scene work.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("../../assets/app.ico")
            .set("ProductName", "Asset Doctor RT-PT 2.0")
            .set(
                "FileDescription",
                "Asset Doctor RT-PT 2.0 — Vulkan foundation",
            )
            .set("OriginalFilename", "AssetDoctorRTPT.exe")
            .compile()
            .expect("Windows icon/version resource compilation failed");
    }
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/application_macos.m");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        cc::Build::new()
            .file("src/application_macos.m")
            .flag("-fobjc-arc")
            .compile("relay_application");
    }
    tauri_build::build()
}

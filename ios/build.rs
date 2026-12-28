//! Compiles the UIKit classes used by the iPadOS shell.

fn main() {
    println!("cargo:rerun-if-changed=src/document_bridge.m");
    println!("cargo:rerun-if-changed=src/drive_bridge.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        cc::Build::new().files(["src/document_bridge.m", "src/drive_bridge.m"]).flag("-fobjc-arc").compile("nocturne_document_bridge");
        println!("cargo:rustc-link-lib=framework=PhotosUI");
        println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
    }
}

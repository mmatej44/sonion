//! Gives the program for Windows its icon, its name and its version.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for file in ["assets/sonion.ico", "assets/sonion.manifest"] {
        println!("cargo::rerun-if-changed={file}");
    }
    winresource::WindowsResource::new()
        .set_icon("assets/sonion.ico")
        .set_manifest_file("assets/sonion.manifest")
        // The task manager and the menu "Open with" call a program by its description.
        .set("FileDescription", "sonion")
        .set("ProductName", "sonion")
        .compile()
        .expect("windres or rc.exe is needed to build for Windows");
}

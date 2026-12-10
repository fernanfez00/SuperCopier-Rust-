//! Incrusta el icono del ejecutable en Windows (si falla, solo avisa).

fn main() {
    println!("cargo:rerun-if-changed=../Resources/progicon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed();
    }
}

#[cfg(windows)]
fn embed() {
    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "SuperCopier2");
    res.set("FileDescription", "SuperCopier2 (Rust)");
    if std::path::Path::new("../Resources/progicon.ico").exists() {
        res.set_icon("../Resources/progicon.ico");
    }
    if let Err(e) = res.compile() {
        println!("cargo:warning=no se pudo incrustar el icono: {e}");
    }
}

#[cfg(not(windows))]
fn embed() {}

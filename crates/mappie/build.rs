//! Gives `mappie.exe` its icon, and the name Windows shows for it. Other
//! systems get the icon from the window alone.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=art/mappie.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("art/mappie.ico")
        .set("ProductName", "Mappie")
        .set("FileDescription", "Mappie")
        .compile()
        .expect("couldn't put the icon in mappie.exe");
}

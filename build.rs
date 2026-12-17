//! Puts the icon and the program name into the Windows .exe files.
//! On other systems this does nothing.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Rust Monitor");
        res.set("FileDescription", "Rust Monitor - personal system monitor");
        if let Err(e) = res.compile() {
            // A missing resource compiler must not stop the build: the program works without an icon.
            println!("cargo:warning=could not add the icon: {e}");
        }
    }
}

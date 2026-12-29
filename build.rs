fn main() {
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "Kikita WoW Addon Manager")
        .set("FileDescription", "Portable Kikita WoW addon manager")
        .compile()
        .expect("Windows resources");
}

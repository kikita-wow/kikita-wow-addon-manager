mod build_bundled;
mod build_icons;

fn main() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    build_icons::generate(&out);
    build_bundled::generate(&out);
    let config = slint_build::CompilerConfiguration::new()
        .with_edition((1, 19))
        .with_library_paths([("kit".into(), "../ui-kit/ui/kit.slint".into())].into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build_icons.rs");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon(out.join("app.ico").to_str().expect("путь значка"))
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "Kikita WoW")
        .set("FileDescription", "Kikita WoW Addon Manager")
        .compile()
        .expect("Windows resources");
}

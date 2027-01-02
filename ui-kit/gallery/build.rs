fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_edition((1, 19))
        .with_library_paths([("kit".into(), "../ui/kit.slint".into())].into());
    slint_build::compile_with_config("src/gallery.slint", config).expect("Slint UI");
}

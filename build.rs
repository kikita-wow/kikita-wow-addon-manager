fn main() {
    verify_voice();
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "Kikita WoW")
        .set("FileDescription", "Kikita WoW desktop")
        .compile()
        .expect("Windows resources");
}

fn verify_voice() {
    use std::{
        fs,
        path::{Component, Path},
    };
    println!("cargo:rerun-if-changed=vendor/voice");
    let root = Path::new("vendor/voice");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).expect("Voice manifest"))
            .expect("Voice manifest JSON");
    assert_eq!(manifest["format"], 1, "Voice manifest format");
    let files = manifest["files"].as_object().expect("Voice files");
    fn visit(root: &Path, dir: &Path, files: &serde_json::Map<String, serde_json::Value>) -> usize {
        use sha2::{Digest, Sha256};
        let mut count = 0;
        for item in fs::read_dir(dir).expect("Voice directory") {
            let item = item.expect("Voice entry");
            let path = item.path();
            let metadata = fs::symlink_metadata(&path).expect("Voice metadata");
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                assert_eq!(metadata.file_attributes() & 0x400, 0, "Voice reparse point");
            }
            assert!(!metadata.file_type().is_symlink(), "Voice symlink");
            if metadata.is_dir() {
                count += visit(root, &path, files);
                continue;
            }
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            if name == "manifest.json" {
                continue;
            }
            let hash = format!("{:x}", Sha256::digest(fs::read(&path).expect("Voice file")));
            assert_eq!(
                files.get(&name).and_then(|v| v.as_str()),
                Some(hash.as_str()),
                "Voice SHA-256: {name}"
            );
            count += 1;
        }
        count
    }
    for name in files.keys() {
        assert!(
            Path::new(name)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "Voice path"
        );
    }
    assert_eq!(visit(root, root, files), files.len(), "Voice file count");
}

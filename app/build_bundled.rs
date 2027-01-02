//! Сборки аддонов, идущие внутри программы: ZIP из проверенных копий в репозитории.
//! Копии обновляют `tools/sync-voice.mjs` и `tools/sync-bundled.mjs`.

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// `(копия репозитория, папка аддона)`: программа ставит ровно ту версию, с которой она собрана.
const SOURCES: &[(&str, &str)] = &[
    ("../vendor/voice", "KikitaWoWVoiceInput"),
    ("../bundled/advanced-login", "KikitaWoWAdvancedLogin"),
];

fn add(zip: &mut ZipWriter<Cursor<Vec<u8>>>, dir: &Path, name: &str) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("папка аддона")
        .map(|e| e.expect("файл аддона").path())
        .collect();
    entries.sort();
    for path in entries {
        let inner = format!("{name}/{}", path.file_name().unwrap().to_string_lossy());
        if path.is_dir() {
            add(zip, &path, &inner);
        } else {
            file(zip, &path, &inner);
        }
    }
}

fn file(zip: &mut ZipWriter<Cursor<Vec<u8>>>, path: &Path, name: &str) {
    zip.start_file(name, SimpleFileOptions::default())
        .expect("ZIP");
    zip.write_all(&fs::read(path).expect("файл аддона"))
        .expect("ZIP");
}

pub fn generate(out: &Path) {
    let mut list = String::from("pub const BUNDLED: &[(&str, &str, &[u8])] = &[\n");
    for (repo, folder) in SOURCES {
        let source = Path::new(repo).join("addon").join(folder);
        println!("cargo:rerun-if-changed={}", source.display());
        let toc = fs::read_to_string(source.join(format!("{folder}.toc"))).expect("TOC аддона");
        let version = toc
            .lines()
            .find_map(|l| l.strip_prefix("## Version:"))
            .expect("версия в TOC")
            .trim();
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        add(&mut zip, &source, folder);
        file(
            &mut zip,
            &Path::new(repo).join("LICENSE"),
            &format!("{folder}/LICENSE"),
        );
        let data = zip.finish().expect("ZIP").into_inner();
        fs::write(out.join(format!("{folder}.zip")), data).expect("ZIP");
        list.push_str(&format!(
            "    (\"{folder}\", \"{version}\", include_bytes!(\"{folder}.zip\")),\n"
        ));
    }
    list.push_str("];\n");
    fs::write(out.join("bundled.rs"), list).expect("bundled.rs");
}

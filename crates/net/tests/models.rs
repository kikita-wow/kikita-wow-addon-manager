mod common;

use std::{
    io::{Cursor, Write},
    sync::Arc,
    time::Duration,
};

use common::*;
use kikita_net::{
    Cancel, Error,
    http::{Client, Config},
    models::{Archive, Catalog, Model, ModelFile, install},
};
use serde_json::json;

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn model(url: &str, archive: &[u8], version: u32, content: &[u8]) -> Model {
    Model {
        id: "set".into(),
        version,
        languages: vec!["es".into()],
        min_engine: 10,
        archive: Some(source(url, archive)),
        files: vec![ModelFile {
            name: "a.bin".into(),
            size: content.len() as u64,
            sha256: sha(content),
            gzip: None,
        }],
    }
}

fn source(url: &str, data: &[u8]) -> Archive {
    Archive {
        size: data.len() as u64,
        sha256: sha(data),
        sources: vec![url.into()],
    }
}

fn gz(data: &[u8]) -> Vec<u8> {
    let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    writer.write_all(data).unwrap();
    writer.finish().unwrap()
}

/// Набор из двух отдельных файлов `.gz`; в описании — ожидаемое содержимое.
fn gzip_model(url: &str, packed: &[Vec<u8>; 2], content: [&[u8]; 2]) -> Model {
    let mut model = model(url, b"", 1, b"");
    model.archive = None;
    model.files = ["a.bin", "b.bin"]
        .iter()
        .enumerate()
        .map(|(i, name)| ModelFile {
            name: name.to_string(),
            size: content[i].len() as u64,
            sha256: sha(content[i]),
            gzip: Some(source(&format!("{url}/{name}"), &packed[i])),
        })
        .collect();
    model
}

fn serve_two(packed: &[Vec<u8>; 2]) -> Server {
    let packed = packed.clone();
    Server::start(move |s| {
        let data = &packed[usize::from(s.path.ends_with("b.bin"))];
        Reply::file(s, data, "\"m\"")
    })
}

#[test]
fn m01_separate_gzip_files_make_one_set() {
    let (a, b) = (payload(50_000), payload(3000));
    let packed = [gz(&a), gz(&b)];
    let server = serve_two(&packed);
    let model = gzip_model(&server.url, &packed, [&a, &b]);
    let folder = Folder::new();
    let mut seen = Vec::new();
    let path = install(&client(), &model, &folder.0, &Cancel::default(), &mut |p| {
        seen.push((p.done, p.total))
    })
    .unwrap();
    assert!(model.intact(&path));
    assert_eq!(names(&path), ["a.bin", "b.bin"]);
    assert_eq!(folder.names(), ["set-1"]);
    let total = model.download_size();
    assert!(seen.iter().all(|(_, t)| *t == Some(total)));
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "{seen:?}");
}

#[test]
fn m02_gzip_bomb_and_wrong_content_are_rejected() {
    let content = payload(3000);
    for bad in [vec![0; 20_000_000], payload(2000)] {
        let packed = [gz(&content), gz(&bad)];
        let server = serve_two(&packed);
        let model = gzip_model(&server.url, &packed, [&content, &content]);
        let folder = Folder::new();
        let result = install(
            &client(),
            &model,
            &folder.0,
            &Cancel::default(),
            &mut |_| {},
        );
        assert!(matches!(result, Err(Error::BadArchive { .. })));
        assert!(folder.names().is_empty());
    }
}

#[test]
fn m05_file_has_exactly_one_source() {
    let both = catalog(&[("a", 1, 10)]).replace(
        "\"name\":\"f\"",
        &format!(
            "\"name\":\"f\",\"gzip\":{{\"size\":1,\"sha256\":\"{}\",\"sources\":[\"https://x\"]}}",
            "a".repeat(64)
        ),
    );
    assert!(both.contains("gzip"));
    assert!(Catalog::parse(&both).is_err());
    let none = catalog(&[("a", 1, 10)]).replace("\"archive\"", "\"other\"");
    assert!(Catalog::parse(&none).is_err());
}

fn serve(archive: &[u8]) -> Server {
    let archive = archive.to_vec();
    Server::start(move |s| Reply::file(s, &archive, "\"m\""))
}

#[test]
fn m01_download_unpack_and_verify() {
    let content = payload(5000);
    let archive = zip(&[("a.bin", &content), ("extra.txt", b"x")]);
    let server = serve(&archive);
    let model = model(&format!("{}/m", server.url), &archive, 2, &content);
    let folder = Folder::new();
    let cancel = Cancel::default();
    let path = install(&client(), &model, &folder.0, &cancel, &mut |_| {}).unwrap();
    assert_eq!(names(&path), ["a.bin"], "лишнее не распаковывается");
    assert_eq!(folder.names(), ["set-2"]);
    assert!(model.intact(&path));
    install(&client(), &model, &folder.0, &cancel, &mut |_| {}).unwrap();
    assert_eq!(server.requests().len(), 1);
    // М4: повреждённый файл замечается и набор качается заново.
    std::fs::write(path.join("a.bin"), b"bad").unwrap();
    assert!(!model.intact(&path));
    install(&client(), &model, &folder.0, &cancel, &mut |_| {}).unwrap();
    assert!(model.intact(&path));
}

#[test]
fn m01_space_is_checked_for_archive_and_unpacked_set() {
    let content = payload(5000);
    let archive = zip(&[("a.bin", &content)]);
    let server = serve(&archive);
    let model = model(&format!("{}/m", server.url), &archive, 1, &content);
    let folder = Folder::new();
    let client = Client::new(Config {
        free_space: Some(Arc::new(|_| Some(100))),
        ..config()
    });
    let result = install(&client, &model, &folder.0, &Cancel::default(), &mut |_| {});
    assert!(matches!(result, Err(Error::NoSpace { .. })));
    assert!(server.requests().is_empty());
}

#[test]
fn m02_failure_leaves_the_previous_set() {
    let content = payload(5000);
    // Архив цел, но внутри не тот файл.
    let archive = zip(&[("a.bin", b"other")]);
    let server = serve(&archive);
    let model = model(&format!("{}/m", server.url), &archive, 2, &content);
    let folder = Folder::new();
    std::fs::create_dir(folder.path("set-1")).unwrap();
    std::fs::write(folder.path("set-1/a.bin"), b"old").unwrap();
    let result = install(
        &client(),
        &model,
        &folder.0,
        &Cancel::default(),
        &mut |_| {},
    );
    assert!(matches!(result, Err(Error::BadArchive { .. })));
    assert_eq!(folder.names(), ["set-1"]);
    assert_eq!(std::fs::read(folder.path("set-1/a.bin")).unwrap(), b"old");
}

#[test]
fn m06_other_language_cancels_the_download() {
    let content = payload(5000);
    let archive = zip(&[("a.bin", &content)]);
    let served = archive.clone();
    let server = Server::start(move |_| {
        let mut reply = Reply::new(200, served.clone());
        reply.stall = Some((10, Duration::from_secs(2)));
        reply
    });
    let model = model(&format!("{}/m", server.url), &archive, 1, &content);
    let folder = Folder::new();
    let cancel = Cancel::default();
    let stop = cancel.clone();
    let result = install(&client(), &model, &folder.0, &cancel, &mut |_| {
        stop.cancel()
    });
    assert_eq!(result, Err(Error::Cancelled));
    assert!(folder.names().is_empty());
}

fn catalog(entries: &[(&str, u32, u32)]) -> String {
    let models: Vec<_> = entries
        .iter()
        .map(|(id, version, engine)| {
            json!({"id": id, "version": version, "languages": ["es"], "min_engine": engine,
                "archive": {"size": 1, "sha256": "a".repeat(64), "sources": ["https://github.com/x"]},
                "files": [{"name": "f", "size": 1, "sha256": "a".repeat(64)}]})
        })
        .collect();
    json!({"format": 1, "models": models}).to_string()
}

#[test]
fn m05_newest_supported_set_and_engine_notice() {
    let catalog = Catalog::parse(&catalog(&[("a", 1, 10), ("b", 2, 10), ("c", 3, 11)])).unwrap();
    let old = catalog.select("es", 10);
    assert_eq!(old.usable.unwrap().id, "b");
    assert_eq!(old.needs_newer_engine.unwrap().id, "c");
    let new = catalog.select("es", 11);
    assert_eq!(new.usable.unwrap().id, "c");
    assert!(new.needs_newer_engine.is_none());
    assert!(catalog.select("es", 9).usable.is_none());
    assert!(catalog.select("xx", 11).usable.is_none());
}

#[test]
fn m05_newer_catalog_format_and_unsafe_names() {
    assert!(matches!(
        Catalog::parse(r#"{"format":2}"#),
        Err(Error::NeedsNewerApp)
    ));
    assert!(Catalog::parse(&catalog(&[("..", 1, 10)])).is_err());
}

#[test]
fn m07_shipped_catalog_offers_size_for_each_language() {
    let catalog = Catalog::parse(include_str!("../data/models.json")).unwrap();
    let policy = kikita_net::models::host_policy();
    for language in ["en", "ru", "uk", "es", "it", "pt", "pl", "cs", "sk"] {
        let model = catalog.select(language, 10).usable.unwrap();
        assert!(model.download_size() > 0);
        let files = model.files.iter().filter_map(|f| f.gzip.as_ref());
        for url in model.archive.iter().chain(files).flat_map(|a| &a.sources) {
            policy.check(url).unwrap();
        }
    }
    policy.check("https://us.aws.cdn.hf.co/x").unwrap();
    assert!(policy.check("https://evilhf.co/x").is_err());
    assert!(
        catalog.models.iter().all(|m| m.id != "be"),
        "непроверенные скрыты"
    );
}

#[test]
fn m02_oversized_file_in_archive_is_not_written_out() {
    // Бомба: в описании 10 байт, в архиве 20 МБ нулей.
    let archive = zip(&[("a.bin", &vec![0; 20_000_000])]);
    let server = serve(&archive);
    let model = model(&format!("{}/m", server.url), &archive, 1, &[0; 10]);
    let folder = Folder::new();
    let result = install(
        &client(),
        &model,
        &folder.0,
        &Cancel::default(),
        &mut |_| {},
    );
    assert!(matches!(result, Err(Error::BadArchive { .. })));
    assert!(folder.names().is_empty());
}

#[test]
fn m05_absurd_sizes_in_catalog_are_rejected() {
    let text = catalog(&[("a", 1, 10)]).replace("\"size\":1", &format!("\"size\":{}", u64::MAX));
    assert!(Catalog::parse(&text).is_err());
}

#[cfg(windows)]
#[test]
fn m02_held_folder_keeps_the_downloaded_archive() {
    use std::os::windows::fs::OpenOptionsExt;

    let content = payload(5000);
    let archive = zip(&[("a.bin", &content)]);
    let server = serve(&archive);
    let model = model(&format!("{}/m", server.url), &archive, 1, &content);
    let folder = Folder::new();
    std::fs::create_dir(folder.path("set-1")).unwrap();
    std::fs::write(folder.path("set-1/a.bin"), b"damaged").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(folder.path("set-1/a.bin"))
        .unwrap();
    let cancel = Cancel::default();
    let result = install(&client(), &model, &folder.0, &cancel, &mut |_| {});
    assert!(
        matches!(result, Err(Error::FileBlocked { .. })),
        "{result:?}"
    );
    drop(held);
    install(&client(), &model, &folder.0, &cancel, &mut |_| {}).unwrap();
    assert_eq!(server.requests().len(), 1, "повтор без загрузки");
    assert_eq!(folder.names(), ["set-1"]);
}

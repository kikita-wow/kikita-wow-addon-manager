//! Каталог моделей речи и загрузка набора в отдельную папку.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};

use crate::{
    Cancel, Error,
    download::{self, insist, valid_sha256, verified},
    http::{Client, HostPolicy},
    progress::Progress,
};

const FORMAT: u32 = 1;

/// Хосты официального репозитория моделей. Сервер раздачи меняется по регионам.
const HOSTS: &[&str] = &["huggingface.co", ".hf.co"];

/// Адреса, разрешённые клиенту, который качает модели.
pub fn host_policy() -> HostPolicy {
    let mut policy = HostPolicy::default();
    policy.hosts.extend(HOSTS.iter().map(|h| h.to_string()));
    policy
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Archive {
    pub size: u64,
    pub sha256: String,
    /// Основной источник первым; только неизменяемые адреса.
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// Файл лежит у источника отдельно и сжат gzip; иначе он внутри архива набора.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gzip: Option<Archive>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    /// Растёт по всему каталогу: «новее» — большее число.
    pub version: u32,
    pub languages: Vec<String>,
    pub min_engine: u32,
    /// ZIP со всем набором; нет, если каждый файл скачивается сам.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<Archive>,
    pub files: Vec<ModelFile>,
}

#[derive(Debug, Deserialize)]
pub struct Catalog {
    format: u32,
    pub models: Vec<Model>,
}

#[derive(Clone, Copy, Debug)]
pub struct Selection<'a> {
    /// Самый новый набор языка, который открывает этот движок.
    pub usable: Option<&'a Model>,
    /// Есть ещё более новый, но ему нужна новая программа.
    pub needs_newer_engine: Option<&'a Model>,
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let invalid = |detail: &str| Error::InvalidCatalog {
            detail: detail.into(),
        };
        let mut value: serde_json::Value =
            serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|e| invalid(&e.to_string()))?;
        if value["format"].as_u64().is_some_and(|f| f > FORMAT.into()) {
            return Err(Error::NeedsNewerApp);
        }
        // Непроверенные наборы описаны не полностью и никому не предлагаются.
        if let Some(models) = value["models"].as_array_mut() {
            models.retain(|m| m["unverified"] != true);
        }
        let catalog: Self = serde_json::from_value(value).map_err(|e| invalid(&e.to_string()))?;
        // Имена идут в пути: только простые.
        let name_ok = |s: &str| {
            !s.is_empty()
                && !s.starts_with('.')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        let mut seen = HashSet::new();
        for m in &catalog.models {
            let ok = name_ok(&m.id)
                && seen.insert((&m.id, m.version))
                && !m.languages.is_empty()
                && !m.files.is_empty()
                && m.files.iter().all(|f| m.archive.is_some() != f.gzip.is_some())
                && m.downloads()
                    .all(|(_, a)| !a.sources.is_empty() && valid_sha256(&a.sha256))
                // Запас на единицу — для проверки лишних байт при распаковке.
                && m.downloads()
                    .map(|(_, a)| a.size)
                    .chain(m.files.iter().map(|f| f.size))
                    .try_fold(0u64, u64::checked_add)
                    .is_some_and(|sum| sum < u64::MAX)
                && m.files
                    .iter()
                    .all(|f| name_ok(&f.name) && valid_sha256(&f.sha256));
            if !ok {
                return Err(invalid(&m.id));
            }
        }
        if catalog.format != FORMAT {
            return Err(invalid("неизвестный формат"));
        }
        Ok(catalog)
    }

    pub fn select(&self, language: &str, engine: u32) -> Selection<'_> {
        let of_language = || {
            self.models
                .iter()
                .filter(|m| m.languages.iter().any(|l| l == language))
        };
        let usable = of_language()
            .filter(|m| m.min_engine <= engine)
            .max_by_key(|m| m.version);
        let needs_newer_engine = of_language()
            .filter(|m| m.min_engine > engine && usable.is_none_or(|u| m.version > u.version))
            .max_by_key(|m| m.version);
        Selection {
            usable,
            needs_newer_engine,
        }
    }
}

impl Model {
    pub fn directory(&self, root: &Path) -> PathBuf {
        root.join(format!("{}-{}", self.id, self.version))
    }

    /// Что скачивать: окончание имени временного файла и источник.
    fn downloads(&self) -> impl Iterator<Item = (String, &Archive)> {
        let files = self
            .files
            .iter()
            .filter_map(|f| Some((format!("{}.gz", f.name), f.gzip.as_ref()?)));
        self.archive
            .iter()
            .map(|a| ("zip".to_string(), a))
            .chain(files)
    }

    pub fn download_size(&self) -> u64 {
        self.downloads().map(|(_, a)| a.size).sum()
    }

    /// Все файлы набора на месте и целы.
    pub fn intact(&self, directory: &Path) -> bool {
        self.files.iter().all(|f| {
            let path = directory.join(&f.name);
            fs::metadata(&path).is_ok_and(|m| m.len() == f.size) && verified(&path, &f.sha256)
        })
    }
}

/// Скачивает и распаковывает набор в свою папку. Прежние наборы не затрагиваются:
/// пробную загрузку движком, переключение и удаление старого делает программа.
pub fn install(
    client: &Client,
    model: &Model,
    root: &Path,
    cancel: &Cancel,
    progress: &mut dyn FnMut(&Progress),
) -> Result<PathBuf, Error> {
    let target = model.directory(root);
    if model.intact(&target) {
        return Ok(target);
    }
    if let Some(free_space) = &client.config.free_space {
        // Скачанное и распакованный набор лежат на диске одновременно.
        let needed = model.files.iter().map(|f| f.size).sum::<u64>() + model.download_size();
        if free_space(root).is_some_and(|free| free < needed) {
            return Err(Error::NoSpace {
                needed: Some(needed),
            });
        }
    }
    let packed = |suffix: &str| root.join(format!("{}-{}.{suffix}", model.id, model.version));
    let total = model.download_size();
    let mut before = 0;
    for (suffix, source) in model.downloads() {
        let request = download::Request {
            sources: source.sources.clone(),
            dest: packed(&suffix),
            sha256: source.sha256.clone(),
            size: Some(source.size),
            max_size: source.size,
        };
        let later = total - before - source.size;
        // Ход показывается по всему набору, а не по каждому файлу заново.
        download::download(client, &request, cancel, &mut |p| {
            let wait = p.speed.filter(|s| *s > 0).map_or(0, |s| later / s);
            progress(&Progress {
                done: before + p.done,
                total: Some(total),
                eta: p.eta.map(|eta| eta + Duration::from_secs(wait)),
                ..*p
            });
        })?;
        before += source.size;
    }
    let staging = root.join(format!("{}-{}.tmp", model.id, model.version));
    let result = unpack(model, &packed, &staging, cancel).and_then(|()| {
        if target.exists() {
            insist(|| fs::remove_dir_all(&target)).map_err(|e| Error::disk(&target, &e))?;
        }
        insist(|| fs::rename(&staging, &target)).map_err(|e| Error::disk(&target, &e))
    });
    // После закрытия программы и занятого файла проверенное пригодится при повторе.
    if !matches!(
        result,
        Err(Error::Suspended | Error::FileBlocked { .. } | Error::Disk { .. })
    ) {
        for (suffix, _) in model.downloads() {
            let _ = fs::remove_file(packed(&suffix));
        }
    }
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result.map(|()| target)
}

/// Берутся только перечисленные файлы, каждый с проверкой размера и суммы.
fn unpack(
    model: &Model,
    packed: &dyn Fn(&str) -> PathBuf,
    into: &Path,
    cancel: &Cancel,
) -> Result<(), Error> {
    let bad = |detail: &str| Error::BadArchive {
        detail: detail.into(),
    };
    if into.exists() {
        fs::remove_dir_all(into).map_err(|e| Error::disk(into, &e))?;
    }
    fs::create_dir_all(into).map_err(|e| Error::disk(into, &e))?;
    let open = |suffix: &str| {
        let path = packed(suffix);
        File::open(&path).map_err(|e| Error::disk(&path, &e))
    };
    let mut zip = match &model.archive {
        Some(_) => Some(zip::ZipArchive::new(open("zip")?).map_err(|e| bad(&e.to_string()))?),
        None => None,
    };
    for expected in &model.files {
        cancel.check()?;
        let entry: Box<dyn Read + '_> = match &mut zip {
            Some(zip) => Box::new(
                zip.by_name(&expected.name)
                    .map_err(|_| bad(&expected.name))?,
            ),
            None => Box::new(GzDecoder::new(open(&format!("{}.gz", expected.name))?)),
        };
        let path = into.join(&expected.name);
        let mut out = File::create(&path).map_err(|e| Error::disk(&path, &e))?;
        let written = std::io::copy(&mut entry.take(expected.size + 1), &mut out).map_err(|e| {
            match e.kind() {
                // Испорчены сами сжатые данные.
                ErrorKind::InvalidData
                | ErrorKind::InvalidInput
                | ErrorKind::UnexpectedEof
                | ErrorKind::Other => bad(&e.to_string()),
                _ => Error::disk(&path, &e),
            }
        })?;
        out.sync_all().map_err(|e| Error::disk(&path, &e))?;
        drop(out);
        if written != expected.size || !verified(&path, &expected.sha256) {
            return Err(bad(&expected.name));
        }
    }
    Ok(())
}

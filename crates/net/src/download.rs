//! Загрузка файла: повторы, докачка, запасные источники, проверка SHA-256.
//!
//! Рядом с целевым файлом живут `*.kkpart` (данные) и `*.kkmeta` (откуда и что качали).
//! Целевой файл появляется только после проверки.

use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    BadResponse, Cancel, Error,
    http::{Client, Event, Head, unix_now},
    progress::{Phase, Progress, Tracker},
};

const PART: &str = "kkpart";
const META: &str = "kkmeta";
const BUSY_TRIES: u32 = 5;
const BUSY_PAUSE: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
pub struct Request {
    /// Основной источник первым; содержимое у всех одно.
    pub sources: Vec<String>,
    pub dest: PathBuf,
    /// 64 шестнадцатеричных знака.
    pub sha256: String,
    pub size: Option<u64>,
    pub max_size: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Meta {
    url: String,
    sha256: String,
    /// Сильный ETag или Last-Modified для If-Range.
    validator: Option<String>,
    total: Option<u64>,
}

struct Report<'a> {
    tracker: Tracker,
    started: Instant,
    sink: &'a mut dyn FnMut(&Progress),
}

impl Report<'_> {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn emit(&mut self) {
        if let Some(progress) = self.tracker.poll(self.now()) {
            (self.sink)(&progress);
        }
    }

    fn phase(&mut self, phase: Phase) {
        self.tracker.set_phase(phase);
        self.emit();
    }
}

/// Загрузки этого процесса. Блокировка самого файла защищает от второй копии программы,
/// но не от потока, открывшего файл за миг до его переименования в готовый.
static ACTIVE: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

struct Claim<'a>(&'a Path);

impl<'a> Claim<'a> {
    fn new(dest: &'a Path) -> Result<Self, Error> {
        let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if active.insert(dest.into()) {
            Ok(Self(dest))
        } else {
            Err(Error::Busy { path: dest.into() })
        }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(self.0);
    }
}

struct Part {
    path: PathBuf,
    meta_path: PathBuf,
    file: File,
}

impl Part {
    fn open(request: &Request) -> Result<Self, Error> {
        let name = request
            .dest
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::Disk {
                path: request.dest.clone(),
                kind: std::io::ErrorKind::InvalidInput,
            })?;
        let stem = format!("{name}.{}", &request.sha256[..16]);
        let path = request.dest.with_file_name(format!("{stem}.{PART}"));
        let meta_path = request.dest.with_file_name(format!("{stem}.{META}"));
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| Error::disk(dir, &e))?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| Error::disk(&path, &e))?;
        match file.try_lock() {
            Ok(()) => Ok(Self {
                path,
                meta_path,
                file,
            }),
            Err(TryLockError::WouldBlock) => Err(Error::Busy { path }),
            Err(TryLockError::Error(e)) => Err(Error::disk(&path, &e)),
        }
    }

    fn len(&self) -> Result<u64, Error> {
        self.file
            .metadata()
            .map(|m| m.len())
            .map_err(|e| Error::disk(&self.path, &e))
    }

    fn meta(&self) -> Meta {
        fs::read(&self.meta_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_meta(&self, meta: &Meta) -> Result<(), Error> {
        let bytes = serde_json::to_vec(meta).map_err(|_| Error::Disk {
            path: self.meta_path.clone(),
            kind: std::io::ErrorKind::InvalidData,
        })?;
        fs::write(&self.meta_path, bytes).map_err(|e| Error::disk(&self.meta_path, &e))
    }

    fn truncate(&mut self, len: u64) -> Result<(), Error> {
        self.file
            .set_len(len)
            .and_then(|()| self.file.seek(SeekFrom::Start(len)).map(drop))
            .map_err(|e| Error::disk(&self.path, &e))
    }

    fn reset(&mut self) -> Result<(), Error> {
        let _ = fs::remove_file(&self.meta_path);
        self.truncate(0)
    }

    /// Сколько байт от этого источника уже лежит на диске.
    fn held(&self, request: &Request, url: &str) -> u64 {
        let meta = self.meta();
        if meta.url == url && meta.sha256.eq_ignore_ascii_case(&request.sha256) {
            self.len().unwrap_or(0)
        } else {
            0
        }
    }

    /// Блокировка снимается последней, чтобы не удалить чужую новую загрузку.
    fn discard(self) {
        let _ = fs::remove_file(&self.meta_path);
        let _ = fs::remove_file(&self.path);
    }
}

/// Несколько коротких попыток: файл могли ненадолго занять (антивирус).
pub(crate) fn insist<T>(mut action: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 1..BUSY_TRIES {
        if let Ok(value) = action() {
            return Ok(value);
        }
        thread::sleep(BUSY_PAUSE);
    }
    action()
}

/// SHA-256 всего содержимого.
pub(crate) fn digest(file: &mut impl Read, cancel: &Cancel, path: &Path) -> Result<String, Error> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        cancel.check()?;
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hash.update(&buffer[..n]),
            Err(e) => return Err(Error::disk(path, &e)),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Есть ли по этому пути файл с такой суммой.
pub fn verified(path: &Path, sha256: &str) -> bool {
    File::open(path)
        .ok()
        .and_then(|mut f| digest(&mut f, &Cancel::default(), path).ok())
        .is_some_and(|d| d.eq_ignore_ascii_case(sha256))
}

pub(crate) fn valid_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `bytes 100-199/200` → (100, Some(200)).
fn content_range(text: &str) -> Option<(u64, Option<u64>)> {
    let (range, total) = text.trim().strip_prefix("bytes ")?.split_once('/')?;
    let start = range.split_once('-')?.0.parse().ok()?;
    Some((start, total.parse().ok()))
}

fn validator(head: &Head) -> Option<String> {
    head.etag
        .clone()
        .filter(|e| e.starts_with('"'))
        .or_else(|| head.last_modified.clone())
}

pub fn download(
    client: &Client,
    request: &Request,
    cancel: &Cancel,
    progress: &mut dyn FnMut(&Progress),
) -> Result<(), Error> {
    if !valid_sha256(&request.sha256) || request.sources.is_empty() {
        return Err(Error::InvalidCatalog {
            detail: "нет источника или SHA-256".into(),
        });
    }
    if request.size.is_some_and(|s| s > request.max_size) {
        return Err(Error::TooLarge {
            limit: request.max_size,
        });
    }
    let _claim = Claim::new(&request.dest)?;
    let mut part = loop {
        if verified(&request.dest, &request.sha256) {
            return Ok(());
        }
        let part = Part::open(request)?;
        // Между открытием и блокировкой другая копия программы могла закончить загрузку:
        // тогда у нас в руках уже готовый файл, и писать в него нельзя.
        if part.path.exists() {
            break part;
        }
    };
    let mut report = Report {
        tracker: Tracker::default(),
        started: Instant::now(),
        sink: progress,
    };
    match sources(client, request, &mut part, cancel, &mut report) {
        Ok(()) => finish(part, &request.dest),
        Err(e) => {
            // Сбои сети скачанное не теряют; отмена и нехватка места — удаляют.
            if matches!(e, Error::Cancelled | Error::NoSpace { .. })
                || part.len().is_ok_and(|n| n == 0)
            {
                part.discard();
            }
            Err(e)
        }
    }
}

fn finish(part: Part, dest: &Path) -> Result<(), Error> {
    part.file
        .sync_all()
        .map_err(|e| Error::disk(&part.path, &e))?;
    // Файл остаётся заблокированным до конца замены. При неудаче готовый `.kkpart`
    // остаётся: следующий запуск только проверит его.
    insist(|| fs::rename(&part.path, dest))
        .map_err(|_| Error::FileBlocked { path: dest.into() })?;
    let _ = fs::remove_file(&part.meta_path);
    Ok(())
}

fn sources(
    client: &Client,
    request: &Request,
    part: &mut Part,
    cancel: &Cancel,
    report: &mut Report<'_>,
) -> Result<(), Error> {
    // Начинаем с источника, от которого остался незаконченный файл.
    let mut order: Vec<&String> = request.sources.iter().collect();
    let saved = part.meta();
    order.sort_by_key(|url| **url != saved.url);

    let mut redownloaded = false;
    let mut last = Error::NotFound;
    for url in order {
        // Попытки подряд без продвижения и все попытки у этого источника.
        let mut attempt = 1;
        let mut made = 0;
        let mut mark = part.held(request, url);
        loop {
            cancel.check()?;
            let result = attempt_once(client, request, url, part, cancel, report)
                .and_then(|()| verify(request, part, cancel, report));
            made += 1;
            let error = match result {
                Ok(()) => return Ok(()),
                Err(e) => e,
            };
            match error {
                Error::Cancelled
                | Error::Suspended
                | Error::NoSpace { .. }
                | Error::Disk { .. }
                | Error::FileBlocked { .. } => return Err(error),
                Error::ChecksumMismatch => {
                    part.reset()?;
                    last = error;
                    if redownloaded {
                        break;
                    }
                    redownloaded = true;
                    attempt = 1;
                    mark = 0;
                    continue;
                }
                _ => {}
            }
            // Сравнение с прежним наибольшим объёмом: те же байты заново — не продвижение.
            let held = part.held(request, url);
            if held >= mark.saturating_add(client.config.progress_step) {
                mark = held;
                attempt = 1;
            }
            let retry = error.is_transient()
                && attempt < client.config.attempts
                && made < client.config.max_attempts;
            let asked = match &error {
                Error::Server { retry_after, .. } => retry_after.map(Duration::from_secs),
                _ => None,
            };
            last = error;
            if !retry {
                break;
            }
            let backoff = client.config.retry_delay * 2u32.saturating_pow(attempt - 1);
            attempt += 1;
            report.phase(Phase::Retrying {
                attempt,
                of: client.config.attempts,
            });
            pause(
                asked.unwrap_or(backoff).min(client.config.max_retry_delay),
                cancel,
            )?;
        }
        if last == Error::Offline {
            break;
        }
    }
    Err(last)
}

pub(crate) fn pause(mut left: Duration, cancel: &Cancel) -> Result<(), Error> {
    const STEP: Duration = Duration::from_millis(20);
    while !left.is_zero() {
        cancel.check()?;
        let step = left.min(STEP);
        thread::sleep(step);
        left -= step;
    }
    cancel.check()
}

/// Один запрос. Успех означает, что в `.kkpart` лежит тело целиком.
fn attempt_once(
    client: &Client,
    request: &Request,
    url: &str,
    part: &mut Part,
    cancel: &Cancel,
    report: &mut Report<'_>,
) -> Result<(), Error> {
    let meta = part.meta();
    let mut have = part.len()?;
    let same = meta.url == url && meta.sha256.eq_ignore_ascii_case(&request.sha256);
    let total = request.size.or(meta.total.filter(|_| same));
    if same && have > 0 && Some(have) == total {
        report.tracker.restart(report.now(), have, total);
        return Ok(());
    }
    let mut headers = Vec::new();
    match meta.validator.as_ref().filter(|_| same && have > 0) {
        Some(validator) => {
            headers.push(("Range", format!("bytes={have}-")));
            headers.push(("If-Range", validator.clone()));
        }
        // Старые данные сотрёт только ответ 200: неудачный запасной источник их не губит.
        None => have = 0,
    }
    let resuming = have > 0;

    report.tracker.restart(report.now(), have, total);
    report.phase(Phase::Waiting);
    let call = client.get(url, headers, None)?;
    let head = call.head(cancel, || report.emit())?;
    if head.status == 416 {
        part.reset()?;
        return Err(Error::Connection {
            host: client.config.hosts.check(url)?,
        });
    }
    if let Some(error) = head.error(unix_now()) {
        return Err(error);
    }
    let total = match head.status {
        206 if resuming => {
            let range = head.content_range.as_deref().and_then(content_range);
            // Сравнивается та же отметка, что послана в If-Range; её может и не быть.
            let changed = meta.validator.as_ref().is_some_and(|old| {
                let new = if old.starts_with('"') {
                    &head.etag
                } else {
                    &head.last_modified
                };
                new.as_ref().is_some_and(|new| new != old)
            });
            match range {
                Some((start, total))
                    if start == have
                        && !changed
                        && (total.is_none() || meta.total.is_none() || total == meta.total) =>
                {
                    total.or(meta.total)
                }
                _ => {
                    // Сервер прислал не продолжение того же файла.
                    part.reset()?;
                    return Err(Error::Connection {
                        host: client.config.hosts.check(url)?,
                    });
                }
            }
        }
        200 => {
            have = 0;
            head.content_length
        }
        _ => return Err(Error::BadResponse(BadResponse::Malformed)),
    };
    let html = head
        .content_type
        .as_deref()
        .is_some_and(|t| t.starts_with("text/html"));
    if html {
        return Err(Error::BadResponse(BadResponse::Portal));
    }
    if let Some(total) = total {
        if total > request.max_size {
            return Err(Error::TooLarge {
                limit: request.max_size,
            });
        }
        if let Some(expected) = request.size
            && total != expected
        {
            return Err(Error::SizeMismatch {
                expected,
                got: total,
            });
        }
    }
    let total = request.size.or(total);
    let validator = if have > 0 {
        meta.validator
    } else {
        // Только теперь ответ годится: страница входа или чужой размер скачанное не губят.
        part.reset()?;
        validator(&head)
    };
    part.save_meta(&Meta {
        url: url.into(),
        sha256: request.sha256.to_ascii_lowercase(),
        validator,
        total,
    })?;
    if let (Some(free_space), Some(total)) = (&client.config.free_space, total) {
        // Остаток загрузки и копия при установке.
        let needed = (total - have.min(total)).saturating_add(total);
        let dir = request.dest.parent().unwrap_or(Path::new("."));
        if free_space(dir).is_some_and(|free| free < needed) {
            return Err(Error::NoSpace {
                needed: Some(needed),
            });
        }
    }

    part.truncate(have)?;
    report.tracker.restart(report.now(), have, total);
    let mut last_data = Instant::now();
    loop {
        match call.body(cancel)? {
            Event::Data(data) => {
                have += data.len() as u64;
                let limit = total.unwrap_or(request.max_size).min(request.max_size);
                if have > limit {
                    part.reset()?;
                    return Err(match total {
                        Some(expected) if expected <= request.max_size => Error::SizeMismatch {
                            expected,
                            got: have,
                        },
                        _ => Error::TooLarge {
                            limit: request.max_size,
                        },
                    });
                }
                part.file
                    .write_all(&data)
                    .map_err(|e| Error::disk(&part.path, &e))?;
                last_data = Instant::now();
                report.tracker.advance(report.now(), have);
            }
            Event::End => break,
            Event::Idle => {
                if last_data.elapsed() >= client.config.stall_notice {
                    report.tracker.set_phase(Phase::Waiting);
                }
            }
        }
        report.emit();
    }
    match total {
        Some(total) if have < total => Err(Error::Connection {
            host: client.config.hosts.check(url)?,
        }),
        _ => Ok(()),
    }
}

fn verify(
    request: &Request,
    part: &mut Part,
    cancel: &Cancel,
    report: &mut Report<'_>,
) -> Result<(), Error> {
    report.phase(Phase::Verifying);
    part.file
        .seek(SeekFrom::Start(0))
        .map_err(|e| Error::disk(&part.path, &e))?;
    let actual = digest(&mut part.file, cancel, &part.path)?;
    if actual.eq_ignore_ascii_case(&request.sha256) {
        Ok(())
    } else {
        Err(Error::ChecksumMismatch)
    }
}

/// Удаляет незаконченные загрузки старше `max_age`; идущие не трогает.
/// Возвращает число удалённых файлов.
pub fn cleanup_stale(dir: &Path, max_age: Duration, now: SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let old = |path: &Path| {
        fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > max_age)
    };
    let mut removed = 0;
    for path in entries.flatten().map(|e| e.path()) {
        let extension = path.extension().and_then(|e| e.to_str());
        let stale = match extension {
            Some(PART) => old(&path) && File::open(&path).is_ok_and(|f| f.try_lock().is_ok()),
            // Описание без данных.
            Some(META) => !path.with_extension(PART).exists() && old(&path),
            _ => false,
        };
        if stale && fs::remove_file(&path).is_ok() {
            removed += 1;
            if extension == Some(PART) && fs::remove_file(path.with_extension(META)).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range_is_parsed_strictly() {
        assert_eq!(content_range("bytes 5-9/10"), Some((5, Some(10))));
        assert_eq!(content_range("bytes 5-9/*"), Some((5, None)));
        assert_eq!(content_range("items 5-9/10"), None);
    }
}

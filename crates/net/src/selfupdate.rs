//! Замена собственного EXE с возвратом прежней версии.
//!
//! Рядом с `app.exe` живут `app.new.exe`, `app.previous.exe`, `app.update.json`.
//! Замену делает помощник — копия прежней, заведомо рабочей программы: ждёт выхода
//! родителя (конец его stdin), одним переименованием ставит новый файл, запускает его
//! и ждёт подтверждения. По пути `app.exe` в любой момент лежит целая программа.
//!
//! Программа обязана первым делом в `main` вызвать [`startup`].

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    Cancel, Error,
    download::{self, digest, insist, verified},
    http::Client,
    progress::Progress,
    versions::{Kind, Text, Verified, number, write_atomic},
};

const PROBE: &str = "--kikita-update-probe";
const APPLY: &str = "--kikita-update-apply";
const TRIAL: &str = "--kikita-update-trial";
/// Столько запусков без подтверждения после сбоя питания, затем возврат.
const MAX_UNCONFIRMED: u32 = 2;
const MAX_PROGRAM: u64 = 512 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(50);
/// Сколько помощник ждёт занятый файл: антивирус может проверять EXE несколько секунд.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// В папку программы нельзя писать.
    ReadOnly,
    /// Обновление уже идёт.
    Busy,
    NoSpace,
    /// Файл занят или удерживается (часто антивирусом).
    FileBlocked {
        path: PathBuf,
    },
    Revoked {
        reason: Text,
    },
    NotNewer,
    /// С этой версии обновиться нельзя: программу скачивают заново.
    TooOld {
        min: String,
    },
    /// Новый файл не запускается; прежняя программа не тронута.
    Broken,
    Download(Error),
    Disk(Error),
}

impl From<Error> for UpdateError {
    fn from(error: Error) -> Self {
        match error {
            Error::NoSpace { .. } => Self::NoSpace,
            Error::FileBlocked { path } => Self::FileBlocked { path },
            Error::Busy { .. } => Self::Busy,
            Error::Disk { .. } => Self::Disk(error),
            other => Self::Download(other),
        }
    }
}

fn disk(path: &Path, error: &io::Error) -> UpdateError {
    Error::disk(path, error).into()
}

/// Повторяет, пока файл занят, но не дольше [`PATIENCE`].
fn patiently<T>(mut action: impl FnMut() -> Result<T, UpdateError>) -> Result<T, UpdateError> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match action() {
            Err(UpdateError::FileBlocked { .. } | UpdateError::Busy)
                if Instant::now() < deadline =>
            {
                thread::sleep(POLL);
            }
            result => return result,
        }
    }
}

/// Проверяет SHA-256 и, пока жив результат, не даёт Windows менять или подменять файл:
/// запускается ровно то, что проверено.
fn sealed(path: &Path, sha256: &str) -> Result<File, UpdateError> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        const FILE_SHARE_READ: u32 = 1;
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
    }
    let mut file = options.open(path).map_err(|e| disk(path, &e))?;
    if digest(&mut file, &Cancel::default(), path)? == sha256 {
        Ok(file)
    } else {
        Err(UpdateError::Broken)
    }
}

/// Платформа этой сборки, как в каталоге.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Новая версия программы из подписанного каталога. Создаётся только [`offer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramRelease {
    version: String,
    url: String,
    size: u64,
    sha256: String,
    notes: Text,
}

impl ProgramRelease {
    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn notes(&self) -> &Text {
        &self.notes
    }
}

/// `Ok(None)` — программы в каталоге нет или уже стоит она.
pub fn offer(
    catalog: &Verified,
    id: &str,
    platform: &str,
    current: &str,
) -> Result<Option<ProgramRelease>, UpdateError> {
    let Some(product) =
        catalog.catalog().products.iter().find(|p| {
            p.kind == Kind::Program && p.id == id && p.platform.as_deref() == Some(platform)
        })
    else {
        return Ok(None);
    };
    let (new, old) = (number(&product.version), number(current));
    if new == old {
        return Ok(None);
    }
    if let Some(reason) = product.revocation(&product.version) {
        return Err(UpdateError::Revoked {
            reason: reason.clone(),
        });
    }
    if old.is_none() || new < old {
        return Err(UpdateError::NotNewer);
    }
    if let Some(min) = &product.min_app
        && number(min) > old
    {
        return Err(UpdateError::TooOld { min: min.clone() });
    }
    Ok(Some(ProgramRelease {
        version: product.version.clone(),
        url: product.url.clone(),
        size: product.size,
        sha256: product.sha256.to_ascii_lowercase(),
        notes: product.notes.clone(),
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Ready,
    Trial,
    Confirmed,
    RolledBack,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Journal {
    phase: Phase,
    version: String,
    sha256: String,
    #[serde(default)]
    unconfirmed: u32,
}

#[derive(Clone, Debug)]
struct Files {
    exe: PathBuf,
}

impl Files {
    fn side(&self, suffix: &str) -> PathBuf {
        let mut name = self.exe.file_stem().unwrap_or_default().to_os_string();
        name.push(suffix);
        if let Some(ext) = self.exe.extension().filter(|_| suffix.ends_with('.')) {
            name.push(ext);
        }
        self.exe.with_file_name(name)
    }

    fn new_exe(&self) -> PathBuf {
        self.side(".new.")
    }

    fn previous(&self) -> PathBuf {
        self.side(".previous.")
    }

    fn journal_path(&self) -> PathBuf {
        self.side(".update.json")
    }

    fn failed_path(&self) -> PathBuf {
        self.side(".update.failed")
    }

    fn journal(&self) -> Option<Journal> {
        let path = self.journal_path();
        let bytes = insist(|| match fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            other => other,
        });
        serde_json::from_slice(&bytes.ok()?).ok()
    }

    /// Новая версия подтверждена. Журнал, который не удалось прочитать, — не подтверждение.
    fn confirmed(&self) -> bool {
        match self.journal() {
            Some(journal) => journal.phase == Phase::Confirmed,
            None => fs::metadata(self.journal_path())
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
        }
    }

    fn write(&self, journal: &Journal) -> Result<(), Error> {
        let bytes = serde_json::to_vec(journal).unwrap_or_default();
        write_atomic(&self.journal_path(), &bytes)
    }

    fn forget(&self) {
        let _ = fs::remove_file(self.journal_path());
    }

    /// Блокировка держится, пока жив файл; после сбоя снимается сама.
    fn lock(&self) -> Result<File, UpdateError> {
        let path = self.side(".update.lock");
        let file = File::create(&path).map_err(|e| writable_error(&path, &e))?;
        file.try_lock().map_err(|_| UpdateError::Busy)?;
        Ok(file)
    }

    /// Копия через временный файл: цель всегда либо прежняя, либо целая новая.
    fn copy(&self, from: &Path, to: &Path) -> Result<(), UpdateError> {
        let temporary = self.side(".copy.tmp");
        let result = fs::copy(from, &temporary)
            .and_then(|_| File::options().write(true).open(&temporary)?.sync_all())
            .and_then(|()| insist(|| fs::rename(&temporary, to)));
        result.map_err(|e| {
            let _ = fs::remove_file(&temporary);
            disk(to, &e)
        })
    }
}

fn writable_error(path: &Path, error: &io::Error) -> UpdateError {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            UpdateError::ReadOnly
        }
        _ => disk(path, error),
    }
}

#[derive(Clone, Debug)]
pub struct Updater {
    files: Files,
    pub probe_timeout: Duration,
    /// Сколько ждать подтверждения новой версии.
    pub confirm_timeout: Duration,
}

impl Updater {
    pub fn new(exe: PathBuf) -> Self {
        Self {
            files: Files { exe },
            probe_timeout: Duration::from_secs(60),
            confirm_timeout: Duration::from_secs(120),
        }
    }

    /// Версия, после которой пришлось вернуть прежнюю: без нажатия игрока не повторять.
    pub fn failed_version(&self) -> Option<String> {
        fs::read_to_string(self.files.failed_path()).ok()
    }

    /// Скачивает рядом, проверяет размер и SHA-256 из подписанного каталога,
    /// пробует запустить и сохраняет копию нынешней программы.
    pub fn prepare(
        &self,
        client: &Client,
        release: &ProgramRelease,
        cancel: &Cancel,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<Staged, UpdateError> {
        let files = &self.files;
        let lock = files.lock()?;
        // Нынешняя версия сама ещё не подтверждена: нельзя затереть копию рабочей.
        if files.journal().is_some_and(|j| j.phase == Phase::Trial) {
            return Err(UpdateError::Busy);
        }
        let probe = files.side(".probe.tmp");
        File::create(&probe).map_err(|e| writable_error(&probe, &e))?;
        let _ = fs::remove_file(&probe);

        let new = files.new_exe();
        let request = download::Request {
            sources: vec![release.url.clone()],
            dest: new.clone(),
            sha256: release.sha256.clone(),
            size: Some(release.size),
            max_size: MAX_PROGRAM,
        };
        download::download(client, &request, cancel, progress)?;
        let staged = (|| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&new, fs::Permissions::from_mode(0o755))
                    .map_err(|e| disk(&new, &e))?;
            }
            self.probe(&new, &release.sha256)?;
            files.copy(&files.exe, &files.previous())?;
            files.write(&Journal {
                phase: Phase::Ready,
                version: release.version.clone(),
                sha256: release.sha256.clone(),
                unconfirmed: 0,
            })?;
            Ok::<_, UpdateError>(())
        })();
        if let Err(e) = staged {
            let _ = fs::remove_file(&new);
            return Err(e);
        }
        Ok(Staged {
            updater: self.clone(),
            lock,
        })
    }

    fn probe(&self, new: &Path, sha256: &str) -> Result<(), UpdateError> {
        let _seal = patiently(|| sealed(new, sha256))?;
        let mut child =
            insist(|| quiet(new).arg(PROBE).spawn()).map_err(|e| match disk(new, &e) {
                blocked @ UpdateError::FileBlocked { .. } => blocked,
                _ => UpdateError::Broken,
            })?;
        let deadline = Instant::now() + self.probe_timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
                _ => {
                    stop(&mut child);
                    return Err(UpdateError::Broken);
                }
            }
        }
    }

    fn helper(&self) -> Result<Handoff, UpdateError> {
        let previous = self.files.previous();
        let mut child = quiet(&previous)
            .arg(APPLY)
            .arg(&self.files.exe)
            .arg(self.confirm_timeout.as_millis().to_string())
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| disk(&previous, &e))?;
        Ok(Handoff {
            _parent_alive: child.stdin.take(),
        })
    }
}

fn quiet(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Всё готово к замене.
pub struct Staged {
    updater: Updater,
    lock: File,
}

impl Staged {
    /// Запускает помощника. После этого программу нужно завершить.
    pub fn restart(self) -> Result<Handoff, UpdateError> {
        drop(self.lock);
        self.updater.helper()
    }
}

/// Держать до выхода из процесса: закрытие сообщает помощнику, что можно заменять.
pub struct Handoff {
    _parent_alive: Option<ChildStdin>,
}

pub enum Startup {
    Normal,
    /// Это был служебный запуск или начат возврат: сразу выйти с этим кодом.
    Exit(i32),
    /// Запущена новая версия: после показа окна вызвать [`Trial::confirm`]. До этого не
    /// переписывать настройки в новом формате: при возврате их прочитает прежняя версия.
    Trial(Trial),
    /// Новая версия не встала или не запустилась, работает прежняя. Сообщается один раз.
    RolledBack {
        version: String,
    },
    /// Возврат нужен, но этот запуск делает его сам: держать `Handoff` и выйти.
    Restarting(Handoff),
}

pub struct Trial {
    files: Files,
    journal: Journal,
    watched: bool,
}

impl Trial {
    pub fn version(&self) -> &str {
        &self.journal.version
    }

    pub fn confirm(mut self) -> Result<(), UpdateError> {
        let _ = fs::remove_file(self.files.failed_path());
        if self.watched {
            self.journal.phase = Phase::Confirmed;
            self.files.write(&self.journal)?;
        } else {
            self.files.forget();
        }
        Ok(())
    }
}

/// `args` — аргументы без имени программы.
pub fn startup(updater: &Updater, args: &[OsString]) -> Startup {
    match args.first().and_then(|a| a.to_str()) {
        Some(PROBE) => return Startup::Exit(0),
        Some(APPLY) => {
            let (Some(exe), Some(wait)) = (args.get(1), args.get(2)) else {
                return Startup::Exit(2);
            };
            let millis = wait.to_str().and_then(|w| w.parse().ok());
            let files = Files { exe: exe.into() };
            let done = apply(&files, Duration::from_millis(millis.unwrap_or(120_000)));
            return Startup::Exit(if done.is_ok() { 0 } else { 1 });
        }
        _ => {}
    }
    let watched = args.iter().any(|a| a == TRIAL);
    let files = updater.files.clone();
    let Some(mut journal) = files.journal() else {
        // Повреждённый журнал не должен мешать следующему обновлению.
        files.forget();
        return Startup::Normal;
    };
    match journal.phase {
        Phase::RolledBack => {
            files.forget();
            Startup::RolledBack {
                version: journal.version,
            }
        }
        // Сбой до замены или после подтверждения: доделывать нечего.
        Phase::Ready | Phase::Confirmed => {
            if files.lock().is_ok() {
                files.forget();
                let _ = fs::remove_file(files.new_exe());
            }
            Startup::Normal
        }
        Phase::Trial if !verified(&files.exe, &journal.sha256) => {
            if files.lock().is_ok() {
                files.forget();
                let _ = fs::remove_file(files.new_exe());
            }
            Startup::Normal
        }
        Phase::Trial => {
            if !watched {
                journal.unconfirmed += 1;
                if journal.unconfirmed > MAX_UNCONFIRMED {
                    // Сбой питания во время пробы, дальше запуски без подтверждения.
                    if files.write(&journal).is_ok()
                        && let Ok(handoff) = updater.helper()
                    {
                        return Startup::Restarting(handoff);
                    }
                } else {
                    let _ = files.write(&journal);
                }
            }
            Startup::Trial(Trial {
                files,
                journal,
                watched,
            })
        }
    }
}

/// Помощник: выполняется из копии прежней программы.
fn apply(files: &Files, wait: Duration) -> Result<(), UpdateError> {
    // Конец ввода — родитель вышел.
    let _ = io::stdin().read_to_end(&mut Vec::new());
    let _lock = patiently(|| files.lock())?;
    let mut journal = files.journal().ok_or(UpdateError::Broken)?;
    match journal.phase {
        Phase::Ready => {}
        Phase::Trial if journal.unconfirmed > MAX_UNCONFIRMED => {
            return roll_back(files, journal);
        }
        _ => return Err(UpdateError::Broken),
    }
    let new = files.new_exe();
    let swapped = patiently(|| sealed(&new, &journal.sha256)).and_then(|seal| {
        drop(seal);
        // Журнал раньше замены: иначе после сбоя проба останется незамеченной.
        journal.phase = Phase::Trial;
        files.write(&journal)?;
        patiently(|| fs::rename(&new, &files.exe).map_err(|e| disk(&files.exe, &e)))
    });
    if let Err(e) = swapped {
        let _ = fs::remove_file(&new);
        return_to_old(files, journal)?;
        return Err(e);
    }
    // Между проверкой и заменой файл могли подменить: запускается проверенный заново.
    let started = patiently(|| sealed(&files.exe, &journal.sha256)).and_then(|_seal| {
        insist(|| quiet(&files.exe).arg(TRIAL).spawn()).map_err(|e| disk(&files.exe, &e))
    });
    let Ok(mut child) = started else {
        return roll_back(files, journal);
    };
    let deadline = Instant::now() + wait;
    loop {
        let exited = !matches!(child.try_wait(), Ok(None));
        // Журнала нет — новую версию подтвердил другой её запуск.
        if files.confirmed() {
            files.forget();
            return Ok(());
        }
        if exited || Instant::now() >= deadline {
            stop(&mut child);
            return roll_back(files, journal);
        }
        thread::sleep(POLL);
    }
}

fn roll_back(files: &Files, journal: Journal) -> Result<(), UpdateError> {
    // При неудаче журнал остаётся, и возврат повторится на следующем запуске.
    patiently(|| files.copy(&files.previous(), &files.exe))?;
    return_to_old(files, journal)
}

/// На месте прежняя программа: отметить неудачу, чтобы не повторять её по кругу, и
/// запустить. Сбой записи отметок запуску не мешает.
fn return_to_old(files: &Files, mut journal: Journal) -> Result<(), UpdateError> {
    let _ = write_atomic(&files.failed_path(), journal.version.as_bytes());
    journal.phase = Phase::RolledBack;
    if files.write(&journal).is_err() {
        files.forget();
    }
    insist(|| quiet(&files.exe).spawn()).map_err(|e| disk(&files.exe, &e))?;
    Ok(())
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Только для журнала.
        write!(f, "{self:?}")
    }
}

impl std::error::Error for UpdateError {}

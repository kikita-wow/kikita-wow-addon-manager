//! Настоящая замена и перезапуск: этот же тестовый EXE, скопированный во временную
//! папку. Версия и поведение — метка, дописанная в конец файла.

mod common;

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, exit},
    thread,
    time::{Duration, Instant},
};

use common::{Folder, Reply, Server};
use kikita_net::{
    Cancel, publish,
    selfupdate::{self, Startup, UpdateError, Updater},
    versions::{self, TrustedKeys},
};
use sha2::{Digest, Sha256};

const MARK: &str = "\nKKTEST:";

fn mark(exe: &Path) -> Option<String> {
    let bytes = fs::read(exe).ok()?;
    let tail = &bytes[bytes.len().saturating_sub(64)..];
    let at = tail
        .windows(MARK.len())
        .rposition(|w| w == MARK.as_bytes())?;
    String::from_utf8(tail[at + MARK.len()..].to_vec()).ok()
}

fn tagged(mark: &str) -> Vec<u8> {
    let mut bytes = fs::read(std::env::current_exe().unwrap()).unwrap();
    bytes.extend_from_slice(format!("{MARK}{mark}").as_bytes());
    bytes
}

fn log(exe: &Path, line: &str) {
    use std::io::Write;
    let path = exe.with_file_name("log.txt");
    let mut file = fs::File::options()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

/// Поведение «программы» во временной папке.
fn app(exe: PathBuf, mark: String) {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let updater = Updater::new(exe.clone());
    if mark == "noprobe" {
        exit(3);
    }
    match selfupdate::startup(&updater, &args) {
        Startup::Exit(code) => exit(code),
        Startup::Trial(trial) => match mark.as_str() {
            "crash" => exit(1),
            "badjournal" => {
                fs::write(exe.with_file_name("Кикита 2.0.update.json"), b"{").unwrap();
                thread::sleep(Duration::from_secs(60));
            }
            "hang" => thread::sleep(Duration::from_secs(60)),
            _ => {
                trial.confirm().unwrap();
                log(&exe, &format!("confirmed {mark}"));
            }
        },
        Startup::RolledBack { version } => log(&exe, &format!("{mark} rolled back {version}")),
        Startup::Normal => log(&exe, &format!("normal {mark}")),
        Startup::Restarting(_handoff) => exit(0),
    }
}

struct Bed {
    dir: Folder,
    exe: PathBuf,
}

impl Bed {
    fn new() -> Self {
        let dir = Folder::new();
        let exe = dir
            .0
            .join(format!("Кикита 2.0{}", std::env::consts::EXE_SUFFIX));
        fs::write(&exe, tagged("v1")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { dir, exe }
    }

    fn side(&self, name: &str) -> PathBuf {
        self.dir
            .0
            .join(name.replace(".exe", std::env::consts::EXE_SUFFIX))
    }

    fn wait_log(&self, line: &str) {
        let deadline = Instant::now() + Duration::from_secs(40);
        let path = self.side("log.txt");
        while !fs::read_to_string(&path).is_ok_and(|t| t.contains(line)) {
            assert!(
                Instant::now() < deadline,
                "нет «{line}»: {:?}",
                fs::read_to_string(&path)
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Bed {
    /// Помощник и «программа» ещё могут держать файлы: ждём их выхода.
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while fs::remove_dir_all(&self.dir.0).is_err() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Готовит обновление на `mark` через настоящий каталог и HTTP.
fn prepare(
    bed: &Bed,
    mark: &str,
    served: Option<Vec<u8>>,
    free: Option<u64>,
) -> Result<selfupdate::Staged, UpdateError> {
    let body = tagged(mark);
    let sha: String = Sha256::digest(&body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let size = body.len();
    let sent = served.unwrap_or(body);
    let server = Server::start(move |_| Reply {
        status: 200,
        body: sent.clone(),
        ..Reply::default()
    });
    let keys = Folder::new();
    let public = publish::keygen(&keys.0.join("k")).unwrap();
    let catalog = format!(
        r#"{{"format":1,"serial":1,"date":1,"products":[{{"kind":"program","id":"m","platform":"p","version":"2.0.0","url":"{}/app","size":{size},"sha256":"{sha}"}}]}}"#,
        server.url
    );
    let bytes = publish::sign(&catalog, &[&keys.0.join("k")]).unwrap();
    let verified =
        versions::verify(&TrustedKeys::parse(&[public]).unwrap().unwrap(), &bytes).unwrap();
    let release = selfupdate::offer(&verified, "m", "p", "1.0.0")?.unwrap();
    let mut config = common::config();
    if let Some(free) = free {
        config.free_space = Some(std::sync::Arc::new(move |_: &Path| Some(free)));
    }
    let mut updater = Updater::new(bed.exe.clone());
    updater.confirm_timeout = Duration::from_secs(5);
    updater.probe_timeout = Duration::from_secs(20);
    updater.prepare(
        &kikita_net::http::Client::new(config),
        &release,
        &Cancel::default(),
        &mut |_| {},
    )
}

fn run(bed: &Bed) {
    assert!(Command::new(&bed.exe).status().unwrap().success());
}

fn updates_and_restarts() {
    let bed = Bed::new();
    let handoff = prepare(&bed, "v2", None, None).unwrap().restart().unwrap();
    drop(handoff);
    bed.wait_log("confirmed v2");
    assert_eq!(mark(&bed.exe).unwrap(), "v2");
    assert_eq!(mark(&bed.side("Кикита 2.0.previous.exe")).unwrap(), "v1");
}

fn broken_new_version_is_rolled_back(kind: &str) {
    let bed = Bed::new();
    drop(prepare(&bed, kind, None, None).unwrap().restart().unwrap());
    bed.wait_log("v1 rolled back 2.0.0");
    assert_eq!(mark(&bed.exe).unwrap(), "v1");
    let failed = Updater::new(bed.exe.clone()).failed_version();
    assert_eq!(failed.as_deref(), Some("2.0.0"));
}

fn failures_keep_the_program() {
    let untouched = |bed: &Bed| {
        assert_eq!(mark(&bed.exe).unwrap(), "v1");
        assert!(!bed.side("Кикита 2.0.new.exe").exists());
        run(bed);
        bed.wait_log("normal v1");
    };
    let error = |bed: &Bed, mark: &str, served, free| prepare(bed, mark, served, free).err();

    let bed = Bed::new();
    assert_eq!(
        error(&bed, "noprobe", None, None),
        Some(UpdateError::Broken)
    );
    untouched(&bed);

    let bed = Bed::new();
    let result = error(&bed, "v2", Some(b"short".to_vec()), None);
    assert!(
        matches!(result, Some(UpdateError::Download(_))),
        "{result:?}"
    );
    untouched(&bed);

    let bed = Bed::new();
    let mut same_size = tagged("v2");
    same_size[100] ^= 1;
    let result = error(&bed, "v2", Some(same_size), None);
    assert!(
        matches!(result, Some(UpdateError::Download(_))),
        "{result:?}"
    );
    untouched(&bed);

    let bed = Bed::new();
    assert_eq!(error(&bed, "v2", None, Some(0)), Some(UpdateError::NoSpace));
    untouched(&bed);

    // Папка только для чтения: пробный файл создать нельзя.
    let bed = Bed::new();
    let probe = bed.side("Кикита 2.0.probe.tmp");
    fs::write(&probe, b"").unwrap();
    let mut permissions = fs::metadata(&probe).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&probe, permissions.clone()).unwrap();
    assert_eq!(error(&bed, "v2", None, None), Some(UpdateError::ReadOnly));
    untouched(&bed);
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&probe, permissions).unwrap();

    let bed = Bed::new();
    let first = prepare(&bed, "v2", None, None).unwrap();
    assert_eq!(error(&bed, "v2", None, None), Some(UpdateError::Busy));
    drop(first);
}

#[cfg(windows)]
fn held_file_is_reported() {
    use std::os::windows::fs::OpenOptionsExt;
    let bed = Bed::new();
    fs::write(bed.side("Кикита 2.0.previous.exe"), b"old").unwrap();
    let held = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(bed.side("Кикита 2.0.previous.exe"))
        .unwrap();
    let result = prepare(&bed, "v2", None, None).err();
    assert!(
        matches!(result, Some(UpdateError::FileBlocked { .. })),
        "{result:?}"
    );
    drop(held);
    assert_eq!(mark(&bed.exe).unwrap(), "v1");
}

#[cfg(not(windows))]
fn held_file_is_reported() {}

/// Антивирус держит EXE пару секунд, а скачанное подменили после проверки.
#[cfg(windows)]
fn helper_waits_and_runs_only_the_verified_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let bed = Bed::new();
    let staged = prepare(&bed, "v2", None, None).unwrap();
    let held = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&bed.exe)
        .unwrap();
    drop(staged.restart().unwrap());
    thread::sleep(Duration::from_secs(2));
    drop(held);
    bed.wait_log("confirmed v2");

    let bed = Bed::new();
    let staged = prepare(&bed, "v2", None, None).unwrap();
    fs::write(bed.side("Кикита 2.0.new.exe"), tagged("evil")).unwrap();
    drop(staged.restart().unwrap());
    bed.wait_log("v1 rolled back 2.0.0");
    assert_eq!(mark(&bed.exe).unwrap(), "v1");
}

#[cfg(not(windows))]
fn helper_waits_and_runs_only_the_verified_file() {}

/// EXE так и не освободился: прежняя программа запускается и знает о неудаче.
#[cfg(windows)]
fn blocked_swap_returns_to_the_old_program() {
    use std::os::windows::fs::OpenOptionsExt;
    let bed = Bed::new();
    let staged = prepare(&bed, "v2", None, None).unwrap();
    let held = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&bed.exe)
        .unwrap();
    drop(staged.restart().unwrap());
    bed.wait_log("v1 rolled back 2.0.0");
    drop(held);
    let failed = Updater::new(bed.exe.clone()).failed_version();
    assert_eq!(failed.as_deref(), Some("2.0.0"));
}

#[cfg(not(windows))]
fn blocked_swap_returns_to_the_old_program() {}

/// Журнал новой версии занят или испорчен: это не подтверждение, возврат всё равно будет.
fn unreadable_journal_is_not_a_confirmation() {
    let bed = Bed::new();
    drop(
        prepare(&bed, "badjournal", None, None)
            .unwrap()
            .restart()
            .unwrap(),
    );
    bed.wait_log("v1 rolled back 2.0.0");
}

/// Неподтверждённая версия не затирает копию рабочей.
fn unconfirmed_version_cannot_update() {
    let bed = Bed::new();
    drop(prepare(&bed, "v2", None, None).unwrap());
    let journal = bed.side("Кикита 2.0.update.json");
    let text = fs::read_to_string(&journal).unwrap();
    fs::write(&journal, text.replace("Ready", "Trial")).unwrap();
    assert_eq!(
        prepare(&bed, "v2", None, None).err(),
        Some(UpdateError::Busy)
    );
}

/// Обрыв питания: состояние на диске после каждого шага, затем обычный запуск.
fn power_loss_at_every_step() {
    // До замены: скачанное, копия и журнал есть, программа прежняя.
    let bed = Bed::new();
    drop(prepare(&bed, "v2", None, None).unwrap());
    run(&bed);
    bed.wait_log("normal v1");
    assert!(
        !bed.side("Кикита 2.0.new.exe").exists() && !bed.side("Кикита 2.0.update.json").exists()
    );

    // Журнал уже «проба», переименование не успело.
    let bed = Bed::new();
    drop(prepare(&bed, "v2", None, None).unwrap());
    let journal = bed.side("Кикита 2.0.update.json");
    let trial = fs::read_to_string(&journal)
        .unwrap()
        .replace("Ready", "Trial");
    fs::write(&journal, &trial).unwrap();
    run(&bed);
    bed.wait_log("normal v1");

    // Заменили, подтвердить не успели: новая подтверждается сама.
    let bed = Bed::new();
    drop(prepare(&bed, "v2", None, None).unwrap());
    fs::rename(bed.side("Кикита 2.0.new.exe"), &bed.exe).unwrap();
    fs::write(bed.side("Кикита 2.0.update.json"), &trial).unwrap();
    run(&bed);
    bed.wait_log("confirmed v2");

    // То же, но новая падает: после двух запусков возвращается прежняя.
    let bed = Bed::new();
    drop(prepare(&bed, "crash", None, None).unwrap());
    fs::rename(bed.side("Кикита 2.0.new.exe"), &bed.exe).unwrap();
    let path = bed.side("Кикита 2.0.update.json");
    let text = fs::read_to_string(&path).unwrap().replace("Ready", "Trial");
    fs::write(&path, text).unwrap();
    for _ in 0..2 {
        assert!(!Command::new(&bed.exe).status().unwrap().success());
    }
    run(&bed);
    bed.wait_log("v1 rolled back 2.0.0");
    assert_eq!(mark(&bed.exe).unwrap(), "v1");

    // Повреждённый журнал не мешает запуску.
    let bed = Bed::new();
    fs::write(bed.side("Кикита 2.0.update.json"), b"{").unwrap();
    run(&bed);
    bed.wait_log("normal v1");
}

fn main() {
    let exe = std::env::current_exe().unwrap();
    if let Some(mark) = mark(&exe) {
        return app(exe, mark);
    }
    let cases: [(&str, fn()); 10] = [
        ("updates_and_restarts", updates_and_restarts),
        ("crashing_version_is_rolled_back", || {
            broken_new_version_is_rolled_back("crash")
        }),
        ("unconfirmed_version_is_rolled_back", || {
            broken_new_version_is_rolled_back("hang")
        }),
        ("failures_keep_the_program", failures_keep_the_program),
        ("held_file_is_reported", held_file_is_reported),
        ("power_loss_at_every_step", power_loss_at_every_step),
        (
            "helper_waits_and_runs_only_the_verified_file",
            helper_waits_and_runs_only_the_verified_file,
        ),
        (
            "blocked_swap_returns_to_the_old_program",
            blocked_swap_returns_to_the_old_program,
        ),
        (
            "unreadable_journal_is_not_a_confirmation",
            unreadable_journal_is_not_a_confirmation,
        ),
        (
            "unconfirmed_version_cannot_update",
            unconfirmed_version_cannot_update,
        ),
    ];
    for (name, case) in cases {
        case();
        println!("test {name} ... ok");
    }
}

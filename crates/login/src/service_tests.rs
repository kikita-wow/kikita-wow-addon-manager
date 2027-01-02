//! Всё на подменах и временных папках; пароли вымышленные. Настоящие хранилище,
//! игра и ввод не используются.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use super::*;
use crate::removal;
use crate::secret::VAULT_PREFIX;

const PASSWORD: &str = "Zq7-fictional-пароль-91";
const FOREIGN: &str = "SomeoneElse/credential";

#[derive(Default)]
struct Memory {
    items: Mutex<BTreeMap<String, Vec<u16>>>,
    fail_save: AtomicBool,
    fail_delete: AtomicBool,
    fail_list: AtomicBool,
}
impl Vault for Memory {
    fn save(&self, target: &str, _: &str, secret: &Secret) -> Res<()> {
        if self.fail_save.load(Ordering::SeqCst) {
            return Err(E::VaultSave);
        }
        lock(&self.items).insert(target.into(), secret.expose().to_vec());
        Ok(())
    }
    fn read(&self, target: &str) -> Res<Secret> {
        let items = lock(&self.items);
        let units = items.get(target).ok_or(E::PasswordNotSaved)?;
        Ok(Secret::from_utf16(units.clone()))
    }
    fn delete(&self, target: &str) -> Res<()> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(E::VaultDelete);
        }
        lock(&self.items).remove(target);
        Ok(())
    }
    // Намеренно отдаёт и чужое: удаление обязано отфильтровать само.
    fn list(&self) -> Res<Vec<String>> {
        if self.fail_list.load(Ordering::SeqCst) {
            return Err(E::VaultRead);
        }
        Ok(lock(&self.items).keys().cloned().collect())
    }
}

#[derive(Default)]
struct Fake {
    launches: AtomicU64,
    logins: AtomicU64,
    other_server: AtomicBool,
    rejects: AtomicBool,
    panic: AtomicBool,
    hold: AtomicBool,
}
impl Backend for Fake {
    fn available(&self) -> bool {
        true
    }
    fn verify_server(&self, _: &Game, _: &CredentialKey) -> Res<()> {
        match self.other_server.load(Ordering::SeqCst) {
            true => Err(E::ServerMismatch),
            false => Ok(()),
        }
    }
    fn launch(&self, _: &Game, _: &Path) -> Res<()> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn login(&self, job: LoginJob<'_>) -> Res<LoginOutcome> {
        assert!(!self.panic.load(Ordering::SeqCst), "synthetic panic");
        while self.hold.load(Ordering::SeqCst) {
            if !(job.allowed)() {
                return Err(E::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let secret = job.read_secret()?;
        assert_eq!(String::from_utf16_lossy(secret.expose()), PASSWORD);
        self.logins.fetch_add(1, Ordering::SeqCst);
        if self.rejects.load(Ordering::SeqCst) {
            return Ok(LoginOutcome::Rejected);
        }
        Ok(LoginOutcome::Submitted)
    }
}

struct Program {
    addon: Mutex<Option<String>>,
}
impl Host for Program {
    fn addon_version(&self, _: &Game) -> Option<String> {
        lock(&self.addon).clone()
    }
}

struct Rig {
    program: Arc<Program>,
    root: PathBuf,
    game: Game,
    vault: Arc<Memory>,
    backend: Arc<Fake>,
    service: Service,
    events: Receiver<Event>,
    /// Debug всех событий.
    log: Mutex<String>,
}
impl Rig {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "kikita-login-service-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        // Как в программе: путь игры хранится полным, без коротких имён Windows.
        fs::create_dir_all(&root).unwrap();
        let root = kikita_game::platform::canonical(&root).unwrap();
        let dir = root.join("game");
        fs::create_dir_all(dir.join("Data")).unwrap();
        fs::write(dir.join("Data/common.MPQ"), b"fixture").unwrap();
        fs::write(dir.join("Wow.exe"), b"synthetic fixture, never executed").unwrap();
        let vault = Arc::new(Memory::default());
        lock(&vault.items).insert(FOREIGN.into(), vec![1]);
        let backend = Arc::new(Fake::default());
        let (tx, events) = channel();
        let program = Arc::new(Program {
            addon: Mutex::new(Some("0.1.1".into())),
        });
        let service = Service::with(
            &root.join("data"),
            vault.clone(),
            backend.clone(),
            program.clone(),
            move |e| {
                let _ = tx.send(e);
            },
        );
        let rig = Self {
            program,
            game: Game {
                dir,
                client: kikita_game::LEGACY_ID.into(),
            },
            root,
            vault,
            backend,
            service,
            events,
            log: Mutex::default(),
        };
        rig.consent(true, 1, 0);
        let agreed = "SET readTOS \"1\"\nSET readEULA \"1\"";
        fs::write(rig.game.dir.join("WTF/Config.wtf"), agreed).unwrap();
        rig
    }
    fn consent(&self, remember: bool, revision: u64, forget: u64) {
        let dir = self.game.dir.join("WTF/Account/TEST/SavedVariables");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("KikitaWoWAdvancedLogin.lua"),
            format!(
                "KikitaWoWAdvancedLoginDB = {{settingsVersion=1,rememberPassword={remember},\
                 autoLogin={remember},revision={revision},forgetRevision={forget}}}"
            ),
        )
        .unwrap();
    }
    fn next(&self) -> Event {
        let event = self.events.recv_timeout(Duration::from_secs(10)).unwrap();
        lock(&self.log).push_str(&format!("{event:?}\n"));
        event
    }
    fn finish(&self) -> Result<Done, E> {
        loop {
            match self.next() {
                Event::Stage(_) => {}
                Event::Done(d) => return Ok(d),
                Event::Error(e) => return Err(e),
            }
        }
    }
    fn run(&self, command: Command) -> Result<Done, E> {
        lock(&self.log).push_str(&format!("{command:?}\n"));
        self.service.send(command);
        self.finish()
    }
    fn save(&self, password: Option<&str>) -> Result<Done, E> {
        self.run(Command::SaveProfile {
            game: self.game.clone(),
            wtf_account: "TEST".into(),
            server: "login.example.org".into(),
            account: "Tester".into(),
            password: password.map(|p| Secret::from_string(p.into())),
        })
    }
    fn launch(&self) -> Result<Done, E> {
        self.run(Command::LaunchAndLogin {
            game: self.game.clone(),
        })
    }
    fn status(&self) -> Status {
        match self.run(Command::Refresh {
            game: self.game.clone(),
        }) {
            Ok(Done::Status(s)) => s,
            other => panic!("{other:?}"),
        }
    }
    fn own_secrets(&self) -> usize {
        lock(&self.vault.items)
            .keys()
            .filter(|k| k.starts_with(VAULT_PREFIX))
            .count()
    }
}
impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn files(dir: &Path, out: &mut Vec<Vec<u8>>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            files(&e.path(), out);
        } else {
            out.push(fs::read(e.path()).unwrap());
        }
    }
}

#[test]
fn password_never_appears_in_debug_errors_or_files() {
    let rig = Rig::new();
    rig.vault.fail_save.store(true, Ordering::SeqCst);
    assert_eq!(rig.save(Some(PASSWORD)).unwrap_err(), E::VaultSave);
    rig.vault.fail_save.store(false, Ordering::SeqCst);
    rig.save(Some(PASSWORD)).unwrap();
    assert!(matches!(
        rig.launch(),
        Ok(Done::Login(LoginOutcome::Submitted))
    ));
    rig.status();
    rig.backend.panic.store(true, Ordering::SeqCst);
    assert_eq!(rig.launch().unwrap_err(), E::Internal);

    let secret = Secret::from_string(PASSWORD.into());
    let mut text = lock(&rig.log).clone() + &format!("{secret:?}");
    text.push_str(&E::VaultSave.to_string());
    assert!(!text.contains(PASSWORD));
    assert!(!text.contains(&format!("{:?}", secret.expose())));
    let mut all = Vec::new();
    files(&rig.root, &mut all);
    let wide: Vec<u8> = secret
        .expose()
        .iter()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    for bytes in all {
        for needle in [PASSWORD.as_bytes(), &wide] {
            assert!(!bytes.windows(needle.len()).any(|w| w == needle));
        }
    }
}

#[test]
fn invalid_password_keeps_the_previous_one() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    assert_eq!(rig.save(Some("bad\n")).unwrap_err(), E::BadPassword);
    rig.status();
    assert_eq!(rig.own_secrets(), 1);
    rig.save(None).unwrap();
}

#[test]
fn launch_without_ready_profile_never_reads_the_password() {
    let rig = Rig::new();
    let without = |reason| {
        assert!(matches!(rig.launch(), Ok(Done::LaunchedWithoutLogin(e)) if e == reason));
    };
    without(E::ProfileMissing);
    rig.save(Some(PASSWORD)).unwrap();
    fs::write(rig.game.dir.join("WTF/Config.wtf"), "SET readTOS \"0\"").unwrap();
    without(E::AgreementsNeeded);
    assert_eq!(rig.backend.launches.load(Ordering::SeqCst), 2);
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 0);
}

#[test]
fn revoked_consent_deletes_the_password_and_retries_after_failure() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    rig.vault.fail_delete.store(true, Ordering::SeqCst);
    rig.consent(false, 2, 1);
    assert_eq!(
        rig.run(Command::Refresh {
            game: rig.game.clone()
        })
        .unwrap_err(),
        E::VaultDelete
    );
    // Даже с прежним файлом настроек старый пароль не разрешён.
    rig.consent(true, 1, 0);
    assert!(matches!(
        rig.launch(),
        Ok(Done::LaunchedWithoutLogin(E::PasswordNotSaved))
    ));
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 0);
    rig.vault.fail_delete.store(false, Ordering::SeqCst);
    assert!(!rig.status().profile.unwrap().password_saved);
    assert_eq!(rig.own_secrets(), 0);
}

/// Неверный пароль уходит на сервер один раз: повторы могут заблокировать аккаунт.
#[test]
fn rejected_password_waits_for_the_player() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    rig.backend.rejects.store(true, Ordering::SeqCst);
    assert!(matches!(
        rig.launch(),
        Ok(Done::Login(LoginOutcome::Rejected))
    ));
    for _ in 0..2 {
        assert!(matches!(
            rig.launch(),
            Ok(Done::LaunchedWithoutLogin(E::PasswordRejected))
        ));
    }
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 1);
    rig.backend.rejects.store(false, Ordering::SeqCst);
    rig.save(Some(PASSWORD)).unwrap();
    assert!(matches!(
        rig.launch(),
        Ok(Done::Login(LoginOutcome::Submitted))
    ));
}

#[test]
fn other_server_still_opens_the_game() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    rig.backend.other_server.store(true, Ordering::SeqCst);
    assert!(matches!(
        rig.launch(),
        Ok(Done::LaunchedWithoutLogin(E::ServerMismatch))
    ));
    assert_eq!(rig.backend.launches.load(Ordering::SeqCst), 1);
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 0);
}

#[test]
fn cancel_and_busy() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    rig.backend.hold.store(true, Ordering::SeqCst);
    rig.service.send(Command::LaunchAndLogin {
        game: rig.game.clone(),
    });
    rig.service.send(Command::Refresh {
        game: rig.game.clone(),
    });
    assert!(matches!(rig.next(), Event::Error(E::Busy)));
    rig.service.send(Command::Cancel);
    assert!(matches!(rig.finish(), Ok(Done::Cancelled)));
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 0);
}

#[test]
fn delete_works_after_the_game_is_gone() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    fs::remove_dir_all(&rig.game.dir).unwrap();
    let delete = || {
        rig.run(Command::DeleteProfile {
            game: rig.game.clone(),
        })
    };
    assert!(matches!(delete(), Ok(Done::ProfileDeleted)));
    assert_eq!(rig.own_secrets(), 0);
    assert_eq!(delete().unwrap_err(), E::ProfileMissing);
}

#[test]
fn legacy_profiles_are_copied_once_and_not_resurrected() {
    let rig = Rig::new();
    let program = rig.root.join("old");
    let old = program.join("KikitaWoWModules/advanced-login-profiles.json");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let text = serde_json::json!({"version":1,"profiles":[{
        "game": rig.game.dir.canonicalize().unwrap(), "wtf_account":"TEST",
        "server":"login.example.org", "account":"Tester", "calibration":null,
        "password_saved":false}]})
    .to_string();
    fs::write(&old, &text).unwrap();
    let migrate = || {
        rig.run(Command::Migrate {
            program_dir: program.clone(),
        })
    };
    assert!(matches!(migrate(), Ok(Done::Migrated(1))));
    assert!(matches!(migrate(), Ok(Done::Migrated(0))));
    assert_eq!(rig.status().profile.unwrap().account, "Tester");
    rig.run(Command::DeleteProfile {
        game: rig.game.clone(),
    })
    .unwrap();
    assert!(matches!(migrate(), Ok(Done::Migrated(0))));
    assert!(rig.status().profile.is_none());
    assert_eq!(fs::read_to_string(&old).unwrap(), text);
}

#[test]
fn removal_is_planned_first_and_touches_only_own_data() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let data = rig.root.join("data");
    let stranger = data.join("login/notes.txt");
    fs::write(&stranger, b"not ours").unwrap();
    let plan = removal::plan(&data, None, rig.vault.as_ref()).unwrap();
    assert_eq!(plan.credentials.len(), 1);
    assert_eq!(plan.files.len(), 2);
    assert_eq!(rig.own_secrets(), 1);
    rig.vault.fail_delete.store(true, Ordering::SeqCst);
    let report = removal::execute(&plan, rig.vault.as_ref());
    assert_eq!(report.files_left, plan.files);
    assert!(plan.files.iter().all(|f| f.is_file()));
    rig.vault.fail_delete.store(false, Ordering::SeqCst);
    assert_eq!(
        removal::execute(&plan, rig.vault.as_ref()),
        Default::default()
    );
    assert_eq!(rig.own_secrets(), 0);
    assert!(plan.files.iter().all(|f| !f.exists()) && stranger.is_file());
    assert!(lock(&rig.vault.items).contains_key(FOREIGN));
}

#[test]
fn unknown_client_and_missing_consent_are_refused() {
    let rig = Rig::new();
    rig.consent(false, 1, 0);
    assert_eq!(rig.save(Some(PASSWORD)).unwrap_err(), E::ConsentMissing);
    let mut game = rig.game.clone();
    game.client = "unknown".into();
    let result = rig.run(Command::LaunchAndLogin { game });
    assert_eq!(result.unwrap_err(), E::UnsupportedClient);
    assert_eq!(rig.own_secrets(), 0);
}

#[test]
fn failed_replacement_keeps_the_previous_password() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    rig.vault.fail_save.store(true, Ordering::SeqCst);
    assert_eq!(rig.save(Some("fictional-new")).unwrap_err(), E::VaultSave);
    assert!(rig.status().profile.unwrap().password_saved);
    // Подмена входа сама сверяет, что прочитан прежний пароль.
    assert!(matches!(
        rig.launch(),
        Ok(Done::Login(LoginOutcome::Submitted))
    ));
}

#[test]
fn profile_exe_that_is_no_longer_the_game_gets_no_password() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let store = Store::new(&rig.root.join("data"));
    let mut profile = store.load(&rig.game.dir).unwrap().unwrap();
    fs::write(rig.game.dir.join("other.exe"), b"another program").unwrap();
    profile.exe = "other.exe".into();
    store.save(&profile).unwrap();
    assert!(matches!(
        rig.launch(),
        Ok(Done::LaunchedWithoutLogin(E::ProfileMismatch))
    ));
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 0);
}

#[test]
fn damaged_data_still_lets_the_game_start_without_login() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let without = |reason| {
        assert!(matches!(rig.launch(), Ok(Done::LaunchedWithoutLogin(e)) if e == reason));
    };
    let consent = "WTF/Account/TEST/SavedVariables/KikitaWoWAdvancedLogin.lua";
    fs::write(rig.game.dir.join(consent), b"broken").unwrap();
    without(E::ConsentUnreadable);
    rig.consent(false, 1, 0);
    rig.consent(true, 0, 0);
    without(E::ConsentStale);
    let store = Store::new(&rig.root.join("data"));
    fs::write(&store.files()[0], b"broken").unwrap();
    without(E::ProfileDamaged);
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 0);
}

#[test]
fn legacy_import_survives_bad_entries_marks_and_exe_case() {
    let rig = Rig::new();
    // На диске имя в другом регистре, чем в таблице клиентов.
    fs::rename(rig.game.dir.join("Wow.exe"), rig.game.dir.join("x.tmp")).unwrap();
    fs::rename(rig.game.dir.join("x.tmp"), rig.game.dir.join("WOW.EXE")).unwrap();
    let program = rig.root.join("old");
    let old = Store::legacy_file(&program);
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let entry = |game: PathBuf, server: &str| {
        serde_json::json!({
            "game": game, "wtf_account":"TEST", "server":server, "account":"Tester",
            "calibration":null, "password_saved":false})
    };
    let bad = entry(rig.root.join("gone"), "bad server");
    let good = entry(rig.game.dir.canonicalize().unwrap(), "login.example.org");
    fs::write(
        &old,
        serde_json::json!({"version":1,"profiles":[bad, good]}).to_string(),
    )
    .unwrap();
    let migrate = || {
        rig.run(Command::Migrate {
            program_dir: program.clone(),
        })
    };
    assert_eq!(migrate().unwrap_err(), E::BadServer);
    assert_eq!(rig.status().profile.unwrap().account, "Tester");
    #[cfg(windows)]
    {
        rig.save(Some(PASSWORD)).unwrap();
        assert!(matches!(
            rig.launch(),
            Ok(Done::Login(LoginOutcome::Submitted))
        ));
    }
    // Повреждённые отметки не мешают удалить профиль и не возвращают его.
    fs::write(rig.root.join("data/login/imported.json"), b"broken").unwrap();
    rig.run(Command::DeleteProfile {
        game: rig.game.clone(),
    })
    .unwrap();
    assert_eq!(migrate().unwrap_err(), E::ProfileUnreadable);
    assert!(rig.status().profile.is_none());
    assert_eq!(rig.own_secrets(), 0);
}

#[test]
fn vault_failure_does_not_hide_the_password_step() {
    use kikita_game::uninstall::Outside;
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let step = removal::Passwords(rig.vault.clone());
    rig.vault.fail_list.store(true, Ordering::SeqCst);
    assert!(!step.found().is_empty() && step.remove().is_err());
    rig.vault.fail_list.store(false, Ordering::SeqCst);
    step.remove().unwrap();
    assert!(step.found().is_empty());
    assert!(lock(&rig.vault.items).contains_key(FOREIGN));
}

/// Вторая игра рядом с первой, со своим сохранённым паролем.
fn second_game(rig: &Rig) -> Game {
    let dir = rig.root.join("game2");
    fs::create_dir_all(dir.join("Data")).unwrap();
    fs::write(dir.join("Data/common.MPQ"), b"fixture").unwrap();
    fs::write(dir.join("Wow.exe"), b"synthetic fixture, never executed").unwrap();
    let saved = dir.join("WTF/Account/TEST/SavedVariables");
    fs::create_dir_all(&saved).unwrap();
    let name = "KikitaWoWAdvancedLogin.lua";
    let own = rig.game.dir.join("WTF/Account/TEST/SavedVariables");
    fs::copy(own.join(name), saved.join(name)).unwrap();
    let game = Game {
        dir,
        client: rig.game.client.clone(),
    };
    rig.run(Command::SaveProfile {
        game: game.clone(),
        wtf_account: "TEST".into(),
        server: "login.example.org".into(),
        account: "Second".into(),
        password: Some(Secret::from_string("fictional-second".into())),
    })
    .unwrap();
    game
}

fn damage(rig: &Rig, game: &Game) -> PathBuf {
    let store = Store::new(&rig.root.join("data"));
    let file = store
        .files()
        .into_iter()
        .find(|f| store.read(f).unwrap().unwrap().game == game.dir.canonicalize().unwrap())
        .unwrap();
    fs::write(&file, b"{broken").unwrap();
    file
}

fn delete(rig: &Rig) -> Result<Done, E> {
    rig.run(Command::DeleteProfile {
        game: rig.game.clone(),
    })
}

#[test]
fn damaged_profile_does_not_hide_the_others() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let other = second_game(&rig);
    damage(&rig, &rig.game);
    let status = rig.status();
    assert!(status.profile.is_none());
    assert_eq!(status.error, Some(E::ProfileDamaged));
    assert_eq!(status.profiles.len(), 2);
    assert!(
        status
            .profiles
            .iter()
            .any(|p| p.profile == Err(E::ProfileDamaged))
    );
    assert!(
        status
            .profiles
            .iter()
            .any(|p| matches!(&p.profile, Ok(i) if i.account == "Second"))
    );
    let status = match rig.run(Command::Refresh { game: other }) {
        Ok(Done::Status(s)) => s,
        x => panic!("{x:?}"),
    };
    assert_eq!(status.profile.unwrap().account, "Second");
    assert_eq!(status.error, None);
    assert_eq!(rig.own_secrets(), 2);
}

/// Файл разбирается, но значения в нём негодные.
#[test]
fn nonsense_in_one_profile_does_not_block_other_games() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let other = second_game(&rig);
    let file = damage(&rig, &rig.game);
    let copy = fs::read(file.with_extension("key")).unwrap();
    for (field, value) in [("client", "unknown"), ("wtf_account", "../x")] {
        let mut json: serde_json::Value = serde_json::from_slice(&copy).unwrap();
        json["profile"][field] = value.into();
        fs::write(&file, json.to_string()).unwrap();
        let status = match rig.run(Command::Refresh {
            game: other.clone(),
        }) {
            Ok(Done::Status(s)) => s,
            x => panic!("{field}: {x:?}"),
        };
        assert_eq!(status.profile.unwrap().account, "Second");
        assert_eq!(rig.status().error, Some(E::ProfileDamaged));
    }
    rig.save(None).unwrap();
    assert!(rig.status().profile.unwrap().password_saved);
}

/// Разрешения одной игры не читаются: вход в другую не пропадает.
#[test]
fn failure_in_one_game_does_not_hide_the_profile_of_another() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let other = second_game(&rig);
    let consent = other
        .dir
        .join("WTF/Account/TEST/SavedVariables/KikitaWoWAdvancedLogin.lua");
    fs::write(&consent, b"{broken").unwrap();
    let status = rig.status();
    assert_eq!(status.profile.unwrap().account, "Tester");
    assert_eq!(status.error, None);
    assert!(
        status
            .profiles
            .iter()
            .any(|p| p.profile == Err(E::ConsentUnreadable))
    );
    // О сбое выбранной игры сообщается по-прежнему.
    let own = rig.run(Command::Refresh { game: other });
    assert_eq!(own.unwrap_err(), E::ConsentUnreadable);
}

#[test]
fn damaged_profile_is_saved_again_and_keeps_its_password() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let file = damage(&rig, &rig.game);
    rig.save(None).unwrap();
    assert_eq!(
        fs::read(file.with_extension("damaged-1")).unwrap(),
        b"{broken"
    );
    assert!(rig.status().profile.unwrap().password_saved);
    assert!(matches!(
        rig.launch(),
        Ok(Done::Login(LoginOutcome::Submitted))
    ));
    // Сбой записи нового пароля не стоит прежнего.
    damage(&rig, &rig.game);
    rig.vault.fail_save.store(true, Ordering::SeqCst);
    assert_eq!(rig.save(Some("fictional-new")).unwrap_err(), E::VaultSave);
    rig.status();
    assert_eq!(rig.own_secrets(), 1);
}

#[test]
fn damaged_profile_with_another_account_or_delete_leaves_no_password() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    damage(&rig, &rig.game);
    let save = |password: Option<&str>| {
        rig.run(Command::SaveProfile {
            game: rig.game.clone(),
            wtf_account: "TEST".into(),
            server: "login.example.org".into(),
            account: "Another".into(),
            password: password.map(|p| Secret::from_string(p.into())),
        })
    };
    assert_eq!(save(None).unwrap_err(), E::PasswordRequired);
    assert_eq!(rig.own_secrets(), 1);
    save(Some(PASSWORD)).unwrap();
    assert_eq!(rig.own_secrets(), 1);
    let file = damage(&rig, &rig.game);
    rig.vault.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(delete(&rig).unwrap_err(), E::VaultDelete);
    rig.vault.fail_delete.store(false, Ordering::SeqCst);
    delete(&rig).unwrap();
    assert_eq!(rig.own_secrets(), 0);
    assert!(!file.exists() && file.with_extension("damaged-1").is_file());
    assert!(rig.status().profiles.is_empty());
    rig.save(Some(PASSWORD)).unwrap();
}

#[test]
fn revocation_reaches_a_damaged_profile() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    damage(&rig, &rig.game);
    rig.consent(false, 2, 1);
    rig.status();
    assert_eq!(rig.own_secrets(), 0);
}

#[test]
fn not_ready_program_launches_without_login() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let without = |reason| {
        assert!(matches!(rig.launch(), Ok(Done::LaunchedWithoutLogin(e)) if e == reason));
    };
    for old in ["0.1.0", "0.0.9", "0.1", "нет"] {
        *lock(&rig.program.addon) = Some(old.into());
        without(E::AddonIncompatible);
    }
    *lock(&rig.program.addon) = None;
    without(E::AddonMissing);
    assert_eq!(rig.backend.launches.load(Ordering::SeqCst), 5);
    assert_eq!(rig.backend.logins.load(Ordering::SeqCst), 0);
}

/// Обновление игрового аддона не должно отключать вход.
#[test]
fn newer_addon_still_logs_in() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    for (n, newer) in ["0.1.2", "0.1.10", "0.2.0-beta", "1.0.0"]
        .iter()
        .enumerate()
    {
        *lock(&rig.program.addon) = Some((*newer).into());
        let done = rig.launch();
        assert!(
            !matches!(done, Ok(Done::LaunchedWithoutLogin(_)) | Err(_)),
            "{newer}"
        );
        assert_eq!(rig.backend.logins.load(Ordering::SeqCst), n as u64 + 1);
    }
}

/// Профиль прежней версии хранит калибровку: она больше не нужна и входу не мешает.
#[test]
fn profile_with_an_old_calibration_still_logs_in() {
    let rig = Rig::new();
    rig.save(Some(PASSWORD)).unwrap();
    let store = Store::new(&rig.root.join("data"));
    let file = &store.files()[0];
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    json["profile"]["calibration"] = serde_json::json!({"version": 1, "regions": [{"x": 1}]});
    fs::write(file, json.to_string()).unwrap();
    assert!(matches!(
        rig.launch(),
        Ok(Done::Login(LoginOutcome::Submitted))
    ));
    rig.save(Some(PASSWORD)).unwrap();
    assert!(!fs::read_to_string(file).unwrap().contains("regions"));
}

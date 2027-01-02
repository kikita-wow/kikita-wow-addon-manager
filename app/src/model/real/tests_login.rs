//! Вход и прежняя папка Voice настоящим ядром: поддельная игра, поддельное
//! хранилище, настоящий диспетчер паролей не вызывается.

use kikita_login::{Command as Ask, ErrorCode, Secret, VAULT_PREFIX, Vault};

use super::super::login::{LoginHost, hints};
use super::super::retire;
use super::*;

#[derive(Default)]
struct FakeVault(Mutex<Vec<String>>);

impl Vault for FakeVault {
    fn save(&self, target: &str, _: &str, _: &Secret) -> Result<(), ErrorCode> {
        self.0.lock().unwrap().push(target.into());
        Ok(())
    }
    fn read(&self, _: &str) -> Result<Secret, ErrorCode> {
        Err(ErrorCode::VaultRead)
    }
    fn delete(&self, target: &str) -> Result<(), ErrorCode> {
        self.0.lock().unwrap().retain(|t| t != target);
        Ok(())
    }
    fn list(&self) -> Result<Vec<String>, ErrorCode> {
        Ok(self.0.lock().unwrap().clone())
    }
}

const OLD: &str = "KikitaWoWVoice";
const NEW: &str = "KikitaWoWVoiceInput";

fn options(w: &World, bundled: Vec<Bundled>, vault: Option<Arc<dyn Vault>>) -> Options {
    Options {
        data: w.data.clone(),
        game: Some(w.game.clone()),
        platform: Arc::new(Fake {
            running: w.running.clone(),
            panics: false,
            game: w.game.clone(),
        }),
        endpoints: Endpoints {
            api: "http://127.0.0.1:1".into(),
            web: "http://127.0.0.1:1".into(),
        },
        http: server::config(),
        browse: || None,
        start: fake_start,
        removal: Roots::default(),
        bundled,
        modules: Vec::new(),
        startup: None,
        wake: None,
        program: ProgramSetup::off(),
        login: LoginSetup {
            vault,
            ..LoginSetup::off()
        },
    }
}

fn open(options: Options) -> Store {
    let mut store = Store::new(Box::new(Real::new(options).unwrap()), &CATALOG, || 0);
    store.open();
    checked(&mut store);
    store
}

fn bundle(folder: &'static str, version: &'static str) -> Bundled {
    Bundled {
        folder,
        version,
        archive: zip_of(folder, version).leak(),
    }
}

fn installed(s: &Store, id: &str) -> bool {
    s.addons.iter().any(|a| a.id == id && a.installed.is_some())
}

#[test]
fn old_voice_folder_moves_to_a_marked_copy() {
    let w = World::new("retire");
    w.put_old(OLD, "0.1.0");
    w.put_old(NEW, "9.0.0");
    let mut s = open(options(&w, vec![bundle(NEW, "9.0.0")], None));
    let voice = s.addons.iter().find(|a| a.id == "voice").unwrap();
    assert_eq!(
        voice.action,
        Action::Repair,
        "две папки загрузились бы разом"
    );
    s.install(&["voice"]).unwrap();
    until(&mut s, "установку", |s| s.busy.is_none());
    assert!(!w.addon(OLD).exists());
    assert_eq!(w.version(NEW).as_deref(), Some("9.0.0"));
    let backups = w.game.join("Interface/.kikita/backups").join(OLD);
    let copy = fs::read_dir(backups)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(copy.join("backup.json").is_file());
    assert!(copy.join(OLD).join("Core.lua").is_file());
    let client = kikita_game::client::by_id(kikita_game::LEGACY_ID).unwrap();
    assert!(retire::old(client, &w.game, "voice").is_empty());
    /* полное удаление забирает и эту копию */
    s.open_removal(Scope::All).unwrap();
    phase(&mut s, Phase::Confirm);
    s.run_removal();
    phase(&mut s, Phase::Done);
    assert!(!w.game.join("Interface/.kikita").exists());
}

#[test]
fn advanced_login_installs_like_any_addon_and_host_sees_it() {
    const FOLDER: &str = "KikitaWoWAdvancedLogin";
    let w = World::new("login-addon");
    let mut s = open(options(&w, vec![bundle(FOLDER, "0.1.1")], None));
    assert!(!s.bulk_ids().contains(&"login"));
    let host = LoginHost {
        platform: Arc::new(System),
        catalog: catalog::parse(catalog::SHIPPED).unwrap(),
    };
    let game = kikita_login::Game {
        dir: w.game.clone(),
        client: kikita_game::LEGACY_ID.into(),
    };
    assert_eq!(kikita_login::Host::addon_version(&host, &game), None);
    s.install(&["login"]).unwrap();
    until(&mut s, "установку", |s| s.busy.is_none());
    assert!(installed(&s, "login"));
    let version = kikita_login::Host::addon_version(&host, &game);
    assert_eq!(version.as_deref(), Some("0.1.1"));
}

#[test]
fn full_removal_takes_profiles_and_passwords_and_names_the_count() {
    let w = World::new("login-wipe");
    let profile = w.data.join("login/0123456789abcdef0123456789abcdef.json");
    let foreign = w.data.join("login/notes.txt");
    put(&profile);
    put(&foreign);
    let vault = Arc::new(FakeVault::default());
    let own = format!("{VAULT_PREFIX}one");
    *vault.0.lock().unwrap() = vec![own.clone(), "Foreign/entry".into()];
    let mut s = open(options(&w, Vec::new(), Some(vault.clone())));
    s.open_removal(Scope::All).unwrap();
    phase(&mut s, Phase::Confirm);
    let plan = &s.removal.as_ref().unwrap().plan;
    let row = plan
        .rows
        .iter()
        .find(|r| r.step == Step::Passwords)
        .unwrap();
    assert_eq!((row.files, row.paths.len()), (1, 0), "имён записей нет");
    s.run_removal();
    phase(&mut s, Phase::Done);
    assert_eq!(*vault.0.lock().unwrap(), ["Foreign/entry"]);
    assert!(!profile.exists());
    assert!(foreign.exists(), "чужое не трогаем");
}

#[test]
fn a_folder_needed_by_a_foreign_addon_is_listed_before_confirmation() {
    let w = World::new("needed");
    w.put_old("KikitaWoWUI", "1.0.0");
    let other = w.addon("Foreign");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("Foreign.toc"), "## Dependencies: KikitaWoWUI\n").unwrap();
    let mut s = open(options(&w, Vec::new(), None));
    s.open_removal(Scope::All).unwrap();
    phase(&mut s, Phase::Confirm);
    let plan = &s.removal.as_ref().unwrap().plan;
    assert!(plan.left.iter().any(|l| l.2 == Reason::Kept));
    assert!(
        !plan.addons.contains(&"ui"),
        "удалить общую часть не обещаем"
    );
    s.run_removal();
    phase(&mut s, Phase::Partial);
    assert!(
        !s.removal.as_ref().unwrap().wiped,
        "программа не закрывается"
    );
    assert!(w.addon("KikitaWoWUI").is_dir());
}

#[test]
fn account_folder_and_server_are_read_from_the_game() {
    let w = World::new("hints");
    let client = kikita_game::client::by_id(kikita_game::LEGACY_ID).unwrap();
    assert_eq!(hints(client, &w.game), (String::new(), String::new()));
    fs::create_dir_all(w.game.join("WTF/Account/FICTION")).unwrap();
    fs::create_dir_all(w.game.join("Data/ruRU")).unwrap();
    fs::write(
        w.game.join("Data/ruRU/realmlist.wtf"),
        "set realmlist Logon.Example.test\n",
    )
    .unwrap();
    assert_eq!(
        hints(client, &w.game),
        ("FICTION".into(), "logon.example.test".into())
    );
}

#[test]
fn test_mode_never_reaches_the_system() {
    let replies = Arc::new(AtomicUsize::new(0));
    let seen = replies.clone();
    let port = (LoginSetup::off().port)(
        Path::new("."),
        Arc::new(LoginHost {
            platform: Arc::new(System),
            catalog: Vec::new(),
        }),
        Box::new(move |reply| {
            assert!(matches!(
                reply,
                kikita_login::Event::Error(ErrorCode::Unavailable)
            ));
            seen.fetch_add(1, Ordering::SeqCst);
        }),
    );
    port.send(Ask::Migrate {
        program_dir: ".".into(),
    });
    port.send(Ask::Cancel);
    assert_eq!(replies.load(Ordering::SeqCst), 1);
    assert!(LoginSetup::off().vault.is_none());
}

#[test]
fn removal_without_a_shown_list_asks_again() {
    let w = World::new("unshown");
    w.put_old("KikitaWoWWhoFilter", "1.0.0");
    let mut real = Real::new(options(&w, Vec::new(), None)).unwrap();
    real.send(Command::Remove {
        seq: 1,
        scope: Scope::Addon("who"),
        at: Installation {
            path: text(&w.game),
            client: kikita_game::LEGACY_ID,
        },
        settings: false,
    });
    let start = Instant::now();
    let first = loop {
        let found = real.poll(0).into_iter().find_map(|e| match e {
            Event::Removal { event, .. } => Some(event),
            _ => None,
        });
        if let Some(event) = found {
            break event;
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(
        matches!(first, crate::model::env::RemovalEvent::Planned(_)),
        "{first:?}"
    );
    drop(real);
    assert!(w.addon("KikitaWoWWhoFilter").is_dir());
}

/// Отвечает не сразу: как запись пароля.
struct Slow(Arc<dyn Fn(kikita_login::Event) + Send + Sync>);

impl LoginPort for Slow {
    fn send(&self, command: Ask) {
        if matches!(command, Ask::Cancel) {
            return;
        }
        let sink = self.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            sink(kikita_login::Event::Error(ErrorCode::Unavailable));
        });
    }
}

#[test]
fn closing_waits_for_a_started_sign_in_command() {
    let w = World::new("login-close");
    let done = Arc::new(AtomicBool::new(false));
    let seen = done.clone();
    let mut options = options(&w, Vec::new(), None);
    options.login.port = Box::new(move |_, _, sink| {
        Box::new(Slow(Arc::new(move |reply| {
            seen.store(true, Ordering::SeqCst);
            sink(reply);
        })))
    });
    let mut real = Real::new(options).unwrap();
    real.send(Command::Login(Ask::Migrate {
        program_dir: ".".into(),
    }));
    real.shutdown();
    assert!(done.load(Ordering::SeqCst));
}

//! Граница без окна: команды внутрь, события наружу. Ничего не блокирует вызывающий поток.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::backend::{Backend, LoginJob};
use crate::client::{Game, addon_version, find_exe, rules};
use crate::consent::{Preferences, account_name_valid, read_preferences};
use crate::error::{ErrorCode as E, Res};
use crate::flow::LoginOutcome;
use crate::gamefiles::Config;
use crate::identity::CredentialKey;
use crate::secret::{Secret, Vault};
use crate::store::{Profile, Store, outdated, reconcile, validate_preferences};

#[derive(Debug)]
pub enum Command {
    /// `password: None` — оставить сохранённый.
    SaveProfile {
        game: Game,
        wtf_account: String,
        server: String,
        account: String,
        password: Option<Secret>,
    },
    /// Работает и когда игры на диске уже нет (клиент не проверяется).
    DeleteProfile {
        game: Game,
    },
    LaunchAndLogin {
        game: Game,
    },
    /// Отзыв разрешений и состояние профиля этой игры.
    Refresh {
        game: Game,
    },
    /// Копирует профили 0.4.2 из папки старого EXE.
    Migrate {
        program_dir: PathBuf,
    },
    /// Останавливает текущую команду; своего события не даёт.
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    SavingPassword,
    Launching,
    WaitingLoginScreen,
    Entering,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileInfo {
    pub wtf_account: String,
    pub server: String,
    pub account: String,
    pub password_saved: bool,
}

/// Что о готовности ко входу знает только программа. Вызывается из рабочего потока.
pub trait Host: Send + Sync {
    /// Версия установленного в эту игру аддона Advanced Login (`## Version`).
    fn addon_version(&self, game: &Game) -> Option<String>;
}

/// Один файл профиля из папки данных.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// `None` — из повреждённого файла папку игры узнать нельзя.
    pub game: Option<PathBuf>,
    pub profile: Result<ProfileInfo, E>,
}

#[derive(Clone, Debug)]
pub struct Status {
    /// Профиль выбранной игры.
    pub profile: Option<ProfileInfo>,
    /// Почему профиль выбранной игры не читается.
    pub error: Option<E>,
    /// `None` — настройки игры ещё не получены.
    pub consent: Option<Preferences>,
    /// Профили всех игр, включая повреждённые.
    pub profiles: Vec<Listed>,
}

impl From<&Profile> for ProfileInfo {
    fn from(p: &Profile) -> Self {
        Self {
            wtf_account: p.wtf_account.clone(),
            server: p.server.clone(),
            account: p.account.clone(),
            password_saved: p.password_saved,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Done {
    ProfileSaved,
    ProfileDeleted,
    Login(LoginOutcome),
    /// Игра запущена без входа; код говорит, какой шаг предложить.
    LaunchedWithoutLogin(E),
    Cancelled,
    Status(Status),
    Migrated(usize),
}

/// Каждая команда, кроме `Cancel`, заканчивается ровно одним `Done` или `Error`.
#[derive(Clone, Debug)]
pub enum Event {
    Stage(Stage),
    Error(E),
    Done(Done),
}

type Sink = Arc<dyn Fn(Event) + Send + Sync>;

struct Inner {
    store: Store,
    vault: Arc<dyn Vault>,
    backend: Arc<dyn Backend>,
    host: Arc<dyn Host>,
    running: Mutex<Option<Arc<AtomicBool>>>,
}

pub struct Service {
    inner: Arc<Inner>,
    sink: Sink,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Service {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Service {
    /// Настоящая система. `sink` вызывается из рабочего потока.
    pub fn system(
        data_dir: &Path,
        host: Arc<dyn Host>,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> Self {
        Self::with(
            data_dir,
            crate::system_vault(),
            crate::system_backend(),
            host,
            sink,
        )
    }

    pub(crate) fn with(
        data_dir: &Path,
        vault: Arc<dyn Vault>,
        backend: Arc<dyn Backend>,
        host: Arc<dyn Host>,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store: Store::new(data_dir),
                vault,
                backend,
                host,
                running: Mutex::default(),
            }),
            sink: Arc::new(sink),
        }
    }

    fn cancel(&self) {
        if let Some(flag) = lock(&self.inner.running).as_ref() {
            flag.store(true, Ordering::Release);
        }
    }

    pub fn send(&self, command: Command) {
        if matches!(command, Command::Cancel) {
            return self.cancel();
        }
        if !self.inner.backend.available() {
            return (self.sink)(Event::Error(E::Unavailable));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut running = lock(&self.inner.running);
            if running.is_some() {
                drop(running);
                return (self.sink)(Event::Error(E::Busy));
            }
            *running = Some(cancel.clone());
        }
        let (inner, sink) = (self.inner.clone(), self.sink.clone());
        let spawned = std::thread::Builder::new()
            .name("kikita-login".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    inner.run(command, &cancel, &|s| sink(Event::Stage(s)))
                }))
                .unwrap_or(Err(E::Internal));
                // Освобождаем до события: из него можно сразу слать следующую команду.
                *lock(&inner.running) = None;
                sink(match result {
                    Ok(done) => Event::Done(done),
                    Err(E::Cancelled) => Event::Done(Done::Cancelled),
                    Err(e) => Event::Error(e),
                });
            });
        if spawned.is_err() {
            *lock(&self.inner.running) = None;
            (self.sink)(Event::Error(E::Internal));
        }
    }
}

impl Inner {
    fn run(&self, command: Command, cancel: &AtomicBool, stage: &dyn Fn(Stage)) -> Res<Done> {
        match command {
            Command::SaveProfile {
                game,
                wtf_account,
                server,
                account,
                password,
            } => {
                let password = password.filter(|p| !p.is_empty());
                stage(Stage::SavingPassword);
                self.save_profile(&game, &wtf_account, &server, &account, password)?;
                Ok(Done::ProfileSaved)
            }
            Command::DeleteProfile { game } => {
                self.delete_profile(&game)?;
                Ok(Done::ProfileDeleted)
            }
            Command::LaunchAndLogin { game } => self.launch(&game, cancel, stage),
            Command::Refresh { game } => self.refresh(&game).map(Done::Status),
            Command::Migrate { program_dir } => {
                self.store.import_legacy(&program_dir).map(Done::Migrated)
            }
            Command::Cancel => Err(E::Cancelled),
        }
    }

    /// Отзыв разрешения очищает пароль; незавершённая очистка повторяется.
    fn reconcile(&self, profile: &mut Profile) -> Res<()> {
        self.reconcile_with(profile, |p| self.store.save(p))
    }

    fn reconcile_with(
        &self,
        profile: &mut Profile,
        persist: impl Fn(&Profile) -> Res<()>,
    ) -> Res<()> {
        reconcile(
            profile,
            |p| {
                let game = Game {
                    dir: p.game.clone(),
                    client: p.client.clone(),
                };
                read_preferences(&game, &p.wtf_account)
            },
            self.vault.as_ref(),
            persist,
        )
    }

    /// Профиль игры; у повреждённого или пропавшего — копия личности.
    /// `true` — файл профиля повреждён.
    fn stored(&self, game: &Game) -> Res<(Option<Profile>, Option<Profile>, bool)> {
        match self.store.load(&game.dir) {
            Ok(Some(p)) => Ok((Some(p), None, false)),
            Ok(None) => Ok((None, self.store.identity(&game.dir), false)),
            Err(E::ProfileDamaged) => Ok((None, self.store.identity(&game.dir), true)),
            Err(e) => Err(e),
        }
    }

    fn delete_password(
        &self,
        profile: &mut Profile,
        persist: impl Fn(&Profile) -> Res<()>,
    ) -> Res<()> {
        if profile.password_saved || profile.credential_pending {
            profile.password_saved = false;
            profile.credential_pending = true;
            persist(profile)?;
            self.vault.delete(&profile.stored_key()?.target())?;
            profile.credential_pending = false;
        }
        Ok(())
    }

    fn save_profile(
        &self,
        game: &Game,
        wtf: &str,
        server: &str,
        account: &str,
        password: Option<Secret>,
    ) -> Res<()> {
        if !account_name_valid(wtf) {
            return Err(E::BadWtfAccount);
        }
        // Проверка до записи: негодный пароль не должен стоить прежнего.
        if password.as_ref().is_some_and(|p| !p.valid()) {
            return Err(E::BadPassword);
        }
        let exe = find_exe(game)?;
        let pref = read_preferences(game, wtf)?
            .filter(|p| p.remember)
            .ok_or(E::ConsentMissing)?;
        let key = CredentialKey::new(&exe, server, account)?;
        let (mut existing, mut identity, damaged) = self.stored(game)?;
        if damaged {
            self.store.keep_damaged(&game.dir)?;
        }
        // От повреждённого профиля осталась личность: тот же пароль сохраняется,
        // чужой для новых данных — удаляется.
        let mut recovered = false;
        if let Some(mut old) = identity.take() {
            let persist = |p: &Profile| self.store.save_identity(p);
            self.reconcile_with(&mut old, persist)?;
            if old.stored_key()?.same(&key) {
                recovered = true;
                existing = Some(old);
            } else {
                if password.is_none() {
                    return Err(E::PasswordRequired);
                }
                self.delete_password(&mut old, persist)?;
            }
        }
        if !recovered && let Some(old) = &mut existing {
            self.reconcile(old)?;
            if old.wtf_account != wtf || old.client != game.client || !old.stored_key()?.same(&key)
            {
                return Err(E::ProfileMismatch);
            }
            if old.last_preferences.is_some_and(|p| outdated(p, pref)) {
                return Err(E::ConsentStale);
            }
        }
        let Some(password) = password else {
            return match existing {
                Some(mut p) if p.password_saved => {
                    if recovered {
                        p.client = game.client.clone();
                        p.wtf_account = wtf.into();
                        self.store.save(&p)?;
                    }
                    Ok(())
                }
                _ => Err(E::PasswordRequired),
            };
        };
        let mut profile = existing.unwrap_or_else(|| Profile {
            game: key.game().to_owned(),
            client: game.client.clone(),
            exe: key.exe().into(),
            wtf_account: wtf.into(),
            server: key.server().into(),
            account: key.account().into(),
            calibration: None,
            password_saved: false,
            password_rejected: false,
            credential_pending: false,
            consent_epoch: pref.forget_revision,
            last_preferences: Some(pref),
        });
        if recovered {
            profile.client = game.client.clone();
            profile.wtf_account = wtf.into();
        }
        // Record the identity and mark it for cleanup before writing the credential.
        // Замена действующего пароля отметки не требует: иначе после сбоя записи
        // очистка удалила бы прежний.
        if !profile.password_saved {
            profile.credential_pending = true;
            profile.consent_epoch = pref.forget_revision;
            profile.last_preferences = Some(pref);
            self.store.save(&profile)?;
        }
        self.vault.save(&key.target(), key.account(), &password)?;
        profile.consent_epoch = pref.forget_revision;
        profile.last_preferences = Some(pref);
        profile.password_saved = true;
        profile.password_rejected = false;
        profile.credential_pending = false;
        self.store.save(&profile)
    }

    fn delete_profile(&self, game: &Game) -> Res<()> {
        let (profile, identity, damaged) = self.stored(game)?;
        if damaged {
            self.store.keep_damaged(&game.dir)?;
        }
        let dir = match (profile, identity) {
            (Some(mut p), _) => {
                self.delete_password(&mut p, |p| self.store.save(p))?;
                p.game
            }
            (None, Some(mut p)) => {
                self.delete_password(&mut p, |p| self.store.save_identity(p))?;
                p.game
            }
            (None, None) if damaged => game.dir.clone(),
            (None, None) => return Err(E::ProfileMissing),
        };
        self.store.remove(&dir)
    }

    /// Готовность программы ко входу; отказ не мешает запуску без входа.
    fn ready(&self, game: &Game, key: &CredentialKey) -> Res<Config> {
        let (_, login) = rules(&game.client)?;
        let version = self.host.addon_version(game).ok_or(E::AddonMissing)?;
        if addon_version(&version).is_none_or(|v| v < login.min_addon) {
            return Err(E::AddonIncompatible);
        }
        let config = Config::read(login, key.game())?;
        if !config.agreed {
            return Err(E::AgreementsNeeded);
        }
        self.backend.verify_server(game, key)?;
        Ok(config)
    }

    fn launch(&self, game: &Game, cancel: &AtomicBool, stage: &dyn Fn(Stage)) -> Res<Done> {
        let exe = find_exe(game)?;
        let plain = |reason: E| {
            if cancel.load(Ordering::Acquire) {
                return Err(E::Cancelled);
            }
            stage(Stage::Launching);
            self.backend.launch(game, &exe)?;
            Ok(Done::LaunchedWithoutLogin(reason))
        };
        // Любой отказ до чтения пароля означает запуск без входа.
        let mut profile = match self.store.load(&game.dir) {
            Ok(Some(profile)) => profile,
            Ok(None) => return plain(E::ProfileMissing),
            Err(e) => return plain(e),
        };
        // Сбой очистки не мешает запустить игру: ниже пароль всё равно не разрешён.
        let _ = self.reconcile(&mut profile);
        let pref = match read_preferences(game, &profile.wtf_account) {
            Ok(Some(pref)) => pref,
            Ok(None) => return plain(E::ConsentMissing),
            Err(e) => return plain(e),
        };
        if !pref.remember {
            return plain(E::ConsentMissing);
        }
        if !profile.password_saved {
            return plain(E::PasswordNotSaved);
        }
        if let Err(e) = validate_preferences(&profile, pref) {
            return plain(e);
        }
        if profile.password_rejected {
            return plain(E::PasswordRejected);
        }
        let key = CredentialKey::new(
            &profile.game.join(&profile.exe),
            &profile.server,
            &profile.account,
        );
        // EXE профиля должен оставаться найденной игрой, а не просто файлом с тем же именем.
        let key = match (
            key,
            CredentialKey::new(&exe, &profile.server, &profile.account),
        ) {
            (Ok(key), Ok(found)) if key.same(&found) && profile.client == game.client => key,
            _ => return plain(E::ProfileMismatch),
        };
        let config = match self.ready(game, &key) {
            Ok(config) => config,
            Err(e) => return plain(e),
        };
        let allowed = || {
            !cancel.load(Ordering::Acquire)
                && read_preferences(game, &profile.wtf_account).ok().flatten() == Some(pref)
        };
        let result = self.backend.login(LoginJob {
            game,
            key: &key,
            shown: config.account.as_deref(),
            submit: pref.automatic,
            allowed: &allowed,
            vault: self.vault.as_ref(),
            stage,
        });
        // Разрешение могли отозвать во время входа. Неудача повторится на Refresh.
        let mut current = profile.clone();
        if result == Ok(LoginOutcome::Rejected) {
            current.password_rejected = true;
            let _ = self.store.save(&current);
        }
        let _ = self.reconcile(&mut current);
        match result? {
            LoginOutcome::Cancelled => Ok(Done::Cancelled),
            outcome => Ok(Done::Login(outcome)),
        }
    }

    fn refresh(&self, game: &Game) -> Res<Status> {
        // Отзыв действует для всех игр, а не только для выбранной.
        // Нечитаемый файл одной игры не мешает остальным: он попадает в список с кодом.
        let own = self.store.path(&game.dir);
        let (mut error, mut profiles) = (None, Vec::new());
        for file in self.store.files() {
            let selected = file == own;
            let (game, mut profile, checked) = match self.store.read(&file) {
                Ok(None) => continue,
                Ok(Some(mut p)) => {
                    let checked = self.reconcile(&mut p);
                    (Some(p.game.clone()), Ok(ProfileInfo::from(&p)), checked)
                }
                Err(e) => {
                    let mut identity = self.store.identity_beside(&file);
                    let checked = identity.as_mut().map_or(Ok(()), |p| {
                        self.reconcile_with(p, |p| self.store.save_identity(p))
                    });
                    (identity.map(|p| p.game), Err(e), checked)
                }
            };
            match checked {
                Err(e) if selected => error = Some(e),
                // Сбой другой игры виден в списке и повторится на следующем Refresh.
                Err(e) => profile = profile.and(Err(e)),
                Ok(()) => {}
            }
            profiles.push(Listed { game, profile });
        }
        if let Some(e) = error {
            return Err(e);
        }
        let (profile, error) = match self.store.load(&game.dir) {
            Ok(profile) => (profile, None),
            Err(e) => (None, Some(e)),
        };
        let consent = match &profile {
            Some(p) => read_preferences(game, &p.wtf_account)?,
            None => None,
        };
        Ok(Status {
            profile: profile.as_ref().map(ProfileInfo::from),
            error,
            consent,
            profiles,
        })
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;

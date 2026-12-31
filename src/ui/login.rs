//! Advanced Login в существующем окне менеджера.
#[path = "login_wizard.rs"]
mod wizard;
pub fn wizard_window() -> Option<HWND> {
    wizard::window()
}
use super::super::{layout::Layout, place_rect, set};
use super::{button, label};
use kikita_wow_addon_manager::{advanced_state as state, login as runtime, modules};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::InvalidateRect,
    UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

fn selected_profile(game: &Path, profiles: &[state::Profile]) -> Option<usize> {
    let canonical = game.canonicalize().ok()?;
    profiles.iter().position(|p| p.game == canonical)
}
fn key(p: &state::Profile) -> Result<runtime::CredentialKey, String> {
    runtime::CredentialKey::new(&p.game, &p.server, &p.account)
}
fn delete_key(p: &state::Profile) -> Result<runtime::CredentialKey, String> {
    runtime::CredentialKey::for_delete(&p.game, &p.server, &p.account)
}
fn preferences(p: &state::Profile) -> Result<Option<state::Preferences>, String> {
    state::read_preferences(&p.game, &p.wtf_account)
}

pub struct Views {
    controls: Vec<HWND>,
    status: HWND,
    setup: HWND,
    calibrate: HWND,
    launch: HWND,
    forget: HWND,
    remove: HWND,
    installed: bool,
    visible: bool,
    game: PathBuf,
    cancel: Option<Arc<AtomicBool>>,
    result: Option<mpsc::Receiver<Result<runtime::LoginOutcome, String>>>,
    last_check: Option<Instant>,
}
impl Views {
    pub unsafe fn new(parent: HWND) -> Self {
        let status = label(parent, "", 36, 160, 690, 62);
        let setup = button(parent, "Настроить профиль", 36, 240, 170, 50);
        let calibrate = button(parent, "Калибровать", 214, 240, 145, 51);
        let launch = button(parent, "Запустить WoW", 368, 240, 145, 52);
        let forget = button(parent, "Забыть пароль", 36, 292, 170, 53);
        let remove = button(parent, "Удалить Advanced Login", 214, 292, 180, 54);
        super::super::theme::role(setup, super::super::theme::Role::Primary);
        let controls = vec![
            status,
            setup,
            calibrate,
            launch,
            forget,
            remove,
            label(parent, "Kikita WoW Advanced Login", 36, 128, 680, 26),
            label(
                parent,
                "Разрешения задаются в игре через /kial. После изменений нажмите «Перезагрузить UI».",
                36,
                351,
                690,
                35,
            ),
        ];
        Self {
            controls,
            status,
            setup,
            calibrate,
            launch,
            forget,
            remove,
            installed: false,
            visible: false,
            game: PathBuf::new(),
            cancel: None,
            result: None,
            last_check: None,
        }
    }
    pub fn set_game(&mut self, game: &Path) {
        self.stop();
        self.game = game.to_owned();
        self.last_check = None;
        self.refresh_installed();
    }
    pub fn installed(&self) -> bool {
        self.installed
    }
    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn busy(&self) -> bool {
        wizard::is_open()
    }
    pub fn running(&self) -> bool {
        self.result.is_some()
    }
    pub fn show(&mut self, show: bool) {
        self.visible = show;
    }
    pub fn refresh_installed(&mut self) {
        self.installed = modules::root()
            .and_then(|p| modules::advanced_installed(&p))
            .is_ok_and(|p| p.is_some());
        // Отзыв сохранённого пароля доступен и после удаления пакета программы.
        self.installed |=
            state::load_profiles().is_ok_and(|p| selected_profile(&self.game, &p).is_some());
        self.installed |= modules::root().is_ok_and(|p| p.join(modules::ADVANCED_ID).exists());
        if !self.installed {
            self.visible = false;
            self.stop();
        }
        self.last_check = None;
    }
    pub fn ready(&self) -> bool {
        modules::root()
            .and_then(|p| modules::advanced_installed(&p))
            .ok()
            .flatten()
            .is_some_and(|m| m.version == modules::advanced_bundle().version)
    }
    fn stop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Release);
        }
    }
    unsafe fn describe(&self) {
        let text = (|| -> Result<String, String> {
            if !self.installed { return Ok("Модуль не установлен.".into()); }
            let profiles = state::load_profiles()?;
            let Some(i) = selected_profile(&self.game, &profiles) else {
                return Ok("Профиль не настроен. Включите запоминание в игре, перезагрузите UI и настройте профиль.".into());
            };
            let p = &profiles[i];
            let pref = preferences(p)?;
            let mode = match pref {
                None => "Настройки игры ещё не получены",
                Some(v) if !v.remember => "Запоминание выключено",
                Some(v) if v.automatic => "Автовход включён",
                Some(_) => "Заполнение пароля включено",
            };
            Ok(format!("{} · {}\r\n{} · {}", p.account, p.server, mode,
                if p.password_saved { if p.calibration.is_some() { "Профиль откалиброван" } else { "Нужна калибровка" } }
                else { "Пароль не сохранён" }))
        })().unwrap_or_else(|e| e);
        set(self.status, &text);
    }
    pub unsafe fn layout(&self, l: Layout, dpi: u32) {
        place_rect(self.status, dpi, l.section_state());
        let buttons = l.section_buttons(&[170, 145, 145, 170, 180]);
        for (h, r) in [
            self.setup,
            self.calibrate,
            self.launch,
            self.forget,
            self.remove,
        ]
        .into_iter()
        .zip(buttons)
        {
            place_rect(h, dpi, r);
        }
        place_rect(self.controls[6], dpi, l.section_title());
        // Подсказка над кнопками общая для всех размеров окна.
        place_rect(self.controls[7], dpi, l.section_hint());
    }
    pub unsafe fn visibility(&self, disabled: bool, can_run: bool) {
        for h in &self.controls {
            let _ = ShowWindow(*h, if self.visible { SW_SHOW } else { SW_HIDE });
        }
        let active = self.installed && !disabled && !self.busy() && !self.running();
        for h in [self.setup, self.calibrate, self.launch] {
            let _ = EnableWindow(h, active && can_run);
        }
        // Отзыв и удаление не требуют совместимого игрового пакета.
        for h in [self.forget, self.remove] {
            let _ = EnableWindow(h, active);
        }
    }
    pub unsafe fn handle(&mut self, id: usize, parent: HWND, game: &Path, status: HWND) -> bool {
        if self.busy() {
            return false;
        }
        let result = match id {
            50 if self.installed => wizard::setup(parent, game),
            51 if self.installed => wizard::calibration(parent, game),
            52 if self.installed => self.launch_game(game),
            53 if self.installed && !self.running() => wizard::confirm(parent, game, false),
            54 if self.installed && !self.running() => wizard::confirm(parent, game, true),
            _ => return false,
        };
        match result {
            Ok(()) => self.describe(),
            Err(e) => set(status, &e),
        }
        true
    }
    unsafe fn launch_game(&mut self, game: &Path) -> Result<(), String> {
        if self.running() || kikita_wow_addon_manager::game_running() {
            return Err("Закройте игру перед новым запуском.".into());
        }
        kikita_wow_addon_manager::validate_game(game)?;
        let profiles = state::load_profiles()?;
        let profile = selected_profile(game, &profiles).map(|i| &profiles[i]);
        if let Some(p) = profile {
            if let Some(pref) = preferences(p)? {
                if pref.remember && p.password_saved {
                    state::validate_preferences(p, pref)?;
                    let addon = modules::root()
                        .and_then(|r| modules::advanced_installed(&r))?
                        .ok_or("Настольный модуль Advanced Login не установлен.")?;
                    let game_addon = kikita_wow_addon_manager::catalog()
                        .into_iter()
                        .find(|a| a.folder == "KikitaWoWAdvancedLogin")
                        .ok_or("Аддон отсутствует в каталоге.")?;
                    if addon.version != modules::advanced_bundle().version
                        || kikita_wow_addon_manager::installed(game, &game_addon).as_deref()
                            != Some(modules::ADVANCED_VERSION)
                    {
                        return Err(
                            "Обновите игровой аддон и настольный модуль Advanced Login.".into()
                        );
                    }
                    if let Some(calibration) = &p.calibration {
                        let key = key(p)?;
                        let session = runtime::launch_game(&key)?;
                        let req = runtime::LoginRequest {
                            key,
                            profile: calibration.clone(),
                            session,
                            preferences: runtime::LoginPreferences {
                                remember_password: pref.remember,
                                auto_login: pref.automatic,
                            },
                        };
                        let cancel = Arc::new(AtomicBool::new(false));
                        let flag = cancel.clone();
                        let game = p.game.clone();
                        let account = p.wtf_account.clone();
                        let (tx, rx) = mpsc::channel();
                        std::thread::spawn(move || {
                            let check = || {
                                state::read_preferences(&game, &account).ok().flatten()
                                    == Some(pref)
                            };
                            let result = runtime::run_login_checked(&req, &flag, check);
                            let _ = tx.send(result);
                        });
                        self.cancel = Some(cancel);
                        self.result = Some(rx);
                        return Ok(());
                    }
                }
            }
        }
        std::process::Command::new(game.join("Wow.exe"))
            .current_dir(game)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Не удалось запустить игру: {e}"))
    }
    pub unsafe fn poll(&mut self, status: HWND) -> bool {
        let mut changed = false;
        let result = self.result.as_ref().and_then(|r| match r.try_recv() {
            Ok(v) => Some(v),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err("Поток входа неожиданно завершился.".into()))
            }
        });
        if let Some(r) = result {
            self.result = None;
            self.cancel = None;
            changed = true;
            set(
                status,
                &match r {
                    Ok(runtime::LoginOutcome::Filled) => "Пароль заполнен.".into(),
                    Ok(runtime::LoginOutcome::Submitted) => "Вход отправлен.".into(),
                    Ok(runtime::LoginOutcome::Cancelled) => "Вход отменён.".into(),
                    Err(e) => e,
                },
            );
        }
        if let Some(message) = wizard::take_result() {
            self.last_check = None;
            changed = true;
            self.refresh_installed();
            if !message.is_empty() {
                set(status, &message);
            }
        }
        if self.installed
            && !self.busy()
            && self
                .last_check
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
        {
            self.last_check = Some(Instant::now());
            let result = (|| -> Result<(), String> {
                let mut profiles = state::load_profiles()?;
                let errors = state::reconcile_with(
                    &mut profiles,
                    preferences,
                    |p| runtime::delete_password(&delete_key(p)?),
                    state::save_profiles,
                );
                if let Some(error) = errors.first() {
                    return Err(error.clone());
                }
                if let Some(i) = selected_profile(&self.game, &profiles) {
                    if !preferences(&profiles[i])?
                        .is_some_and(|p| state::validate_preferences(&profiles[i], p).is_ok())
                    {
                        self.stop();
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                self.stop();
                if self.visible {
                    set(self.status, &e);
                }
            } else if self.visible {
                self.describe();
            }
            // Only redraw controls when state actually changed.
        }
        if changed {
            self.describe();
            let _ = InvalidateRect(Some(self.status), None, true);
        }
        changed
    }
    pub fn begin_close(&mut self) {
        self.stop();
    }
}

/// Called by the setup wizard after explicit user confirmation.
fn save_setup(
    game: &Path,
    wtf: &str,
    server: &str,
    account: &str,
    password: &[u16],
) -> Result<(), String> {
    if !state::account_name_valid(wtf) {
        return Err("Укажите папку аккаунта из WTF/Account.".into());
    }
    let pref = state::read_preferences(game, wtf)?
        .filter(|p| p.remember)
        .ok_or("Сначала включите запоминание в игре и перезагрузите UI.")?;
    let key = runtime::CredentialKey::new(game, server, account)?;
    let mut profiles = state::load_profiles()?;
    let existing = selected_profile(game, &profiles);
    if let Some(i) = existing {
        let old = &profiles[i];
        if old.wtf_account != wtf || old.server != key.server() || old.account != key.account() {
            return Err("Для смены профиля сначала нажмите «Забыть пароль».".into());
        }
        if old.credential_pending {
            return Err("Дождитесь очистки старой записи.".into());
        }
        if old.last_preferences.is_some_and(|p| {
            pref.revision < p.revision || (pref.revision == p.revision && pref != p)
        }) {
            return Err("Настройки игры устарели. Проверьте профиль.".into());
        }
    } else if password.is_empty() {
        return Err("Введите пароль для нового профиля.".into());
    }
    let mut p = existing
        .map(|i| profiles[i].clone())
        .unwrap_or(state::Profile {
            game: key.game().to_owned(),
            wtf_account: wtf.into(),
            server: key.server().into(),
            account: key.account().into(),
            calibration: None,
            password_saved: false,
            credential_pending: false,
            consent_epoch: pref.forget_revision,
            last_preferences: Some(pref),
        });
    if password.is_empty() && !p.password_saved {
        return Err("Введите пароль для сохранения.".into());
    }
    if !password.is_empty() {
        // Record the identity before writing the credential so cleanup remains possible after an error.
        let i = existing.unwrap_or(profiles.len());
        // Mark the target for cleanup before writing to Windows Credential Manager.
        p.password_saved = false;
        p.credential_pending = true;
        p.consent_epoch = pref.forget_revision;
        p.last_preferences = Some(pref);
        if existing.is_none() {
            profiles.push(p.clone());
        } else {
            profiles[i] = p.clone();
        }
        state::save_profiles(&profiles)?;
        runtime::save_password(&key, password)?;
        p.password_saved = true;
        p.credential_pending = false;
        profiles[i] = p;
        state::save_profiles(&profiles)?;
    }
    Ok(())
}
fn save_calibration(
    game: &Path,
    focused: &runtime::CalibrationFrame,
    unfocused: &runtime::CalibrationFrame,
    empty_focused: &runtime::CalibrationFrame,
    empty_unfocused: &runtime::CalibrationFrame,
    selection: runtime::CalibrationSelection,
) -> Result<(), String> {
    let mut profiles = state::load_profiles()?;
    let i = selected_profile(game, &profiles).ok_or("Сначала настройте профиль.")?;
    let pref = preferences(&profiles[i])?.ok_or("Настройки игры не получены.")?;
    state::validate_preferences(&profiles[i], pref)?;
    let profile = runtime::calibrate_with_empty_account(
        &key(&profiles[i])?,
        focused,
        unfocused,
        empty_focused,
        empty_unfocused,
        selection,
    )?;
    profiles[i].calibration = Some(profile);
    state::save_profiles(&profiles)
}

fn forget_profiles(game: &Path, uninstall: bool) -> Result<(), String> {
    if uninstall {
        kikita_wow_addon_manager::validate_game(game)?;
        if kikita_wow_addon_manager::game_running() {
            return Err("Закройте WoW перед удалением.".into());
        }
    }
    let mut profiles = state::load_profiles()?;
    let selected = selected_profile(game, &profiles);
    if !uninstall && selected.is_none() {
        return Err("Профиль не найден.".into());
    }
    for i in (0..profiles.len()).rev() {
        if !uninstall && Some(i) != selected {
            continue;
        }
        if profiles[i].password_saved || profiles[i].credential_pending {
            profiles[i].password_saved = false;
            profiles[i].credential_pending = true;
            state::save_profiles(&profiles)?;
            runtime::delete_password(&delete_key(&profiles[i])?)?;
        }
        profiles.remove(i);
        state::save_profiles(&profiles)?;
    }
    if uninstall {
        state::remove_game_addon(game)?;
        modules::advanced_remove(&modules::root()?)?;
    }
    Ok(())
}

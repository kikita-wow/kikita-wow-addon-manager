//! Windows login integration. Profiles contain hashes of user-selected visual regions, never screenshots or passwords.
use crate::Res;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering, compiler_fence},
    time::{Duration, Instant},
};

#[cfg(windows)]
mod capture_wgc;
#[cfg(windows)]
#[path = "windows.rs"]
mod win32;

const PROFILE_VERSION: u32 = 1;
const MAX_PIXELS: usize = 16_777_216;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginPreferences {
    pub remember_password: bool,
    pub auto_login: bool,
}
impl LoginPreferences {
    pub fn normalized(self) -> Self {
        Self {
            remember_password: self.remember_password,
            auto_login: self.remember_password && self.auto_login,
        }
    }
}

/// Identity includes the canonical executable, authentication endpoint and account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialKey {
    game: PathBuf,
    server: String,
    account: String,
}
impl CredentialKey {
    pub fn new(game: &Path, server: &str, account: &str) -> Res<Self> {
        let exe = game
            .join("Wow.exe")
            .canonicalize()
            .map_err(|_| "Не найден выбранный Wow.exe")?;
        if !exe.is_file() {
            return Err("Не найден выбранный Wow.exe".into());
        }
        let game = exe.parent().ok_or("Не найдена папка игры")?.to_path_buf();
        let server = normalize_server(server)?;
        let account = normalize_account(account)?;
        Ok(Self {
            game,
            server,
            account,
        })
    }
    pub fn game(&self) -> &Path {
        &self.game
    }
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    /// Reconstruct only the identity saved at calibration, for deletion after a move.
    /// The path must be the original canonical path returned by `game()`.
    pub fn for_delete(game: &Path, server: &str, account: &str) -> Res<Self> {
        if !game.is_absolute()
            || game.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
        {
            return Err("Некорректный сохранённый путь профиля".into());
        }
        Ok(Self {
            game: game.to_path_buf(),
            server: normalize_server(server)?,
            account: normalize_account(account)?,
        })
    }
    fn validate(&self) -> Res<()> {
        let rebuilt = Self::new(&self.game, &self.server, &self.account)?;
        if rebuilt != *self {
            return Err("Профиль входа устарел".into());
        }
        Ok(())
    }
    fn target(&self) -> String {
        let path = self.game.join("Wow.exe").to_string_lossy().to_lowercase();
        let account = self.account.to_lowercase();
        let mut hash = Sha256::new();
        for part in [path.as_str(), &self.server, &account] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        format!("KikitaWoW/AdvancedLogin/v1/{:x}", hash.finalize())
    }
}
fn normalize_server(s: &str) -> Res<String> {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 253
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
        || s.starts_with(['.', '-', ':'])
        || s.ends_with(['.', '-', ':'])
    {
        return Err("Укажите адрес сервера входа из realmlist.wtf".into());
    }
    Ok(s)
}
fn normalize_account(s: &str) -> Res<String> {
    let s = s.trim().to_owned();
    if s.is_empty() || s.len() > 128 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Укажите имя игрового аккаунта".into());
    }
    Ok(s)
}

fn wipe<T>(data: &mut [T]) {
    let p = data.as_mut_ptr().cast::<u8>();
    let n = std::mem::size_of_val(data);
    for i in 0..n {
        unsafe {
            std::ptr::write_volatile(p.add(i), 0);
        }
    }
    compiler_fence(Ordering::SeqCst);
}
struct Secret(Vec<u16>);
impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// A user-confirmed blank-password calibration frame. Never persist this frame.
pub struct CalibrationFrame {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub bgra: Vec<u8>,
    window: u64,
    process: u32,
}
impl Drop for CalibrationFrame {
    fn drop(&mut self) {
        wipe(&mut self.bgra);
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    fn empty(self) -> bool {
        self.width == 0 && self.height == 0
    }
    fn valid(self, w: u32, h: u32) -> bool {
        self.width > 0
            && self.height > 0
            && self.x.checked_add(self.width).is_some_and(|v| v <= w)
            && self.y.checked_add(self.height).is_some_and(|v| v <= h)
    }
    fn overlaps(self, b: Self) -> bool {
        !self.empty()
            && !b.empty()
            && self.x < b.x + b.width
            && b.x < self.x + self.width
            && self.y < b.y + b.height
            && b.y < self.y + self.height
    }
    fn contains(self, x: u32, y: u32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct CalibrationSelection {
    pub anchor1: Rect,
    pub anchor2: Rect,
    pub account: Rect,
    /// Optional visible server label. The realmlist endpoint is always checked separately.
    pub server: Rect,
    /// Optional focus border. If absent, a blinking caret must be detected.
    pub focus: Rect,
    pub password: Rect,
    pub login: Rect,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginProfile {
    version: u32,
    key_digest: String,
    width: u32,
    height: u32,
    dpi: u32,
    regions: [Rect; 5],
    hashes: [String; 5],
    password: Rect,
    focus: Rect,
    focus_hash: Option<String>,
    caret_mask: Option<Rect>,
    caret_rgb: Option<[u8; 3]>,
    blank_hash: String,
    focused_blank_hash: String,
    #[serde(default)]
    empty_account: Option<EmptyAccount>,
    #[serde(default)]
    filled_account_focused_hash: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyAccount {
    blank_hash: String,
    focused_hash: String,
    login_hash: String,
}
fn valid_frame(f: &CalibrationFrame) -> bool {
    let pixels = (f.width as usize).checked_mul(f.height as usize);
    f.width >= 100
        && f.height >= 100
        && f.dpi >= 48
        && f.dpi <= 768
        && pixels.is_some_and(|n| n <= MAX_PIXELS && n.checked_mul(4) == Some(f.bgra.len()))
}
fn rect_hash(f: &CalibrationFrame, r: Rect, skip: Option<Rect>) -> String {
    let mut hash = Sha256::new();
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            if skip.is_some_and(|m| m.contains(x, y)) {
                continue;
            }
            let i = (y as usize * f.width as usize + x as usize) * 4;
            hash.update(&f.bgra[i..i + 3]); // GDI alpha is undefined.
        }
    }
    format!("{:x}", hash.finalize())
}
fn varied(f: &CalibrationFrame, r: Rect) -> bool {
    let mut colors = std::collections::HashSet::new();
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            let i = (y as usize * f.width as usize + x as usize) * 4;
            colors.insert([f.bgra[i], f.bgra[i + 1], f.bgra[i + 2]]);
            if colors.len() >= 4 {
                return true;
            }
        }
    }
    false
}
fn diff_bounds(a: &CalibrationFrame, b: &CalibrationFrame, r: Rect) -> Option<Rect> {
    let (mut x0, mut y0, mut x1, mut y1, mut count) = (u32::MAX, u32::MAX, 0, 0, 0u32);
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            let i = (y as usize * a.width as usize + x as usize) * 4;
            if a.bgra[i..i + 3] != b.bgra[i..i + 3] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
                count += 1;
            }
        }
    }
    if count == 0 {
        None
    } else {
        Some(Rect {
            x: x0,
            y: y0,
            width: x1 - x0 + 1,
            height: y1 - y0 + 1,
        })
    }
}
fn caret_shape(r: Rect, field: Rect) -> bool {
    r.width <= 4 && r.height >= 5.max(field.height / 4) && r.height <= field.height
}
fn selection_valid(regions: &[Rect; 5], password: Rect, focus: Rect, w: u32, h: u32) -> bool {
    // anchor1, anchor2, account and login are mandatory. Server can be absent.
    if !password.valid(w, h) || password.width < 8 || password.height < 8 {
        return false;
    }
    let mut all = vec![password];
    for (i, r) in regions.iter().copied().enumerate() {
        if i == 3 && r.empty() {
            continue;
        }
        if !r.valid(w, h) || r.width < 4 || r.height < 4 {
            return false;
        }
        all.push(r);
    }
    if !focus.empty() {
        if !focus.valid(w, h) || focus.width < 4 || focus.height < 4 {
            return false;
        }
        all.push(focus);
    }
    for i in 0..all.len() {
        for j in 0..i {
            if all[i].overlaps(all[j]) {
                return false;
            }
        }
    }
    true
}

/// Both frames must be explicitly captured with an empty password field. The first
/// has the password focused, the second has focus outside it. The user confirms
/// that the visible account and endpoint correspond to the supplied key.
pub fn calibrate(
    key: &CredentialKey,
    focused: &CalibrationFrame,
    unfocused: &CalibrationFrame,
    s: CalibrationSelection,
) -> Res<LoginProfile> {
    calibrate_base(key, focused, unfocused, s, false)
}
fn calibrate_base(
    key: &CredentialKey,
    focused: &CalibrationFrame,
    unfocused: &CalibrationFrame,
    s: CalibrationSelection,
    account_may_have_focus: bool,
) -> Res<LoginProfile> {
    key.validate()?;
    if !valid_frame(focused)
        || !valid_frame(unfocused)
        || focused.width != unfocused.width
        || focused.height != unfocused.height
        || focused.dpi != unfocused.dpi
        || focused.window != unfocused.window
        || focused.process != unfocused.process
    {
        return Err("Окно или масштаб изменились при калибровке".into());
    }
    let regions = [s.anchor1, s.anchor2, s.account, s.server, s.login];
    if !selection_valid(&regions, s.password, s.focus, focused.width, focused.height) {
        return Err("Области должны быть непустыми, раздельными и внутри окна".into());
    }
    let mut hashes: [String; 5] = Default::default();
    for (i, r) in regions.iter().copied().enumerate() {
        if r.empty() {
            continue;
        }
        if !varied(focused, r)
            || (!(i == 2 && account_may_have_focus)
                && rect_hash(focused, r, None) != rect_hash(unfocused, r, None))
        {
            return Err("Области входа должны быть различимыми и неподвижными".into());
        }
        hashes[i] = rect_hash(focused, r, None);
    }
    if hashes[0] == hashes[1] {
        return Err("Выберите два разных ориентира".into());
    }
    let caret_mask = diff_bounds(focused, unfocused, s.password);
    if caret_mask.is_some_and(|r| !caret_shape(r, s.password)) {
        return Err("Поле пароля должно быть пустым в обоих кадрах".into());
    }
    let focus_hash = if !s.focus.empty()
        && rect_hash(focused, s.focus, None) != rect_hash(unfocused, s.focus, None)
    {
        Some(rect_hash(focused, s.focus, None))
    } else {
        None
    };
    if focus_hash.is_none() && caret_mask.is_none() {
        return Err(
            "Не удалось отличить фокус пароля. Повторите калибровку с видимой кареткой или рамкой"
                .into(),
        );
    }
    let caret_rgb = if let Some(r) = caret_mask {
        let mut color = None;
        for y in r.y..r.y + r.height {
            for x in r.x..r.x + r.width {
                let i = (y as usize * focused.width as usize + x as usize) * 4;
                if focused.bgra[i..i + 3] != unfocused.bgra[i..i + 3] {
                    let c = [focused.bgra[i], focused.bgra[i + 1], focused.bgra[i + 2]];
                    if color.is_some_and(|old| old != c) {
                        return Err("Каретка должна иметь устойчивый цвет".into());
                    }
                    color = Some(c);
                }
            }
        }
        color
    } else {
        None
    };
    let blank_hash = rect_hash(unfocused, s.password, None);
    let focused_blank_hash = rect_hash(focused, s.password, None);
    let filled_account_focused_hash = if account_may_have_focus {
        let hash = rect_hash(unfocused, s.account, None);
        (hash != hashes[2]).then_some(hash)
    } else {
        None
    };
    Ok(LoginProfile {
        version: PROFILE_VERSION,
        key_digest: key.target(),
        width: focused.width,
        height: focused.height,
        dpi: focused.dpi,
        regions,
        hashes,
        password: s.password,
        focus: s.focus,
        focus_hash,
        caret_mask,
        caret_rgb,
        blank_hash,
        focused_blank_hash,
        empty_account: None,
        filled_account_focused_hash,
    })
}

/// The two extra frames show a blank account and password, first with the
/// account focused and then unfocused. The first frame still binds the
/// configured account text to the profile.
pub fn calibrate_with_empty_account(
    key: &CredentialKey,
    focused: &CalibrationFrame,
    unfocused: &CalibrationFrame,
    empty_focused: &CalibrationFrame,
    empty_unfocused: &CalibrationFrame,
    s: CalibrationSelection,
) -> Res<LoginProfile> {
    let mut p = calibrate_base(key, focused, unfocused, s, true)?;
    for frame in [empty_focused, empty_unfocused] {
        if !valid_frame(frame)
            || frame.width != focused.width
            || frame.height != focused.height
            || frame.dpi != focused.dpi
            || frame.window != focused.window
            || frame.process != focused.process
            || !p.blank(frame)
        {
            return Err("Окно или поле пароля изменились при калибровке".into());
        }
        for i in [0, 1, 3] {
            if !p.regions[i].empty() && rect_hash(frame, p.regions[i], None) != p.hashes[i] {
                return Err("Ориентиры экрана изменились при калибровке".into());
            }
        }
    }
    let blank_hash = rect_hash(empty_unfocused, s.account, None);
    let focused_hash = rect_hash(empty_focused, s.account, None);
    let login_hash = rect_hash(empty_unfocused, s.login, None);
    if blank_hash == focused_hash
        || blank_hash == p.hashes[2]
        || focused_hash == p.hashes[2]
        || rect_hash(empty_focused, s.login, None) != login_hash
        || !varied(empty_unfocused, s.account)
    {
        return Err("Не удалось подтвердить пустое поле имени и его фокус".into());
    }
    p.empty_account = Some(EmptyAccount {
        blank_hash,
        focused_hash,
        login_hash,
    });
    Ok(p)
}

impl LoginProfile {
    fn validate(&self, key: &CredentialKey) -> Res<()> {
        let hash_ok = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if self.version != PROFILE_VERSION
            || self.key_digest != key.target()
            || !selection_valid(
                &self.regions,
                self.password,
                self.focus,
                self.width,
                self.height,
            )
            || self.width as u64 * self.height as u64 > MAX_PIXELS as u64
            || !hash_ok(&self.blank_hash)
            || !hash_ok(&self.focused_blank_hash)
            || self
                .regions
                .iter()
                .zip(&self.hashes)
                .any(|(r, h)| !r.empty() && !hash_ok(h))
            || self.hashes[0] == self.hashes[1]
            || self
                .focus_hash
                .as_ref()
                .is_some_and(|h| self.focus.empty() || !hash_ok(h))
            || self.caret_mask.is_some_and(|r| {
                !r.valid(self.width, self.height)
                    || !caret_shape(r, self.password)
                    || !self.password.contains(r.x, r.y)
                    || !self
                        .password
                        .contains(r.x + r.width - 1, r.y + r.height - 1)
            })
            || self.caret_mask.is_some() != self.caret_rgb.is_some()
            || (self.focus_hash.is_none() && self.caret_mask.is_none())
            || self.empty_account.as_ref().is_some_and(|a| {
                !hash_ok(&a.blank_hash)
                    || !hash_ok(&a.focused_hash)
                    || !hash_ok(&a.login_hash)
                    || a.blank_hash == a.focused_hash
                    || a.blank_hash == self.hashes[2]
                    || a.focused_hash == self.hashes[2]
            })
            || self
                .filled_account_focused_hash
                .as_ref()
                .is_some_and(|h| !hash_ok(h) || *h == self.hashes[2])
        {
            return Err("Профиль входа недействителен. Повторите калибровку".into());
        }
        Ok(())
    }
    fn matches(&self, f: &CalibrationFrame) -> bool {
        valid_frame(f)
            && self.width == f.width
            && self.height == f.height
            && self.dpi == f.dpi
            && self
                .regions
                .iter()
                .zip(&self.hashes)
                .all(|(r, h)| r.empty() || rect_hash(f, *r, None) == *h)
    }
    fn matches_account_independent(&self, f: &CalibrationFrame) -> bool {
        valid_frame(f)
            && self.width == f.width
            && self.height == f.height
            && self.dpi == f.dpi
            && [0, 1, 3].into_iter().all(|i| {
                self.regions[i].empty() || rect_hash(f, self.regions[i], None) == self.hashes[i]
            })
            && (rect_hash(f, self.regions[4], None) == self.hashes[4]
                || self
                    .empty_account
                    .as_ref()
                    .is_some_and(|a| rect_hash(f, self.regions[4], None) == a.login_hash))
    }
    fn matches_filled_account_focused(&self, f: &CalibrationFrame) -> bool {
        self.matches_account_independent(f)
            && self
                .filled_account_focused_hash
                .as_ref()
                .is_some_and(|hash| rect_hash(f, self.regions[2], None) == *hash)
    }
    fn matches_after_fill(&self, f: &CalibrationFrame) -> bool {
        valid_frame(f)
            && self.width == f.width
            && self.height == f.height
            && self.dpi == f.dpi
            && [0, 1, 2, 3].into_iter().all(|i| {
                self.regions[i].empty() || rect_hash(f, self.regions[i], None) == self.hashes[i]
            })
    }
    fn empty_account_state(&self, f: &CalibrationFrame, focused: bool) -> bool {
        self.matches_account_independent(f)
            && self.blank(f)
            && self.empty_account.as_ref().is_some_and(|a| {
                rect_hash(f, self.regions[2], None)
                    == if focused {
                        a.focused_hash.as_str()
                    } else {
                        a.blank_hash.as_str()
                    }
            })
    }
    fn account_is_empty(&self, f: &CalibrationFrame) -> bool {
        self.empty_account_state(f, true) || self.empty_account_state(f, false)
    }
    fn password_visibly_focused(&self, f: &CalibrationFrame) -> bool {
        self.focus_hash
            .as_ref()
            .is_some_and(|h| rect_hash(f, self.focus, None) == *h)
            || (self.caret_mask.is_some()
                && self.focused_blank_hash != self.blank_hash
                && rect_hash(f, self.password, None) == self.focused_blank_hash)
    }
    fn blank(&self, f: &CalibrationFrame) -> bool {
        let hash = rect_hash(f, self.password, None);
        hash == self.blank_hash || hash == self.focused_blank_hash
    }
}

pub struct LoginRequest {
    pub key: CredentialKey,
    pub profile: LoginProfile,
    pub preferences: LoginPreferences,
    pub session: LaunchSession,
}
/// A client started by this host without command-line overrides.
pub struct LaunchSession {
    child: std::process::Child,
    key_digest: String,
    attempted: AtomicBool,
}
pub fn launch_game(key: &CredentialKey) -> Res<LaunchSession> {
    key.validate()?;
    #[cfg(windows)]
    {
        win32::launch(key)
    }
    #[cfg(not(windows))]
    {
        let _ = key;
        Err("Запуск доступен только в Windows".into())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginOutcome {
    Filled,
    Submitted,
    Cancelled,
}

pub fn save_password(key: &CredentialKey, password: &[u16]) -> Res<()> {
    key.validate()?;
    if password.is_empty()
        || password.len() > 256
        || char::decode_utf16(password.iter().copied())
            .any(|c| c.is_err() || c.is_ok_and(|c| c.is_control()))
    {
        return Err("Пароль должен содержать от 1 до 256 корректных символов UTF-16".into());
    }
    #[cfg(windows)]
    {
        win32::save(key, password)
    }
    #[cfg(not(windows))]
    {
        let _ = password;
        Err("Хранилище доступно только в Windows".into())
    }
}
pub fn delete_password(key: &CredentialKey) -> Res<()> {
    // Deletion must work even when the original client was moved or removed.
    #[cfg(windows)]
    {
        win32::delete(key)
    }
    #[cfg(not(windows))]
    {
        let _ = key;
        Err("Хранилище доступно только в Windows".into())
    }
}
pub fn capture_calibration(game: &Path) -> Res<CalibrationFrame> {
    #[cfg(windows)]
    {
        win32::capture_calibration(game)
    }
    #[cfg(not(windows))]
    {
        let _ = game;
        Err("Калибровка доступна только в Windows".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowIdentity {
    window: u64,
    process: u32,
}
struct Observation {
    frame: CalibrationFrame,
    identity: WindowIdentity,
}

trait Adapter {
    fn observe(&mut self) -> Res<Observation>;
    fn wait(&mut self, duration: Duration);
    fn addressed_password(&mut self, _identity: WindowIdentity) -> bool {
        false
    }
    fn focus_field(
        &mut self,
        identity: WindowIdentity,
        field: FocusTarget,
        allowed: &impl Fn() -> bool,
    ) -> Res<()>;
    fn fill_account(
        &mut self,
        identity: WindowIdentity,
        account: &[u16],
        allowed: &impl Fn() -> bool,
    ) -> Res<()>;
    fn fill(
        &mut self,
        identity: WindowIdentity,
        secret: &[u16],
        addressed: bool,
        allowed: &impl Fn() -> bool,
    ) -> Res<()>;
    fn submit(&mut self, identity: WindowIdentity, allowed: &impl Fn() -> bool) -> Res<()>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusTarget {
    Account,
    Password,
    PasswordAfterAccount,
}
fn cancelled(allowed: &impl Fn() -> bool, deadline: Instant) -> bool {
    !allowed() || Instant::now() >= deadline
}
fn checked_observation(
    a: &mut impl Adapter,
    p: &LoginProfile,
    identity: WindowIdentity,
    filled: bool,
) -> Res<Observation> {
    let o = a.observe()?;
    if o.identity != identity
        || !(if filled {
            p.matches_after_fill(&o.frame)
        } else {
            p.matches(&o.frame)
        })
    {
        return Err("Экран входа, аккаунт, сервер или окно изменились. Ввод остановлен".into());
    }
    Ok(o)
}
fn focus_evidence(p: &LoginProfile, a: &CalibrationFrame, b: &CalibrationFrame) -> bool {
    if let Some(hash) = &p.focus_hash {
        if rect_hash(a, p.focus, None) == *hash && rect_hash(b, p.focus, None) == *hash {
            return true;
        }
    }
    let Some(color) = p.caret_rgb else {
        return false;
    };
    let Some(r) = diff_bounds(a, b, p.password) else {
        return false;
    };
    if !caret_shape(r, p.password) {
        return false;
    }
    // The final observation must show the caret. A disappearing caret can
    // indicate that the user moved focus between observations.
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            let i = (y as usize * a.width as usize + x as usize) * 4;
            if a.bgra[i..i + 3] != b.bgra[i..i + 3] && b.bgra[i..i + 3] != color {
                return false;
            }
        }
    }
    true
}
fn verify_focus(
    a: &mut impl Adapter,
    p: &LoginProfile,
    identity: WindowIdentity,
    allowed: &impl Fn() -> bool,
    deadline: Instant,
    filled: bool,
) -> Res<(bool, bool)> {
    let first = checked_observation(a, p, identity, filled)?;
    if cancelled(allowed, deadline) {
        return Err("Вход отменён".into());
    }
    let addressed = a.addressed_password(identity);
    if addressed
        || p.focus_hash
            .as_ref()
            .is_some_and(|h| rect_hash(&first.frame, p.focus, None) == *h)
    {
        return Ok((addressed, p.blank(&first.frame)));
    }
    // Blink is only evidence when both captures retain all independent markers.
    for _ in 0..4 {
        a.wait(Duration::from_millis(350));
        if cancelled(allowed, deadline) {
            return Err("Вход отменён".into());
        }
        let next = checked_observation(a, p, identity, filled)?;
        if focus_evidence(p, &first.frame, &next.frame) {
            return Ok((false, p.blank(&next.frame)));
        }
        // Compare adjacent captures so a full blink cycle can be observed.
        return verify_blink(a, p, identity, allowed, deadline, first, next, filled);
    }
    Err("Фокус поля пароля не подтверждён".into())
}
fn verify_blink(
    a: &mut impl Adapter,
    p: &LoginProfile,
    identity: WindowIdentity,
    allowed: &impl Fn() -> bool,
    deadline: Instant,
    mut previous: Observation,
    mut next: Observation,
    filled: bool,
) -> Res<(bool, bool)> {
    for _ in 0..3 {
        if focus_evidence(p, &previous.frame, &next.frame) {
            return Ok((false, p.blank(&next.frame)));
        }
        previous = next;
        a.wait(Duration::from_millis(350));
        if cancelled(allowed, deadline) {
            return Err("Вход отменён".into());
        }
        next = checked_observation(a, p, identity, filled)?;
    }
    if focus_evidence(p, &previous.frame, &next.frame) {
        return Ok((false, p.blank(&next.frame)));
    }
    Err("Фокус поля пароля не подтверждён".into())
}
fn verify_empty_account_focus(
    a: &mut impl Adapter,
    p: &LoginProfile,
    identity: WindowIdentity,
    allowed: &impl Fn() -> bool,
    deadline: Instant,
) -> Res<()> {
    for _ in 0..5 {
        let o = a.observe()?;
        if o.identity != identity || !p.account_is_empty(&o.frame) || cancelled(allowed, deadline) {
            return Err("Поле имени или окно изменились. Ввод остановлен".into());
        }
        if p.empty_account_state(&o.frame, true) {
            return Ok(());
        }
        a.wait(Duration::from_millis(350));
        if cancelled(allowed, deadline) {
            return Err("Вход отменён".into());
        }
    }
    Err("Фокус пустого поля имени не подтверждён".into())
}
fn execute(
    a: &mut impl Adapter,
    key: &CredentialKey,
    profile: &LoginProfile,
    preferences: LoginPreferences,
    allowed: &impl Fn() -> bool,
    read: impl FnOnce() -> Res<Secret>,
) -> Res<LoginOutcome> {
    let prefs = preferences.normalized();
    if !prefs.remember_password || !allowed() {
        return Ok(LoginOutcome::Cancelled);
    }
    profile.validate(key)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let first = a.observe()?;
    let matches_account =
        profile.matches(&first.frame) || profile.matches_filled_account_focused(&first.frame);
    let empty_account = prefs.auto_login && profile.account_is_empty(&first.frame);
    if (!matches_account && !empty_account) || !profile.blank(&first.frame) {
        return Err("Экран входа или пустое поле пароля не подтверждены".into());
    }
    let identity = first.identity;
    let password_focused =
        profile.matches(&first.frame) && profile.password_visibly_focused(&first.frame);
    let account_focused = empty_account && profile.empty_account_state(&first.frame, true);
    drop(first);
    let active = || !cancelled(allowed, deadline);
    if empty_account {
        if !account_focused {
            a.focus_field(identity, FocusTarget::Account, &active)?;
        }
        verify_empty_account_focus(a, profile, identity, allowed, deadline)?;
        if cancelled(allowed, deadline) {
            return Ok(LoginOutcome::Cancelled);
        }
        let account: Vec<u16> = key.account().encode_utf16().collect();
        a.fill_account(identity, &account, &active)?;
        a.wait(Duration::from_millis(150));
        if cancelled(allowed, deadline) {
            return Ok(LoginOutcome::Cancelled);
        }
        // Clicking the password field removes any account caret/selection.
        // The exact account must match after this click and before reading a secret.
        a.focus_field(identity, FocusTarget::PasswordAfterAccount, &active)?;
    } else if !password_focused {
        a.focus_field(identity, FocusTarget::Password, &active)?;
    }
    let (addressed, blank) = verify_focus(a, profile, identity, allowed, deadline, false)?;
    if !blank {
        return Err("Поле пароля не пустое".into());
    }
    if cancelled(allowed, deadline) {
        return Ok(LoginOutcome::Cancelled);
    }
    let secret = read()?;
    if cancelled(allowed, deadline) {
        return Ok(LoginOutcome::Cancelled);
    }
    // Revalidate after the credential read, immediately before the only fill.
    let (addressed2, blank) = verify_focus(a, profile, identity, allowed, deadline, false)?;
    if !blank || addressed != addressed2 || cancelled(allowed, deadline) {
        return Err("Состояние поля изменилось. Ввод остановлен".into());
    }
    a.fill(identity, &secret.0, addressed2, &active)?;
    drop(secret);
    if cancelled(allowed, deadline) {
        return Ok(LoginOutcome::Cancelled);
    }
    a.wait(Duration::from_millis(150));
    let (_, blank_after) = verify_focus(a, profile, identity, allowed, deadline, true)?;
    if blank_after || cancelled(allowed, deadline) {
        return Err("Заполнение поля не подтверждено".into());
    }
    if !prefs.auto_login {
        return Ok(LoginOutcome::Filled);
    }
    a.submit(identity, &active)?;
    Ok(LoginOutcome::Submitted)
}

/// One invocation makes at most one fill and one submit. Call only after explicit
/// user activation or once for a user-requested game launch.
pub fn run_login(req: &LoginRequest, cancel: &AtomicBool) -> Res<LoginOutcome> {
    run_login_checked(req, cancel, || true)
}
/// Recheck the host's current consent before each sensitive step.
pub fn run_login_checked(
    req: &LoginRequest,
    cancel: &AtomicBool,
    check: impl Fn() -> bool,
) -> Res<LoginOutcome> {
    #[cfg(windows)]
    {
        let allowed = || !cancel.load(Ordering::Acquire) && check();
        req.key.validate()?;
        if req.session.key_digest != req.key.target() {
            return Err("Сессия относится к другому профилю".into());
        }
        if !req.preferences.normalized().remember_password || !allowed() {
            return Ok(LoginOutcome::Cancelled);
        }
        if req.session.attempted.swap(true, Ordering::AcqRel) {
            return Err("Попытка входа уже использована".into());
        }
        req.profile.validate(&req.key)?;
        let mut adapter = win32::WindowsAdapter::new(&req.key, &req.profile, &req.session);
        if !adapter.wait_ready(&allowed, req.preferences.normalized().auto_login)? {
            return Ok(LoginOutcome::Cancelled);
        }
        execute(
            &mut adapter,
            &req.key,
            &req.profile,
            req.preferences,
            &allowed,
            || win32::read(&req.key),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (req, cancel, check);
        Err("Вход доступен только в Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::atomic::AtomicU64};

    struct Fixture {
        key: CredentialKey,
        selection: CalibrationSelection,
        dir: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            static ID: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kikita-login-fixture-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("Wow.exe"), b"synthetic fixture, never executed").unwrap();
            let key = CredentialKey::new(&dir, "login.example.org", "TestAccount").unwrap();
            let r = |x, y, width, height| Rect {
                x,
                y,
                width,
                height,
            };
            let selection = CalibrationSelection {
                anchor1: r(8, 8, 12, 10),
                anchor2: r(35, 8, 12, 10),
                account: r(10, 35, 25, 10),
                server: r(50, 35, 25, 10),
                login: r(105, 80, 20, 12),
                focus: r(80, 50, 8, 8),
                password: r(10, 65, 60, 15),
            };
            Self {
                key,
                selection,
                dir,
            }
        }
        fn frame(&self, focused: bool, caret: bool) -> CalibrationFrame {
            let (w, h) = (160u32, 110u32);
            let mut bgra = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    bgra.extend_from_slice(&[
                        (x % 251) as u8,
                        (y % 251) as u8,
                        ((x * 7 + y * 11) % 251) as u8,
                        0,
                    ]);
                }
            }
            let mut f = CalibrationFrame {
                width: w,
                height: h,
                dpi: 96,
                bgra,
                window: 1,
                process: 42,
            };
            if focused {
                let (x, y) = (self.selection.focus.x, self.selection.focus.y);
                let i = ((y * w + x) * 4) as usize;
                f.bgra[i] ^= 0xff;
            }
            if caret {
                for y in 68..76 {
                    let i = ((y * w + 11) * 4) as usize;
                    f.bgra[i..i + 3].copy_from_slice(&[255, 255, 255]);
                }
            }
            f
        }
        fn profile(&self) -> LoginProfile {
            calibrate(
                &self.key,
                &self.frame(true, false),
                &self.frame(false, false),
                self.selection,
            )
            .unwrap()
        }
        fn account_frame(&self, empty: bool, focused: bool) -> CalibrationFrame {
            let mut frame = self.frame(false, false);
            let r = self.selection.account;
            if empty {
                for y in r.y..r.y + r.height {
                    for x in r.x..r.x + r.width {
                        let i = ((y * frame.width + x) * 4) as usize;
                        frame.bgra[i] ^= 0x55;
                    }
                }
            }
            if focused {
                let i = ((r.y * frame.width + r.x) * 4) as usize;
                frame.bgra[i] ^= 0xff;
            }
            frame
        }
        fn full_profile(&self) -> LoginProfile {
            calibrate_with_empty_account(
                &self.key,
                &self.frame(true, false),
                &self.account_frame(false, true),
                &self.account_frame(true, true),
                &self.account_frame(true, false),
                self.selection,
            )
            .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[derive(Clone, Copy)]
    enum Fault {
        None,
        Account,
        Server,
        Anchor,
        Resize,
        Dpi,
        Window,
        Focus,
        Nonblank,
    }
    struct Fake<'a> {
        fixture: &'a Fixture,
        fault: Fault,
        fault_at: usize,
        observations: usize,
        fills: usize,
        submits: usize,
        filled: bool,
        fail_fill: bool,
        account_empty: bool,
        account_focused: bool,
        password_focused: bool,
        account_fills: usize,
        focus_calls: usize,
        deny_focus: bool,
        wrong_after_account: bool,
        revoke_after_account: Option<&'a AtomicBool>,
    }
    impl<'a> Fake<'a> {
        fn new(fixture: &'a Fixture) -> Self {
            Self {
                fixture,
                fault: Fault::None,
                fault_at: usize::MAX,
                observations: 0,
                fills: 0,
                submits: 0,
                filled: false,
                fail_fill: false,
                account_empty: false,
                account_focused: false,
                password_focused: true,
                account_fills: 0,
                focus_calls: 0,
                deny_focus: false,
                wrong_after_account: false,
                revoke_after_account: None,
            }
        }
        fn damage(&mut self, fault: Fault, at: usize) {
            self.fault = fault;
            self.fault_at = at;
        }
    }
    impl Adapter for Fake<'_> {
        fn observe(&mut self) -> Res<Observation> {
            self.observations += 1;
            let mut frame = if self.account_empty || self.account_focused {
                self.fixture
                    .account_frame(self.account_empty, self.account_focused)
            } else {
                self.fixture.frame(self.password_focused, false)
            };
            let mut identity = WindowIdentity {
                window: 1,
                process: 42,
            };
            let pixel = |f: &mut CalibrationFrame, r: Rect| {
                let i = ((r.y * f.width + r.x) * 4) as usize;
                f.bgra[i] ^= 0xff;
            };
            if self.filled {
                pixel(&mut frame, self.fixture.selection.password);
                // The native login button may become enabled after filling.
                pixel(&mut frame, self.fixture.selection.login);
            }
            if self.wrong_after_account && self.account_fills > 0 && !self.account_focused {
                pixel(&mut frame, self.fixture.selection.account);
            }
            if self.observations >= self.fault_at {
                match self.fault {
                    Fault::None => {}
                    Fault::Account => pixel(&mut frame, self.fixture.selection.account),
                    Fault::Server => pixel(&mut frame, self.fixture.selection.server),
                    Fault::Anchor => pixel(&mut frame, self.fixture.selection.anchor1),
                    Fault::Resize => frame.width += 1,
                    Fault::Dpi => frame.dpi = 144,
                    Fault::Window => identity.window = 2,
                    Fault::Focus => pixel(&mut frame, self.fixture.selection.focus),
                    Fault::Nonblank => pixel(&mut frame, self.fixture.selection.password),
                }
            }
            Ok(Observation { frame, identity })
        }
        fn wait(&mut self, _: Duration) {}
        fn focus_field(
            &mut self,
            _: WindowIdentity,
            target: FocusTarget,
            allowed: &impl Fn() -> bool,
        ) -> Res<()> {
            if !allowed() || self.deny_focus {
                return Err("synthetic focus denied".into());
            }
            self.focus_calls += 1;
            match target {
                FocusTarget::Account => {
                    self.account_focused = true;
                    self.password_focused = false;
                }
                FocusTarget::Password | FocusTarget::PasswordAfterAccount => {
                    self.account_focused = false;
                    self.password_focused = true;
                }
            }
            Ok(())
        }
        fn fill_account(
            &mut self,
            _: WindowIdentity,
            account: &[u16],
            allowed: &impl Fn() -> bool,
        ) -> Res<()> {
            assert!(allowed());
            assert!(self.account_empty && self.account_focused);
            assert_eq!(
                String::from_utf16(account).unwrap(),
                self.fixture.key.account()
            );
            self.account_fills += 1;
            self.account_empty = false;
            if let Some(consent) = self.revoke_after_account {
                consent.store(false, Ordering::Release);
            }
            Ok(())
        }
        fn fill(
            &mut self,
            _: WindowIdentity,
            _: &[u16],
            _: bool,
            allowed: &impl Fn() -> bool,
        ) -> Res<()> {
            assert!(allowed());
            self.fills += 1;
            if self.fail_fill {
                return Err("synthetic input failure".into());
            }
            self.filled = true;
            Ok(())
        }
        fn submit(&mut self, _: WindowIdentity, allowed: &impl Fn() -> bool) -> Res<()> {
            assert!(allowed());
            self.submits += 1;
            Ok(())
        }
    }
    fn prefs(auto: bool) -> LoginPreferences {
        LoginPreferences {
            remember_password: true,
            auto_login: auto,
        }
    }
    fn secret() -> Res<Secret> {
        Ok(Secret(vec![65, 66]))
    }
    #[test]
    fn automatic_login_fills_only_calibrated_empty_account_then_password() {
        let f = Fixture::new();
        let p = f.full_profile();
        let mut a = Fake::new(&f);
        a.account_empty = true;
        a.password_focused = false;
        assert_eq!(
            execute(&mut a, &f.key, &p, prefs(true), &|| true, secret).unwrap(),
            LoginOutcome::Submitted
        );
        assert_eq!(
            (a.account_fills, a.fills, a.submits, a.focus_calls),
            (1, 1, 1, 2)
        );
        let mut a = Fake::new(&f);
        a.account_empty = true;
        a.password_focused = false;
        assert!(
            execute(&mut a, &f.key, &p, prefs(false), &|| true, || panic!(
                "no password read"
            ))
            .is_err()
        );
        assert_eq!(
            (a.account_fills, a.fills, a.submits, a.focus_calls),
            (0, 0, 0, 0)
        );
    }
    #[test]
    fn account_mismatch_focus_denial_and_revocation_never_release_password() {
        let f = Fixture::new();
        let p = f.full_profile();
        let mut a = Fake::new(&f);
        a.account_empty = true;
        a.wrong_after_account = true;
        assert!(
            execute(&mut a, &f.key, &p, prefs(true), &|| true, || panic!(
                "no password read"
            ))
            .is_err()
        );
        assert_eq!((a.account_fills, a.fills, a.submits), (1, 0, 0));
        let mut a = Fake::new(&f);
        a.password_focused = false;
        a.deny_focus = true;
        assert!(
            execute(&mut a, &f.key, &p, prefs(true), &|| true, || panic!(
                "no password read"
            ))
            .is_err()
        );
        assert_eq!((a.fills, a.submits), (0, 0));
        let consent = AtomicBool::new(true);
        let mut a = Fake::new(&f);
        a.account_empty = true;
        a.revoke_after_account = Some(&consent);
        assert!(matches!(
            execute(
                &mut a,
                &f.key,
                &p,
                prefs(true),
                &|| consent.load(Ordering::Acquire),
                || panic!("no password read")
            ),
            Ok(LoginOutcome::Cancelled) | Err(_)
        ));
        assert_eq!((a.account_fills, a.fills, a.submits), (1, 0, 0));
    }
    #[test]
    fn filled_account_with_focus_is_only_used_to_refocus_password() {
        let f = Fixture::new();
        let p = f.full_profile();
        let mut a = Fake::new(&f);
        a.password_focused = false;
        a.account_focused = true;
        assert_eq!(
            execute(&mut a, &f.key, &p, prefs(true), &|| true, secret).unwrap(),
            LoginOutcome::Submitted
        );
        assert_eq!(
            (a.account_fills, a.fills, a.submits, a.focus_calls),
            (0, 1, 1, 1)
        );
        assert_eq!(f.key.account(), "TestAccount");
    }

    #[test]
    fn calibration_rejects_overlaps_ambiguous_focus_and_changed_markers() {
        let f = Fixture::new();
        let mut selection = f.selection;
        selection.account = selection.password;
        assert!(
            calibrate(
                &f.key,
                &f.frame(true, false),
                &f.frame(false, false),
                selection
            )
            .is_err()
        );
        selection = f.selection;
        selection.focus = Rect::default();
        assert!(
            calibrate(
                &f.key,
                &f.frame(false, false),
                &f.frame(false, false),
                selection
            )
            .is_err()
        );
        let mut changed = f.frame(false, false);
        let i = ((f.selection.account.y * changed.width + f.selection.account.x) * 4) as usize;
        changed.bgra[i] ^= 1;
        assert!(calibrate(&f.key, &f.frame(true, false), &changed, f.selection).is_err());
        let mut malformed = f.frame(true, false);
        malformed.bgra.pop();
        assert!(calibrate(&f.key, &malformed, &f.frame(false, false), f.selection).is_err());
    }
    #[test]
    fn calibration_rejects_solid_or_black_anchors() {
        let f = Fixture::new();
        let mut a = f.frame(true, false);
        let mut b = f.frame(false, false);
        let r = f.selection.anchor1;
        for frame in [&mut a, &mut b] {
            for y in r.y..r.y + r.height {
                for x in r.x..r.x + r.width {
                    let i = ((y * frame.width + x) * 4) as usize;
                    frame.bgra[i..i + 3].fill(0);
                }
            }
        }
        assert!(calibrate(&f.key, &a, &b, f.selection).is_err());
    }
    #[test]
    fn caret_must_be_visible_in_the_last_frame() {
        let f = Fixture::new();
        let mut selection = f.selection;
        selection.focus = Rect::default();
        let on = f.frame(false, true);
        let off = f.frame(false, false);
        let p = calibrate(&f.key, &on, &off, selection).unwrap();
        assert!(focus_evidence(&p, &off, &on));
        assert!(!focus_evidence(&p, &on, &off));
        assert!(p.blank(&on) && p.blank(&off));
    }
    #[test]
    fn one_fill_and_optional_one_submit() {
        let f = Fixture::new();
        let p = f.profile();
        for auto in [false, true] {
            let mut a = Fake::new(&f);
            let result = execute(&mut a, &f.key, &p, prefs(auto), &|| true, secret).unwrap();
            assert_eq!(
                result,
                if auto {
                    LoginOutcome::Submitted
                } else {
                    LoginOutcome::Filled
                }
            );
            assert_eq!(a.fills, 1);
            assert_eq!(a.submits, usize::from(auto));
        }
    }
    #[test]
    fn unsafe_screens_are_rejected_before_reading_secrets() {
        let f = Fixture::new();
        let p = f.profile();
        for fault in [
            Fault::Account,
            Fault::Server,
            Fault::Anchor,
            Fault::Resize,
            Fault::Dpi,
            Fault::Window,
            Fault::Focus,
            Fault::Nonblank,
        ] {
            let mut a = Fake::new(&f);
            a.damage(fault, if matches!(fault, Fault::Window) { 2 } else { 1 });
            let result = execute(&mut a, &f.key, &p, prefs(true), &|| true, || {
                panic!("must not read credentials")
            });
            assert!(result.is_err());
            assert_eq!(a.fills, 0);
            assert_eq!(a.submits, 0);
        }
    }
    #[test]
    fn changes_after_read_or_fill_stop_the_next_action() {
        let f = Fixture::new();
        let p = f.profile();
        for fault in [
            Fault::Account,
            Fault::Server,
            Fault::Anchor,
            Fault::Resize,
            Fault::Dpi,
            Fault::Window,
            Fault::Focus,
        ] {
            let mut a = Fake::new(&f);
            a.damage(fault, 3);
            assert!(execute(&mut a, &f.key, &p, prefs(true), &|| true, secret).is_err());
            assert_eq!(a.fills, 0);
            assert_eq!(a.submits, 0);
            let mut a = Fake::new(&f);
            a.damage(fault, 4);
            assert!(execute(&mut a, &f.key, &p, prefs(true), &|| true, secret).is_err());
            assert_eq!(a.fills, 1);
            assert_eq!(a.submits, 0);
        }
    }
    #[test]
    fn revocation_and_failures_never_retry_or_submit() {
        let f = Fixture::new();
        let p = f.profile();
        let consent = AtomicBool::new(true);
        let mut a = Fake::new(&f);
        let _ = execute(
            &mut a,
            &f.key,
            &p,
            prefs(true),
            &|| consent.load(Ordering::Acquire),
            || {
                consent.store(false, Ordering::Release);
                secret()
            },
        );
        assert_eq!(a.fills, 0);
        assert_eq!(a.submits, 0);
        let mut a = Fake::new(&f);
        a.fail_fill = true;
        assert!(execute(&mut a, &f.key, &p, prefs(true), &|| true, secret).is_err());
        assert_eq!(a.fills, 1);
        assert_eq!(a.submits, 0);
        let mut a = Fake::new(&f);
        assert_eq!(
            execute(
                &mut a,
                &f.key,
                &p,
                LoginPreferences {
                    remember_password: false,
                    auto_login: true
                },
                &|| true,
                || panic!("no read")
            )
            .unwrap(),
            LoginOutcome::Cancelled
        );
        assert_eq!(a.observations, 0);
    }
    #[test]
    fn serialized_profiles_contain_no_pixels_or_password_and_are_bound_to_key() {
        let f = Fixture::new();
        let p = f.profile();
        let json = serde_json::to_string(&p).unwrap();
        let p2: LoginProfile = serde_json::from_str(&json).unwrap();
        assert!(p2.validate(&f.key).is_ok());
        let mut other = f.key.clone();
        other.account = "other".into();
        assert!(p2.validate(&other).is_err());
        let mut bad = p2.clone();
        bad.focus = Rect::default();
        assert!(bad.validate(&f.key).is_err());
        let mut bad = p2;
        bad.hashes[1] = bad.hashes[0].clone();
        assert!(bad.validate(&f.key).is_err());
        assert!(!json.contains("TestAccount"));
        assert!(!json.contains("login.example.org"));
    }
    #[test]
    fn normalized_identity_and_preference_invariants() {
        assert_eq!(
            normalize_server(" LOGIN.Example.Org ").unwrap(),
            "login.example.org"
        );
        assert!(normalize_server("example.org other").is_err());
        assert!(normalize_account("bad\naccount").is_err());
        assert!(
            !LoginPreferences {
                remember_password: false,
                auto_login: true
            }
            .normalized()
            .auto_login
        );
    }
}

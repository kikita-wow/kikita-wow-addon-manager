//! Пароль в памяти и хранилище паролей.

use std::sync::atomic::{Ordering, compiler_fence};

use crate::error::Res;

/// Общий префикс записей хранилища (тот же, что в программе 0.4.2).
pub const VAULT_PREFIX: &str = "KikitaWoW/AdvancedLogin/v1/";

/// Затирает память так, чтобы компилятор не выбросил запись.
pub(crate) fn wipe<T: Copy>(data: &mut [T]) {
    let p = data.as_mut_ptr().cast::<u8>();
    for i in 0..std::mem::size_of_val(data) {
        // SAFETY: i в пределах среза; T — простые данные, нули допустимы для них всех здесь.
        unsafe { std::ptr::write_volatile(p.add(i), 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Пароль (UTF-16). Не копируется, не сериализуется, стирается при уничтожении.
pub struct Secret(Vec<u16>);

impl Secret {
    /// Забирает строку и затирает её. Окну следует так же стереть своё поле ввода.
    pub fn from_string(text: String) -> Self {
        let mut bytes = text.into_bytes();
        // Точный запас: без перевыделений не остаётся копий.
        let mut units = Vec::with_capacity(bytes.len());
        if let Ok(text) = std::str::from_utf8(&bytes) {
            units.extend(text.encode_utf16());
        }
        wipe(&mut bytes);
        Self(units)
    }
    pub fn from_utf16(units: Vec<u16>) -> Self {
        Self(units)
    }
    /// Только для передачи в хранилище и в поле игры.
    pub fn expose(&self) -> &[u16] {
        &self.0
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn valid(&self) -> bool {
        !self.0.is_empty()
            && self.0.len() <= 256
            && char::decode_utf16(self.0.iter().copied()).all(|c| c.is_ok_and(|c| !c.is_control()))
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Единственное место, где пароль хранится постоянно.
/// Реализация не должна писать пароль никуда, кроме диспетчера паролей.
pub trait Vault: Send + Sync {
    fn save(&self, target: &str, user: &str, secret: &Secret) -> Res<()>;
    fn read(&self, target: &str) -> Res<Secret>;
    /// Отсутствие записи — успех.
    fn delete(&self, target: &str) -> Res<()>;
    /// Имена записей с префиксом [`VAULT_PREFIX`].
    fn list(&self) -> Res<Vec<String>>;
}

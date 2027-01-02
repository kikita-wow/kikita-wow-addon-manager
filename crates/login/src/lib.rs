//! Вход в игру по сохранённому профилю (Advanced Login) без окна.
//!
//! Текстов для игрока нет: этапы и ошибки — коды. Пароль живёт только в диспетчере
//! паролей системы ([`Vault`]). Файлы клиента только читаются.

// Вне Windows окна игры нет: большая часть порядка входа там не вызывается.
#![cfg_attr(not(windows), allow(dead_code))]

mod backend;
mod client;
mod consent;
mod error;
mod flow;
mod gamefiles;
mod identity;
mod realmlist;
pub mod removal;
mod secret;
mod service;
mod store;
#[cfg(windows)]
mod windows;

use std::sync::Arc;

pub use client::Game;
pub use consent::Preferences;
pub use error::ErrorCode;
pub use flow::LoginOutcome;
pub use secret::{Secret, VAULT_PREFIX, Vault};
pub use service::{Command, Done, Event, Host, Listed, ProfileInfo, Service, Stage, Status};

/// Диспетчер паролей системы (для [`removal`]). Вне Windows отвечает «недоступно».
pub fn system_vault() -> Arc<dyn Vault> {
    #[cfg(windows)]
    {
        Arc::new(windows::CredentialManager)
    }
    #[cfg(not(windows))]
    {
        Arc::new(unavailable::Unavailable)
    }
}

fn system_backend() -> Arc<dyn backend::Backend> {
    #[cfg(windows)]
    {
        Arc::new(windows::WindowsBackend)
    }
    #[cfg(not(windows))]
    {
        Arc::new(unavailable::Unavailable)
    }
}

#[cfg(not(windows))]
mod unavailable;

//! Клиент игры на диске: описание клиентов, поиск, проверка запуска, установка и удаление аддонов.
//!
//! Тексты для игрока здесь не создаются: ошибки и состояния — это данные.

#![deny(clippy::unwrap_used, clippy::expect_used)]

mod archive;
pub mod client;
pub mod detect;
mod error;
pub mod fsops;
pub mod install;
pub mod platform;
mod preserve;
pub mod running;
pub mod search;
pub mod settings;
pub mod uninstall;

pub use archive::{AddonSpec, Limits, toc_version};
pub use client::{CLIENTS, Client, LEGACY_ID};
pub use error::{ArchiveError, Error};
pub use install::{AddonState, Installed, Installer, Recovered, Request, Retry};
pub use preserve::{Check, Preserved};

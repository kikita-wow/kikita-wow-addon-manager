//! Модель состояния без UI. Внешний мир — только за трейтом `env::Environment`.

pub mod autostart;
pub mod cases;
pub mod data;
pub mod env;
pub mod i18n;
pub mod login;
pub mod present;
pub mod progress;
pub mod real;
pub mod report;
pub mod sim;
pub mod speech;
pub mod store;

#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_login;

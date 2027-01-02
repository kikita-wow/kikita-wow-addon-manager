//! Платформы без поддержки входа: всё отвечает «недоступно».

use std::path::Path;

use crate::backend::{Backend, LoginJob};
use crate::client::Game;
use crate::error::{ErrorCode as E, Res};
use crate::flow::LoginOutcome;
use crate::identity::CredentialKey;
use crate::secret::{Secret, Vault};

pub(crate) struct Unavailable;

impl Vault for Unavailable {
    fn save(&self, _: &str, _: &str, _: &Secret) -> Res<()> {
        Err(E::Unavailable)
    }
    fn read(&self, _: &str) -> Res<Secret> {
        Err(E::Unavailable)
    }
    fn delete(&self, _: &str) -> Res<()> {
        Err(E::Unavailable)
    }
    fn list(&self) -> Res<Vec<String>> {
        Err(E::Unavailable)
    }
}

impl Backend for Unavailable {
    fn available(&self) -> bool {
        false
    }
    fn verify_server(&self, _: &Game, _: &CredentialKey) -> Res<()> {
        Err(E::Unavailable)
    }
    fn launch(&self, _: &Game, _: &Path) -> Res<()> {
        Err(E::Unavailable)
    }
    fn login(&self, _: LoginJob<'_>) -> Res<LoginOutcome> {
        Err(E::Unavailable)
    }
}

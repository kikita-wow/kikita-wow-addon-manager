//! Windows: окно игры, ввод в это окно и Credential Manager.

mod adapter;
mod vault;

use std::path::Path;

use kikita_game::platform::System;
use kikita_game::running::{RunState, run_state};

use crate::backend::{Backend, LoginJob};
use crate::client::{Game, launch_error, rules};
use crate::error::{ErrorCode as E, Res};
use crate::flow::{LoginOutcome, execute};
use crate::identity::CredentialKey;
use crate::realmlist::verify_endpoint;
use crate::service::Stage;

pub(crate) use vault::CredentialManager;

pub(crate) struct WindowsBackend;

fn not_running(game: &Game) -> Res<()> {
    let (client, _) = rules(&game.client)?;
    match run_state(&System, client, &game.dir) {
        RunState::NotRunning => Ok(()),
        _ => Err(E::GameAlreadyRunning),
    }
}

impl Backend for WindowsBackend {
    fn available(&self) -> bool {
        true
    }
    fn verify_server(&self, game: &Game, key: &CredentialKey) -> Res<()> {
        verify_endpoint(rules(&game.client)?.0, key, None)
    }
    fn launch(&self, game: &Game, game_exe: &Path) -> Res<()> {
        not_running(game)?;
        std::process::Command::new(game_exe)
            .current_dir(&game.dir)
            .spawn()
            .map(|_| ())
            .map_err(launch_error)
    }
    fn login(&self, job: LoginJob<'_>) -> Res<LoginOutcome> {
        let (client, login) = rules(&job.game.client)?;
        job.key.validate()?;
        not_running(job.game)?;
        if !(job.allowed)() {
            return Ok(LoginOutcome::Cancelled);
        }
        (job.stage)(Stage::Launching);
        let mut window = adapter::GameWindow::launch(client, login, job.key)?;
        (job.stage)(Stage::WaitingLoginScreen);
        execute(
            &mut window,
            job.key.account(),
            job.shown,
            job.submit,
            job.allowed,
            &|| (job.stage)(Stage::Entering),
            || job.read_secret(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamefiles::Config;
    use crate::secret::Secret;

    /// Настоящая игра: поля заполняются вымышленным паролем, вход НЕ отправляется.
    /// Запуск вручную: KIKITA_LIVE_GAME, KIKITA_LIVE_SERVER, KIKITA_LIVE_ACCOUNT.
    #[test]
    #[ignore = "открывает настоящую игру"]
    fn live_fill_without_submit() {
        let var = |name: &str| std::env::var(name).unwrap();
        let game = Game {
            dir: var("KIKITA_LIVE_GAME").into(),
            client: kikita_game::LEGACY_ID.into(),
        };
        let (client, login) = rules(&game.client).unwrap();
        let exe = crate::client::find_exe(&game).unwrap();
        let account = var("KIKITA_LIVE_ACCOUNT");
        let key = CredentialKey::new(&exe, &var("KIKITA_LIVE_SERVER"), &account).unwrap();
        not_running(&game).unwrap();
        let shown = Config::read(login, key.game()).unwrap().account;
        let mut window = adapter::GameWindow::launch(client, login, &key).unwrap();
        let start = std::time::Instant::now();
        let done = execute(
            &mut window,
            key.account(),
            shown.as_deref(),
            false,
            &|| true,
            &|| println!("экран готов: {:?}", start.elapsed()),
            || Ok(Secret::from_string("fictional-15-ch".into())),
        );
        println!("{done:?} за {:?}", start.elapsed());
        assert_eq!(done, Ok(LoginOutcome::Filled));
    }
}

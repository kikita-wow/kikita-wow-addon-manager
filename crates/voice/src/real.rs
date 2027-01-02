//! Подключение к настоящему Voice и к сети.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kikita_game::platform::System;
use kikita_net::{http, models};
use kikita_wow_voice_input::app::{Host, Signal as Inner};
use kikita_wow_voice_input::config::{self, Config};
use kikita_wow_voice_input::platform::{self, RunningGame};
use kikita_wow_voice_input::runtime::{self, Runtime};
use kikita_wow_voice_input::{game, log, models as voice_models};

use crate::{Backend, Cancel, ErrorCode, Model, Progress, Session, Signal, Signals, games};

const CATALOG: &str = include_str!("../../../vendor/voice/src/models.json");

pub struct Real {
    games: Vec<PathBuf>,
    catalog: Vec<Model>,
}

impl Real {
    pub fn new(home: PathBuf, games: Vec<PathBuf>) -> Self {
        let _ = std::fs::create_dir_all(&home);
        config::set_home(Some(home));
        Self {
            games,
            // Тот же файл, по которому Voice ищет набор; разбор проверен тестом.
            catalog: models::Catalog::parse(CATALOG).map_or_else(|_| Vec::new(), |c| c.models),
        }
    }

    fn settings(&self) -> Result<Config, ErrorCode> {
        let mut settings = Config::load_checked().map_err(|e| failed(ErrorCode::Settings, &e))?;
        if settings.stamp == 0 && !config::home().join("config.json").exists() {
            settings.guess_lang(&self.games);
        }
        Ok(settings)
    }
}

fn failed(code: ErrorCode, detail: &str) -> ErrorCode {
    log(detail);
    code
}

impl Backend for Real {
    fn supported(&self) -> bool {
        true
    }

    fn other_running(&self) -> bool {
        runtime::another_instance_running()
    }

    fn language(&self) -> Result<String, ErrorCode> {
        Ok(self.settings()?.lang)
    }

    fn save_language(&self, language: &str) -> Result<(), ErrorCode> {
        let mut settings = self.settings()?;
        settings.lang = language.into();
        runtime::save_stopped_settings(settings).map_err(|e| failed(ErrorCode::Settings, &e))
    }

    fn reset_settings(&self) -> Result<(), ErrorCode> {
        /* stamp 0: настройки другой игры с Voice, если она есть, останутся главнее */
        let mut settings = Config::default();
        settings.guess_lang(&self.games);
        settings.save().map_err(|e| failed(ErrorCode::Settings, &e))
    }

    fn model(&self, language: &str) -> Option<Model> {
        let key = voice_models::set_for(language).ok()?.key();
        let same = |m: &&Model| format!("{}-{}", m.id, m.version) == key;
        self.catalog.iter().find(same).cloned()
    }

    fn models(&self) -> Vec<Model> {
        self.catalog.clone()
    }

    fn languages(&self) -> Vec<(String, String)> {
        voice_models::languages()
            .into_iter()
            .map(|(code, name)| (code.into(), name.into()))
            .collect()
    }

    fn download(
        &self,
        model: &Model,
        root: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<(), kikita_net::Error> {
        let client = http::Client::new(http::Config {
            hosts: models::host_policy(),
            free_space: Some(Arc::new(|dir: &Path| {
                use kikita_game::platform::Platform;
                System.free_space(dir).ok()
            })),
            ..Default::default()
        });
        models::install(&client, model, root, cancel, progress).map(|_| ())
    }

    fn start(&self, signals: Signals) -> Result<Box<dyn Session>, ErrorCode> {
        let signals: Arc<std::sync::Mutex<Signals>> = Arc::new(std::sync::Mutex::new(signals));
        let send = move |signal| {
            if let Ok(signals) = signals.lock() {
                signals(signal);
            }
        };
        let host = Host {
            find: finder(self.games.clone(), send.clone()),
            signal: Box::new(move |signal| {
                send(match signal {
                    Inner::Game { dir, elevated } => Signal::Game { dir, elevated },
                    Inner::GameClosed => Signal::GameClosed,
                    Inner::Recording(on) => Signal::Recording(on),
                    Inner::ModelMissing(l) => Signal::ModelMissing(l),
                    Inner::ModelReady(l) => Signal::ModelReady(l),
                    Inner::ModelBroken(l) => Signal::ModelBroken(l),
                    Inner::Microphone => Signal::Microphone,
                    Inner::Silent => Signal::Silent,
                    Inner::Speech => Signal::Speech,
                    Inner::Delivery => Signal::Delivery,
                    Inner::Hotkeys => Signal::Hotkeys,
                })
            }),
        };
        match Runtime::start_hosted(&self.games, host) {
            Ok(runtime) => Ok(Box::new(Running(runtime))),
            Err(e) if runtime::another_instance_running() => {
                Err(failed(ErrorCode::OldProgramRunning, &e))
            }
            Err(e) => Err(failed(ErrorCode::StartFailed, &e)),
        }
    }
}

/// Описание аддона, с которым собран этот Voice.
const ADDON_TOC: &str =
    include_str!("../../../vendor/voice/addon/KikitaWoWVoiceInput/KikitaWoWVoiceInput.toc");

fn toc_field<'a>(toc: &'a str, name: &str) -> Option<&'a str> {
    toc.lines().find_map(|line| {
        let (key, value) = line.strip_prefix("##")?.split_once(':')?;
        (key.trim() == name).then(|| value.trim())
    })
}

/// Подходит ли аддон в папке игры. Аддон и программа выходят по отдельности, поэтому
/// сравниваются не файлы, а кто он и какой у него формат обмена настройками.
fn compatible(dir: &Path) -> bool {
    let addon = game::addon_dir(dir);
    let Some(folder) = addon.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Ok(toc) = std::fs::read(addon.join(format!("{folder}.toc"))) else {
        return false;
    };
    let toc = String::from_utf8_lossy(&toc);
    let toc = toc.trim_start_matches('\u{feff}');
    ["X-Kikita-ID", "X-Kikita-Settings-Version"]
        .iter()
        .all(|name| toc_field(toc, name).is_some_and(|v| Some(v) == toc_field(ADDON_TOC, name)))
}

/// Ищет запущенную игру с аддоном Voice; о старом аддоне сообщает один раз.
fn finder(
    known: Vec<PathBuf>,
    send: impl Fn(Signal) + Send + 'static,
) -> Box<dyn FnMut() -> Option<RunningGame> + Send> {
    let mut current = None;
    let outdated: RefCell<HashSet<PathBuf>> = RefCell::default();
    Box::new(move || {
        let found = games::running(&System, &known, &|_, dir| {
            if compatible(dir) {
                outdated.borrow_mut().remove(dir);
                return true;
            }
            /* игра без аддона совсем — тоже повод сообщить игроку */
            let game_here = game::addon_dir(dir).is_dir() || game::is_client(dir);
            if game_here && outdated.borrow_mut().insert(dir.to_path_buf()) {
                send(Signal::AddonOutdated(dir.to_path_buf()));
            }
            false
        });
        let chosen = games::choose(found, current, &platform::game_has_focus);
        current = chosen.as_ref().map(|g| g.pid);
        chosen.map(|g| RunningGame {
            pid: g.pid,
            elevated: platform::process_elevated(g.pid),
            dir: g.dir,
        })
    })
}

struct Running(Runtime);

impl Session for Running {
    fn alive(&self) -> bool {
        self.0.is_running()
    }

    fn language(&self) -> String {
        self.0.settings().lang
    }

    fn set_language(&mut self, language: &str) -> Result<(), ErrorCode> {
        let mut settings = self.0.settings();
        settings.lang = language.into();
        self.0
            .update_settings(settings)
            .map_err(|e| failed(ErrorCode::Settings, &e))
    }

    fn models_changed(&self) {
        self.0.models_changed();
    }

    fn stop(self: Box<Self>) -> bool {
        self.0.stop().map_err(|e| log(&e)).is_ok()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn every_offered_language_has_a_downloadable_set() {
        let real = Real {
            games: Vec::new(),
            catalog: models::Catalog::parse(CATALOG).map_or_else(|_| Vec::new(), |c| c.models),
        };
        let languages = voice_models::languages();
        assert!(!languages.is_empty());
        for (language, _) in languages {
            assert!(real.model(language).is_some(), "{language}");
        }
        assert!(real.model("de").is_none());
    }

    #[test]
    fn another_release_of_the_addon_is_compatible() {
        let root = std::env::temp_dir().join(format!("kikita-voice-toc-{}", std::process::id()));
        let addon = game::addon_dir(&root);
        let toc = addon.join("KikitaWoWVoiceInput.toc");
        std::fs::create_dir_all(&addon).unwrap();
        assert!(!compatible(&root), "аддона нет");
        let other = |from: &str, to: &str| {
            let text = ADDON_TOC.replace(from, to);
            assert_ne!(text, ADDON_TOC, "{from}");
            std::fs::write(&toc, text).unwrap();
        };
        /* другой выпуск: иной номер и состав файлов */
        let version = toc_field(ADDON_TOC, "Version").unwrap();
        other(&format!("Version: {version}"), "Version: 99.0.0");
        assert!(compatible(&root));
        assert!(!game::is_installed(&root), "файлы при этом другие");
        std::fs::write(&toc, format!("\u{feff}{}", ADDON_TOC.replace('\n', "\r\n"))).unwrap();
        assert!(compatible(&root), "BOM и CRLF");
        let settings = toc_field(ADDON_TOC, "X-Kikita-Settings-Version").unwrap();
        other(
            &format!("Settings-Version: {settings}"),
            "Settings-Version: 1",
        );
        assert!(!compatible(&root), "старый обмен настройками");
        other("X-Kikita-ID: voice-input", "X-Kikita-ID: other");
        assert!(!compatible(&root), "чужой аддон");
        std::fs::remove_dir_all(&root).unwrap();
    }
}

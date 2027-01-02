//! Подписанный каталог, самообновление и очередь на диске. Всё это выключено, пока в
//! `sources.json` нет открытого ключа.

use kikita_net::queue::{Item as QueueItem, Queue};
use kikita_net::selfupdate::{self, ProgramRelease, UpdateError, Updater};
use kikita_net::versions::{self, CatalogError, Kind, Settings as Sources, TrustedKeys, Verified};

use super::*;
use crate::model::env::{Offer, ProgramEvent};
use crate::relaunch;

/// Запись программы в каталоге.
pub const PROGRAM_ID: &str = "kikita-wow-addon-manager";
/// Последний принятый каталог и очередь на время перезапуска.
pub(super) const VERSIONS: &str = "versions.json";
pub(super) const UPDATE_QUEUE: &str = "update-queue.json";

pub struct ProgramSetup {
    pub sources: Sources,
    /// Замена собственного EXE; `None` — только каталог аддонов.
    pub updater: Option<Updater>,
    /// Нынешняя версия программы.
    pub version: String,
    /// С какими аргументами открыться после перезапуска.
    pub args: Vec<String>,
}

impl ProgramSetup {
    /// Без ключей и замены: аддоны идут через API.
    #[cfg(test)]
    pub fn off() -> ProgramSetup {
        ProgramSetup {
            sources: Sources::default(),
            updater: None,
            version: env!("CARGO_PKG_VERSION").into(),
            args: Vec::new(),
        }
    }
}

pub(super) struct ProgramState {
    keys: Option<TrustedKeys>,
    sources: Sources,
    updater: Option<Updater>,
    pub version: String,
    args: Vec<String>,
    verified: Mutex<Option<Verified>>,
    release: Mutex<Option<ProgramRelease>>,
}

impl ProgramState {
    pub fn new(setup: ProgramSetup, data: &Path) -> ProgramState {
        /* испорченный ключ выключает каталог, а не программу */
        let keys = TrustedKeys::parse(&setup.sources.keys).ok().flatten();
        let verified = keys.as_ref().and_then(|keys| {
            versions::Store {
                path: data.join(VERSIONS),
            }
            .load(keys, setup.sources.min_serial)
        });
        ProgramState {
            keys,
            sources: setup.sources,
            updater: setup.updater,
            version: setup.version,
            args: setup.args,
            verified: Mutex::new(verified),
            release: Mutex::default(),
        }
    }

    pub fn signed(&self) -> bool {
        self.keys.is_some()
    }

    pub fn api_fallback(&self) -> bool {
        !self.signed() || self.sources.api_fallback
    }

    /// Причина отзыва установленного аддона по последнему принятому каталогу.
    pub fn revocation(&self, folder: &str, version: &str) -> Option<versions::Text> {
        lock(&self.verified)
            .as_ref()?
            .revocation(Kind::Addon, folder, version)
            .cloned()
    }
}

fn failure(error: &UpdateError) -> &'static str {
    match error {
        UpdateError::ReadOnly => "program.err.read-only",
        UpdateError::Busy => "program.err.busy",
        UpdateError::NoSpace => "program.err.no-space",
        UpdateError::FileBlocked { .. } => "program.err.blocked",
        UpdateError::Broken => "program.err.broken",
        UpdateError::TooOld { .. } => "program.err.too-old",
        UpdateError::Download(_) => "program.err.net",
        UpdateError::Revoked { .. } | UpdateError::NotNewer | UpdateError::Disk(_) => {
            "program.err.generic"
        }
    }
}

impl Core {
    fn program_send(&self, event: ProgramEvent) {
        self.out.send(Event::Program(event));
    }

    /// Свежий или сохранённый каталог и то, что он говорит о программе. `None` — ключа
    /// нет.
    pub(super) fn catalog_refresh(
        &self,
        cancel: &Cancel,
    ) -> Option<(Option<Verified>, Option<CatalogError>)> {
        let state = &self.program;
        let keys = state.keys.as_ref()?;
        let store = versions::Store {
            path: self.data.join(VERSIONS),
        };
        let refreshed = versions::refresh(&self.net, keys, &state.sources, &store, cancel);
        if let Some(problem) = &refreshed.problem {
            self.out.log(format!("catalog: {problem}"));
        }
        if let Some(catalog) = &refreshed.catalog {
            *lock(&state.verified) = Some(catalog.clone());
            self.offer(catalog);
        }
        Some((refreshed.catalog, refreshed.problem))
    }

    fn offer(&self, catalog: &Verified) {
        let state = &self.program;
        let Some(updater) = &state.updater else {
            return;
        };
        let platform = selfupdate::platform();
        let current = state.version.as_str();
        let offer = |to: &str, too_old| Offer {
            from: current.into(),
            to: to.into(),
            failed: updater.failed_version().as_deref() == Some(to),
            too_old,
        };
        let mut release = lock(&state.release);
        *release = None;
        let found = match selfupdate::offer(catalog, PROGRAM_ID, &platform, current) {
            Ok(Some(new)) => {
                let found = offer(new.version(), false);
                *release = Some(new);
                Some(found)
            }
            Ok(None) => None,
            Err(e @ UpdateError::TooOld { .. }) => {
                self.out.log(format!("update: {e}"));
                catalog
                    .catalog()
                    .products
                    .iter()
                    .find(|p| {
                        p.kind == Kind::Program
                            && p.id == PROGRAM_ID
                            && p.platform.as_deref() == Some(platform.as_str())
                    })
                    .map(|p| offer(&p.version, true))
            }
            Err(e) => {
                self.out.log(format!("update: {e}"));
                None
            }
        };
        self.program_send(ProgramEvent::Offer {
            offer: found,
            revoked: catalog
                .revocation(Kind::Program, PROGRAM_ID, current)
                .cloned(),
        });
    }

    pub(super) fn update_program(
        &self,
        game: Option<String>,
        ids: &[&'static str],
        modules: &[&'static str],
        cancel: &Cancel,
    ) {
        let fail = |key: &'static str, detail: String| {
            self.program_send(ProgramEvent::Failed { key, detail });
        };
        let (Some(updater), Some(release)) =
            (&self.program.updater, lock(&self.program.release).clone())
        else {
            fail("program.err.generic", "нет сведений о новой версии".into());
            return;
        };
        let started = Instant::now();
        let mut report = |p: &progress::Progress| {
            self.program_send(ProgramEvent::Progress(view(p, started.elapsed())));
        };
        let staged = match updater.prepare(&self.net, &release, cancel, &mut report) {
            Ok(staged) => staged,
            Err(UpdateError::Download(NetError::Cancelled | NetError::Suspended)) => {
                self.program_send(ProgramEvent::Cancelled);
                return;
            }
            Err(e) => {
                fail(failure(&e), format!("update: {e}"));
                return;
            }
        };
        if self.closing.load(Ordering::SeqCst) || cancel.check().is_err() {
            self.program_send(ProgramEvent::Cancelled);
            return;
        }
        /* для аддона в очереди — имя папки, Program — модуль, который включить снова */
        let items = ids
            .iter()
            .filter_map(|id| {
                Some(QueueItem {
                    kind: Kind::Addon,
                    id: ADDONS.iter().find(|a| a.id == *id)?.folder.into(),
                })
            })
            .chain(modules.iter().map(|id| QueueItem {
                kind: Kind::Program,
                id: (*id).into(),
            }))
            .collect();
        let queue = self.data.join(UPDATE_QUEUE);
        if let Err(e) = Queue::new(game, items).save(&queue) {
            fail("program.err.generic", format!("queue: {e}"));
            return;
        }
        let exe = updater_exe();
        if let Some(exe) = &exe
            && let Err(e) = relaunch::save(exe, &self.program.args)
        {
            self.out.log(format!("relaunch: {e}"));
        }
        match staged.restart() {
            Ok(handoff) => {
                /* помощник ждёт конца процесса */
                std::mem::forget(handoff);
                self.program_send(ProgramEvent::Restarting);
            }
            Err(e) => {
                let _ = fs::remove_file(queue);
                if let Some(exe) = &exe {
                    let _ = fs::remove_file(relaunch::path(exe));
                }
                fail(failure(&e), format!("restart: {e}"));
            }
        }
    }

    pub(super) fn take_queue(&self) {
        let Some(queue) = Queue::take(&self.data.join(UPDATE_QUEUE)) else {
            return;
        };
        let mut ids = Vec::new();
        let mut modules = Vec::new();
        for item in &queue.items {
            match item.kind {
                Kind::Addon => ids.extend(id_of(&item.id)),
                Kind::Program => modules.extend(addon_id(&item.id)),
                _ => {}
            }
        }
        self.program_send(ProgramEvent::Resume {
            game: queue.game,
            ids,
            modules,
        });
    }
}

/// EXE, который заменяется: рядом с ним ждут аргументы перезапуска.
fn updater_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

//! Проверка обновлений каталога: параллельно, с кэшем, без понижения версии.

use std::{
    collections::BTreeMap,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::SystemTime,
};

use crate::{
    BadResponse, Cancel, Error,
    cache::{Asset, Cache, Entry, Release},
    catalog::Addon,
    download::{pause, valid_sha256},
    github::Endpoints,
    http::{Client, Event, MAX_LIMIT_SECS, secs},
};

const MAX_ANSWER: usize = 2 * 1024 * 1024;

/// Номер вида `1.2.3`, допускается `v` в начале.
pub fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.trim().trim_start_matches('v').split('.');
    let mut next = || parts.next()?.parse().ok();
    let result = [next()?, next()?, next()?];
    parts.next().is_none().then_some(result)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Адрес файла релиза.
    Remote(String),
    /// Сборка внутри программы.
    Bundled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub version: String,
    pub source: Source,
    pub sha256: String,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Install(Candidate),
    Update {
        from: String,
        to: Candidate,
    },
    UpToDate {
        version: String,
    },
    InstalledNewer {
        installed: String,
        latest: String,
    },
    /// Установленная версия не читается; замена только по решению игрока.
    InstalledUnknown(Candidate),
    /// Источник ответил: сборок пока нет.
    NoRelease,
    /// Устанавливать нечего, а причина в `problem` или `needs_app`.
    Unknown,
    /// Для этого клиента аддон не делается.
    UnsupportedClient,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub folder: String,
    pub state: State,
    /// Почему свежих данных нет. Другие аддоны это не затрагивает.
    pub problem: Option<Error>,
    /// Когда получены использованные данные (секунды Unix).
    pub fetched_at: Option<u64>,
    pub from_cache: bool,
    /// Эта версия требует обновить программу.
    pub needs_app: Option<String>,
}

pub struct Request<'a> {
    pub addons: &'a [Addon],
    /// ID клиента выбранной установки.
    pub client: &'a str,
    /// Папка аддона → установленная версия.
    pub installed: &'a BTreeMap<String, String>,
    /// Папка аддона → сборка внутри программы для этого клиента.
    pub bundled: &'a BTreeMap<String, Candidate>,
    pub max_parallel: usize,
    pub now: SystemTime,
}

struct Fetched {
    releases: Option<Vec<Release>>,
    problem: Option<Error>,
    fetched_at: Option<u64>,
    from_cache: bool,
}

pub fn check(
    client: &Client,
    endpoints: &Endpoints,
    request: &Request<'_>,
    cache: &mut Cache,
    cancel: &Cancel,
) -> Vec<Outcome> {
    let shared = Mutex::new(std::mem::take(cache));
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Outcome>>> =
        request.addons.iter().map(|_| Mutex::new(None)).collect();
    thread::scope(|scope| {
        for _ in 0..request.max_parallel.clamp(1, request.addons.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(addon) = request.addons.get(index) else {
                        break;
                    };
                    let outcome = one(client, endpoints, request, addon, &shared, cancel);
                    *lock(&slots[index]) = Some(outcome);
                }
            });
        }
    });
    *cache = shared.into_inner().unwrap_or_else(PoisonError::into_inner);
    slots
        .into_iter()
        .filter_map(|s| s.into_inner().unwrap_or_else(PoisonError::into_inner))
        .collect()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn one(
    client: &Client,
    endpoints: &Endpoints,
    request: &Request<'_>,
    addon: &Addon,
    cache: &Mutex<Cache>,
    cancel: &Cancel,
) -> Outcome {
    let mut outcome = Outcome {
        folder: addon.folder.clone(),
        state: State::UnsupportedClient,
        problem: None,
        fetched_at: None,
        from_cache: false,
        needs_app: None,
    };
    let Some(build) = addon.build(request.client) else {
        return outcome;
    };
    let now = secs(request.now);
    let fetched = releases(client, endpoints, &addon.repo, now, cache, cancel);
    outcome.problem = fetched.problem;
    outcome.fetched_at = fetched.fetched_at;
    outcome.from_cache = fetched.from_cache;

    // Самый новый релиз, в котором есть файл для этого клиента.
    let newest = fetched.releases.as_deref().and_then(|releases| {
        releases
            .iter()
            .filter_map(|r| {
                let asset = r.assets.iter().find(|a| a.name == build.asset)?;
                Some((version(&r.version)?, r, asset))
            })
            .max_by_key(|(v, ..)| *v)
    });
    let mut remote = None;
    if let Some((_, release, asset)) = newest {
        match candidate(endpoints, &addon.repo, release, asset) {
            Ok(c) => remote = Some(c),
            Err(e) => outcome.problem = Some(e),
        }
    }
    let bundled = request.bundled.get(&addon.folder).cloned();
    let newer = |a: &Candidate, b: &Option<Candidate>| {
        b.as_ref()
            .is_none_or(|b| version(&a.version) > version(&b.version))
    };
    let best = match remote {
        Some(remote) if addon.bundled_only => {
            if newer(&remote, &bundled) {
                outcome.needs_app = Some(remote.version);
            }
            bundled
        }
        Some(remote) if newer(&remote, &bundled) => Some(remote),
        _ => bundled,
    };

    let answered = fetched.releases.is_some() && outcome.problem.is_none();
    outcome.state = state(
        request.installed.get(&addon.folder),
        best,
        answered,
        outcome.needs_app.is_some(),
    );
    outcome
}

/// Состояние по установленной и лучшей доступной версии; общее для обоих источников.
pub(crate) fn state(
    installed: Option<&String>,
    best: Option<Candidate>,
    answered: bool,
    needs_app: bool,
) -> State {
    match (installed, best) {
        (None, Some(best)) => State::Install(best),
        (Some(old), Some(best)) => match (version(old), version(&best.version)) {
            (Some(a), Some(b)) if b > a => State::Update {
                from: old.clone(),
                to: best,
            },
            (Some(a), Some(b)) if a > b => State::InstalledNewer {
                installed: old.clone(),
                latest: best.version,
            },
            (Some(_), Some(_)) => State::UpToDate {
                version: old.clone(),
            },
            _ => State::InstalledUnknown(best),
        },
        (_, None) if answered && !needs_app => State::NoRelease,
        (_, None) => State::Unknown,
    }
}

fn candidate(
    endpoints: &Endpoints,
    repo: &str,
    release: &Release,
    asset: &Asset,
) -> Result<Candidate, Error> {
    if !asset.url.starts_with(&endpoints.download_prefix(repo)) {
        return Err(Error::ForbiddenUrl {
            url: asset.url.clone(),
        });
    }
    let sha256 = asset
        .sha256
        .clone()
        .filter(|s| valid_sha256(s))
        .ok_or(Error::BadResponse(BadResponse::MissingDigest))?;
    Ok(Candidate {
        version: release.version.trim_start_matches('v').into(),
        source: Source::Remote(asset.url.clone()),
        sha256: sha256.to_ascii_lowercase(),
        size: asset.size,
    })
}

fn releases(
    client: &Client,
    endpoints: &Endpoints,
    repo: &str,
    now: u64,
    cache: &Mutex<Cache>,
    cancel: &Cancel,
) -> Fetched {
    let saved = lock(cache).repos.get(repo).cloned();
    let mut attempt = 1;
    let result = loop {
        let limited = lock(cache)
            .limited_until
            .filter(|u| (1..=MAX_LIMIT_SECS).contains(&u.saturating_sub(now)));
        if let Some(until) = limited {
            break Err(Error::RateLimited { until });
        }
        let result = fetch(
            client,
            &endpoints.releases(repo),
            saved.as_ref(),
            now,
            cancel,
        );
        match result {
            Err(e) if e.is_transient() && attempt < client.config.attempts => {
                let delay = client.config.retry_delay * 2u32.saturating_pow(attempt - 1);
                attempt += 1;
                if let Err(e) = pause(delay.min(client.config.max_retry_delay), cancel) {
                    break Err(e);
                }
            }
            other => break other,
        }
    };
    match result {
        Ok(entry) => {
            let mut cache = lock(cache);
            cache.repos.insert(repo.into(), entry.clone());
            Fetched {
                releases: Some(entry.releases),
                problem: None,
                fetched_at: Some(entry.fetched_at),
                from_cache: false,
            }
        }
        Err(problem) => {
            if let Error::RateLimited { until } = problem {
                lock(cache).limited_until = Some(until);
            }
            Fetched {
                fetched_at: saved.as_ref().map(|e| e.fetched_at),
                from_cache: saved.is_some(),
                releases: saved.map(|e| e.releases),
                problem: Some(problem),
            }
        }
    }
}

fn fetch(
    client: &Client,
    url: &str,
    saved: Option<&Entry>,
    now: u64,
    cancel: &Cancel,
) -> Result<Entry, Error> {
    let mut headers = vec![("Accept", "application/vnd.github+json".to_string())];
    if let Some(etag) = saved.and_then(|e| e.etag.clone()) {
        headers.push(("If-None-Match", etag));
    }
    let call = client.get(url, headers, Some(client.config.api_deadline))?;
    let head = call.head(cancel, || {})?;
    let entry = |etag, releases| Entry {
        etag,
        fetched_at: now,
        releases,
    };
    if head.status == 304 {
        return saved
            .map(|old| entry(old.etag.clone(), old.releases.clone()))
            .ok_or(Error::BadResponse(BadResponse::Malformed));
    }
    match head.error(now) {
        Some(Error::NotFound) => return Ok(entry(None, Vec::new())),
        Some(error) => return Err(error),
        None => {}
    }
    if head
        .content_type
        .as_deref()
        .is_some_and(|t| t.starts_with("text/html"))
    {
        return Err(Error::BadResponse(BadResponse::Portal));
    }
    let mut body = Vec::new();
    loop {
        match call.body(cancel)? {
            Event::Data(data) => {
                body.extend_from_slice(&data);
                if body.len() > MAX_ANSWER {
                    return Err(Error::TooLarge {
                        limit: MAX_ANSWER as u64,
                    });
                }
            }
            Event::End => break,
            Event::Idle => {}
        }
    }
    Ok(entry(head.etag, parse(&body)?))
}

/// Черновики не участвуют; предварительные релизы участвуют (бета).
fn parse(body: &[u8]) -> Result<Vec<Release>, Error> {
    let bad = || {
        let html = body.trim_ascii_start().starts_with(b"<");
        Error::BadResponse(if html {
            BadResponse::Portal
        } else {
            BadResponse::Malformed
        })
    };
    let value: serde_json::Value = serde_json::from_slice(body).map_err(|_| bad())?;
    let list = value.as_array().ok_or_else(bad)?;
    Ok(list
        .iter()
        .filter(|r| r["draft"] == false)
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            version(tag)?;
            let assets = r["assets"]
                .as_array()?
                .iter()
                .filter_map(|a| {
                    Some(Asset {
                        name: a["name"].as_str()?.into(),
                        url: a["browser_download_url"].as_str()?.into(),
                        sha256: a["digest"]
                            .as_str()
                            .and_then(|d| d.strip_prefix("sha256:"))
                            .map(str::to_string),
                        size: a["size"].as_u64(),
                    })
                })
                .collect();
            Some(Release {
                version: tag.into(),
                assets,
            })
        })
        .collect())
}

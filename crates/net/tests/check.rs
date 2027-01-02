mod common;

use std::{
    collections::BTreeMap,
    time::{Duration, UNIX_EPOCH},
};

use common::*;
use kikita_net::{
    BadResponse, Cancel, Error,
    cache::Cache,
    catalog::{Addon, Build},
    check::{Candidate, Outcome, Request, Source, State, check},
    github::Endpoints,
    http::{Client, Config},
};
use serde_json::json;

const NOW: u64 = 1_800_000_000;

fn addon(name: &str) -> Addon {
    Addon {
        name: name.into(),
        repo: format!("o/{name}"),
        folder: name.into(),
        bundled_only: false,
        builds: vec![Build {
            client: "c".into(),
            asset: format!("{name}.zip"),
            toc: format!("{name}.toc"),
            interface: None,
        }],
    }
}

fn endpoints(server: &Server) -> Endpoints {
    Endpoints {
        api: server.url.clone(),
        web: server.url.clone(),
    }
}

/// Ответ API: репозиторий берётся из пути, адрес файла — из Host.
fn releases(seen: &Seen, versions: &[&str]) -> Reply {
    let repo = seen
        .path
        .trim_start_matches("/repos/")
        .split("/releases")
        .next()
        .unwrap();
    let name = repo.split('/').nth(1).unwrap();
    let host = seen.header("host").unwrap();
    let list: Vec<_> = versions
        .iter()
        .map(|v| {
            json!({"tag_name": format!("v{v}"), "draft": false, "assets": [{
                "name": format!("{name}.zip"),
                "browser_download_url":
                    format!("http://{host}/{repo}/releases/download/v{v}/{name}.zip"),
                "digest": format!("sha256:{}", "a".repeat(64)),
                "size": 10
            }]})
        })
        .collect();
    Reply::new(200, serde_json::to_vec(&list).unwrap()).header("ETag", "\"e\"")
}

struct Case {
    addons: Vec<Addon>,
    installed: BTreeMap<String, String>,
    bundled: BTreeMap<String, Candidate>,
    cache: Cache,
    now: u64,
}

impl Case {
    fn new(names: &[&str]) -> Self {
        Self {
            addons: names.iter().map(|n| addon(n)).collect(),
            installed: BTreeMap::new(),
            bundled: BTreeMap::new(),
            cache: Cache::default(),
            now: NOW,
        }
    }

    fn installed(mut self, name: &str, version: &str) -> Self {
        self.installed.insert(name.into(), version.into());
        self
    }

    fn run_with(
        &mut self,
        client: &Client,
        endpoints: &Endpoints,
        parallel: usize,
    ) -> Vec<Outcome> {
        let request = Request {
            addons: &self.addons,
            client: "c",
            installed: &self.installed,
            bundled: &self.bundled,
            max_parallel: parallel,
            now: UNIX_EPOCH + Duration::from_secs(self.now),
        };
        check(
            client,
            endpoints,
            &request,
            &mut self.cache,
            &Cancel::default(),
        )
    }

    fn run(&mut self, server: &Server) -> Vec<Outcome> {
        self.run_with(&client(), &endpoints(server), 4)
    }
}

fn bundled(version: &str) -> Candidate {
    Candidate {
        version: version.into(),
        source: Source::Bundled,
        sha256: "b".repeat(64),
        size: None,
    }
}

#[test]
fn o01_updates_and_new_installs_are_found() {
    let server = Server::start(|s| releases(s, &["1.2.0", "1.10.0", "1.9.0"]));
    let mut case = Case::new(&["a", "b"]).installed("a", "1.9.0");
    let out = case.run(&server);
    assert!(matches!(&out[0].state, State::Update { to, .. } if to.version == "1.10.0"));
    assert!(matches!(&out[1].state, State::Install(c) if c.version == "1.10.0"));
    assert!(out.iter().all(|o| o.problem.is_none()));
}

#[test]
fn o02_everything_up_to_date() {
    let server = Server::start(|s| releases(s, &["1.0.0"]));
    let out = Case::new(&["a"]).installed("a", "1.0.0").run(&server);
    assert!(matches!(out[0].state, State::UpToDate { .. }));
}

#[test]
fn o03_offline_keeps_installed_and_bundled() {
    let mut case = Case::new(&["a", "b"]).installed("b", "1.0.0");
    case.bundled.insert("a".into(), bundled("0.4.0"));
    // Маршрута нет, а имя не разрешается.
    let client = Client::new(Config {
        has_route: || false,
        connect_timeout: Duration::from_millis(1),
        ..config()
    });
    let endpoints = Endpoints {
        api: "http://127.0.0.1:1".into(),
        web: "http://127.0.0.1:1".into(),
    };
    let out = case.run_with(&client, &endpoints, 2);
    assert!(matches!(&out[0].state, State::Install(c) if c.source == Source::Bundled));
    assert_eq!(out[1].state, State::Unknown);
    assert!(out.iter().all(|o| o.problem.is_some()));
}

#[test]
fn o04_dropped_connection_is_retried() {
    let server = Server::start(|s| {
        if s.hit < 2 {
            // Закрыть, ничего не ответив.
            Reply {
                silent: Some(Duration::ZERO),
                ..Reply::default()
            }
        } else {
            releases(s, &["1.0.0"])
        }
    });
    let out = Case::new(&["a"]).run(&server);
    assert!(out[0].problem.is_none(), "{:?}", out[0].problem);
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn o05_silent_server_is_limited_in_time() {
    let server = Server::start(|_| Reply {
        silent: Some(Duration::from_secs(3)),
        ..Reply::default()
    });
    let out = Case::new(&["a"]).run(&server);
    assert!(matches!(out[0].problem, Some(Error::Timeout { .. })));
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn o06_rate_limit_uses_cache_until_reset() {
    let server = Server::start(|s| {
        if s.hit == 0 {
            releases(s, &["1.0.0"])
        } else {
            Reply::new(403, "{}")
                .header("x-ratelimit-remaining", 0)
                .header("x-ratelimit-reset", NOW + 600)
        }
    });
    let mut case = Case::new(&["a"]);
    case.run(&server);
    case.now += 10;
    let out = case.run(&server);
    assert_eq!(
        out[0].problem,
        Some(Error::RateLimited { until: NOW + 600 })
    );
    assert!(out[0].from_cache);
    assert_eq!(out[0].fetched_at, Some(NOW));
    assert!(matches!(out[0].state, State::Install(_)));
    // До срока запросов нет.
    case.run(&server);
    assert_eq!(server.requests().len(), 2);
    case.now = NOW + 601;
    case.run(&server);
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn o06_retry_after_sets_the_time() {
    let server = Server::start(|_| Reply::new(429, "").header("retry-after", 120));
    let mut case = Case::new(&["a", "b", "c"]);
    let out = case.run_with(&client(), &endpoints(&server), 1);
    assert!(
        out.iter()
            .all(|o| o.problem == Some(Error::RateLimited { until: NOW + 120 }))
    );
    assert_eq!(server.requests().len(), 1, "остальные не спрашиваются");
}

#[test]
fn o06_etag_answer_304_reuses_and_persists_cache() {
    let server = Server::start(|s| {
        if s.header("if-none-match") == Some("\"e\"") {
            Reply::new(304, "")
        } else {
            releases(s, &["1.0.0"])
        }
    });
    let mut case = Case::new(&["a"]);
    case.run(&server);
    let folder = Folder::new();
    let path = folder.path("cache.json");
    case.cache.save(&path).unwrap();
    case.cache = Cache::load(&path);
    case.now += 100;
    let out = case.run(&server);
    assert!(matches!(out[0].state, State::Install(_)));
    assert_eq!(
        (out[0].from_cache, out[0].fetched_at),
        (false, Some(NOW + 100))
    );
    std::fs::write(&path, b"{broken").unwrap();
    assert!(Cache::load(&path).repos.is_empty());
}

#[test]
fn o07_server_error_is_retried_then_reported() {
    let server = Server::start(|_| Reply::new(502, ""));
    let out = Case::new(&["a"]).run(&server);
    assert!(matches!(
        out[0].problem,
        Some(Error::Server { status: 502, .. })
    ));
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn o08_missing_release_is_not_a_network_failure() {
    let server = Server::start(|s| {
        if s.path.contains("/o/a/") {
            Reply::new(404, "{}")
        } else {
            Reply::new(200, "[]")
        }
    });
    let out = Case::new(&["a", "b"]).run(&server);
    for o in out {
        assert_eq!((o.state, o.problem), (State::NoRelease, None));
    }
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn o09_captive_portal_and_broken_answers_are_rejected() {
    let server = Server::start(|s| {
        if s.path.contains("/o/a/") {
            Reply::new(200, "<html>login</html>").header("Content-Type", "text/html")
        } else if s.path.contains("/o/b/") {
            Reply::new(200, "[{\"tag_")
        } else if s.path.contains("/o/c/") {
            Reply::new(302, "").header("Location", "http://wifi.example/login")
        } else {
            Reply::new(511, "")
        }
    });
    let out = Case::new(&["a", "b", "c", "d"]).run(&server);
    let problem = |i: usize| out[i].problem.clone().unwrap();
    assert_eq!(problem(0), Error::BadResponse(BadResponse::Portal));
    assert_eq!(problem(1), Error::BadResponse(BadResponse::Malformed));
    assert!(matches!(problem(2), Error::ForbiddenUrl { .. }));
    assert_eq!(problem(3), Error::BadResponse(BadResponse::Portal));
}

#[test]
fn o10_broken_tls_is_not_bypassed() {
    // Обычный HTTP там, где ждут TLS.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 16 * 1024]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]");
        }
    });
    let endpoints = Endpoints {
        api: url.clone(),
        web: url,
    };
    let out = Case::new(&["a"]).run_with(&client(), &endpoints, 1);
    assert!(
        matches!(out[0].problem, Some(Error::Tls { .. })),
        "{:?}",
        out[0].problem
    );
}

#[test]
fn o12_one_bad_source_does_not_affect_others() {
    let server = Server::start(|s| {
        if s.path.contains("/o/b/") {
            Reply::new(500, "")
        } else {
            let mut reply = releases(s, &["1.0.0"]);
            reply.stall = Some((0, Duration::from_millis(100)));
            reply
        }
    });
    let mut case = Case::new(&["a", "b", "c", "d", "e", "f"]);
    let out = case.run_with(&client(), &endpoints(&server), 3);
    let folders: Vec<_> = out.iter().map(|o| o.folder.as_str()).collect();
    assert_eq!(folders, ["a", "b", "c", "d", "e", "f"]);
    assert_eq!(out.iter().filter(|o| o.problem.is_some()).count(), 1);
    let peak = server.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert!((2..=3).contains(&peak), "{peak}");
}

#[test]
fn o13_newer_bundled_only_release_needs_newer_app() {
    let server = Server::start(|s| releases(s, &["0.5.0"]));
    let mut case = Case::new(&["a"]).installed("a", "0.3.0");
    case.addons[0].bundled_only = true;
    case.bundled.insert("a".into(), bundled("0.4.0"));
    let out = case.run(&server);
    assert_eq!(out[0].needs_app.as_deref(), Some("0.5.0"));
    assert!(matches!(&out[0].state, State::Update { to, .. }
            if to.version == "0.4.0" && to.source == Source::Bundled));
}

#[test]
fn o14_newer_installed_is_never_downgraded() {
    let server = Server::start(|s| releases(s, &["1.0.0"]));
    let out = Case::new(&["a", "b"])
        .installed("a", "2.0.0")
        .installed("b", "неизвестна")
        .run(&server);
    assert!(matches!(out[0].state, State::InstalledNewer { .. }));
    assert!(matches!(out[1].state, State::InstalledUnknown(_)));
}

#[test]
fn other_client_and_foreign_asset_address() {
    let server = Server::start(|_| {
        Reply::new(
            200,
            format!(
                r#"[{{"tag_name":"1.0.0","draft":false,"assets":[{{"name":"a.zip",
                "browser_download_url":"https://evil.example/a.zip","digest":"sha256:{}"}}]}}]"#,
                "a".repeat(64)
            ),
        )
    });
    let mut case = Case::new(&["a", "b"]);
    case.addons[1].builds[0].client = "другой".into();
    let out = case.run(&server);
    assert!(matches!(out[0].problem, Some(Error::ForbiddenUrl { .. })));
    assert_eq!(out[0].state, State::Unknown);
    assert_eq!(out[1].state, State::UnsupportedClient);
}

#[test]
fn o06_wrong_reset_dates_do_not_block_updates() {
    // Часы компьютера спешат (срок уже прошёл) или дата бессмысленна.
    for (reset, until) in [(NOW - 7200, NOW + 60), (u64::MAX, NOW + 3600)] {
        let server = Server::start(move |_| {
            Reply::new(403, "{}")
                .header("x-ratelimit-remaining", 0)
                .header("x-ratelimit-reset", reset)
        });
        let mut case = Case::new(&["a", "b"]);
        let out = case.run_with(&client(), &endpoints(&server), 1);
        assert_eq!(out[0].problem, Some(Error::RateLimited { until }));
        assert_eq!(server.requests().len(), 1, "второй аддон ждёт срока");
    }
    // Срок из далёкого будущего в сохранённом кэше.
    let server = Server::start(|s| releases(s, &["1.0.0"]));
    let mut case = Case::new(&["a"]);
    case.cache.limited_until = Some(NOW + 10 * 365 * 24 * 3600);
    assert!(case.run(&server)[0].problem.is_none());
}

#[test]
fn o06_forbidden_without_limit_signs_is_not_a_limit() {
    let server = Server::start(|_| Reply::new(403, "{}"));
    let out = Case::new(&["a", "b"]).run(&server);
    for o in &out {
        assert_eq!(o.problem, Some(Error::Http { status: 403 }));
    }
    assert_eq!(server.requests().len(), 2, "каждый спрошен один раз");
}

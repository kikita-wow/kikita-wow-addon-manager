mod common;

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use common::*;
use kikita_net::{
    Cancel, Error, Stage,
    download::{Request, cleanup_stale, download},
    http::{Client, Config},
    progress::{Phase, Progress},
};

const SIZE: usize = 300_000;
const HALF: usize = 150_000;

fn request(urls: &[String], folder: &Folder, data: &[u8]) -> Request {
    Request {
        sources: urls.to_vec(),
        dest: folder.path("file.zip"),
        sha256: sha(data),
        size: Some(data.len() as u64),
        max_size: 1_000_000,
    }
}

fn run(client: &Client, request: &Request) -> (Result<(), Error>, Vec<Progress>) {
    let mut events = Vec::new();
    let result = download(client, request, &Cancel::default(), &mut |p| {
        events.push(*p)
    });
    (result, events)
}

fn one(server: &Server, folder: &Folder, data: &[u8]) -> Request {
    request(&[format!("{}/f", server.url)], folder, data)
}

#[test]
fn s01_success_leaves_only_the_verified_file() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| Reply::file(s, &served, "\"a\""));
    let folder = Folder::new();
    let (result, events) = run(&client(), &one(&server, &folder, &data));
    assert_eq!(result, Ok(()));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), data);
    assert_eq!(folder.names(), ["file.zip"]);
    let last = events.last().unwrap();
    assert_eq!((last.phase, last.done), (Phase::Verifying, SIZE as u64));
    // Повторный вызов в сеть не идёт.
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn s02_download_drops_and_resumes() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut reply = Reply::file(s, &served, "\"a\"");
        if s.hit == 0 {
            reply.cut = Some(HALF);
        }
        reply
    });
    let folder = Folder::new();
    let (result, events) = run(&client(), &one(&server, &folder, &data));
    assert_eq!(result, Ok(()));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), data);
    let second = &server.requests()[1];
    assert_eq!(second.range(), Some(HALF));
    assert_eq!(second.header("if-range"), Some("\"a\""));
    assert!(
        events
            .iter()
            .any(|p| p.phase == Phase::Retrying { attempt: 2, of: 3 })
    );
}

#[test]
fn s02_partial_file_survives_restart() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut reply = Reply::file(s, &served, "\"a\"");
        if s.hit < 3 {
            // Каждый раз успевает ещё немного и рвётся.
            reply.cut = Some(10_000);
        }
        reply
    });
    let folder = Folder::new();
    let request = one(&server, &folder, &data);
    assert!(matches!(
        run(&client(), &request).0,
        Err(Error::Connection { .. })
    ));
    assert_eq!(server.requests().len(), 3, "не больше трёх попыток");
    assert!(!request.dest.exists());
    assert_eq!(folder.names().len(), 2, "данные и описание остались");
    // «Перезапуск»: новый клиент продолжает с того же места.
    assert_eq!(run(&client(), &request).0, Ok(()));
    assert_eq!(server.requests()[3].range(), Some(30_000));
    assert_eq!(std::fs::read(&request.dest).unwrap(), data);
}

#[test]
fn s02_ignored_range_restarts_from_zero() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut reply = Reply::new(200, served.clone()).header("ETag", "\"a\"");
        if s.hit == 0 {
            reply.cut = Some(HALF);
        }
        reply
    });
    let folder = Folder::new();
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), data);
}

#[test]
fn s02_changed_etag_restarts_from_zero() {
    let old = payload(SIZE);
    let new: Vec<u8> = old.iter().map(|b| b ^ 0x55).collect();
    let (a, b) = (old.clone(), new.clone());
    let server = Server::start(move |s| {
        if s.hit == 0 {
            let mut reply = Reply::file(s, &a, "\"old\"");
            reply.cut = Some(HALF);
            reply
        } else {
            Reply::file(s, &b, "\"new\"")
        }
    });
    let folder = Folder::new();
    // Каталог уже описывает новый файл.
    assert_eq!(run(&client(), &one(&server, &folder, &new)).0, Ok(()));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), new);
}

#[test]
fn s02_wrong_content_range_is_not_appended() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        if s.range().is_some() {
            Reply::new(206, &served[..10])
                .header("Content-Range", format!("bytes 0-9/{SIZE}"))
                .header("ETag", "\"a\"")
        } else {
            let mut reply = Reply::file(s, &served, "\"a\"");
            if s.hit == 0 {
                reply.cut = Some(HALF);
            }
            reply
        }
    });
    let folder = Folder::new();
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), data);
}

#[test]
fn s03_download_stalls() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut reply = Reply::file(s, &served, "\"a\"");
        if s.hit == 0 {
            reply.stall = Some((HALF, Duration::from_millis(1500)));
        }
        reply
    });
    let folder = Folder::new();
    let (result, events) = run(&client(), &one(&server, &folder, &data));
    assert_eq!(result, Ok(()));
    assert!(events.iter().any(|p| p.phase == Phase::Waiting));
    assert_eq!(server.requests()[1].range(), Some(HALF));
}

#[test]
fn s03_silent_server_times_out() {
    let server = Server::start(|_| Reply {
        silent: Some(Duration::from_secs(2)),
        ..Reply::default()
    });
    let folder = Folder::new();
    let (result, _) = run(&client(), &one(&server, &folder, &payload(10)));
    assert!(
        matches!(result, Err(Error::Timeout { stage, .. }) if stage == Stage::Response),
        "{result:?}"
    );
    assert!(folder.names().is_empty());
}

#[test]
fn s04_slow_download_outlives_idle_timeout() {
    let data = payload(12_000);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut reply = Reply::file(s, &served, "\"a\"");
        // 12 порций по 100 мс: втрое дольше тайм-аута молчания.
        reply.slow = Some((1000, Duration::from_millis(100)));
        reply
    });
    let folder = Folder::new();
    let started = Instant::now();
    let (result, events) = run(&client(), &one(&server, &folder, &data));
    assert_eq!(result, Ok(()));
    assert!(started.elapsed() > Duration::from_millis(1100));
    assert_eq!(server.requests().len(), 1);
    assert!(events.len() <= 20, "{}", events.len());
}

#[test]
fn s05_checksum_mismatch_redownloads_once_then_uses_mirror() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut body = served.clone();
        if s.path == "/bad" {
            body[7] ^= 1;
        }
        Reply::new(200, body)
    });
    let folder = Folder::new();
    let urls = [
        format!("{}/bad", server.url),
        format!("{}/good", server.url),
    ];
    assert_eq!(run(&client(), &request(&urls, &folder, &data)).0, Ok(()));
    let paths: Vec<_> = server.requests().into_iter().map(|s| s.path).collect();
    assert_eq!(paths, ["/bad", "/bad", "/good"]);
}

#[test]
fn s05_corrupt_everywhere_keeps_previous_file() {
    let data = payload(1000);
    let server = Server::start(|_| Reply::new(200, vec![0; 1000]));
    let folder = Folder::new();
    std::fs::write(folder.path("file.zip"), b"previous").unwrap();
    let (result, _) = run(&client(), &one(&server, &folder, &data));
    assert_eq!(result, Err(Error::ChecksumMismatch));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), b"previous");
    assert_eq!(folder.names(), ["file.zip"]);
}

#[test]
fn s06_wrong_size_stops_at_once() {
    let server = Server::start(|_| Reply::new(200, vec![0; 2000]));
    let folder = Folder::new();
    let (result, _) = run(&client(), &one(&server, &folder, &payload(1000)));
    assert_eq!(
        result,
        Err(Error::SizeMismatch {
            expected: 1000,
            got: 2000
        })
    );
    assert_eq!(server.requests().len(), 1);
    assert!(folder.names().is_empty());
}

#[test]
fn s06_too_large_without_length_is_cut_off() {
    let server = Server::start(|_| {
        let mut reply = Reply::new(200, vec![0; 200_000]);
        reply.no_length = true;
        reply
    });
    let folder = Folder::new();
    let mut request = one(&server, &folder, &payload(10));
    request.size = None;
    request.max_size = 100_000;
    assert_eq!(
        run(&client(), &request).0,
        Err(Error::TooLarge { limit: 100_000 })
    );
    assert!(folder.names().is_empty());
}

#[test]
fn s07_missing_file_falls_back() {
    let data = payload(1000);
    let served = data.clone();
    let server = Server::start(move |s| {
        if s.path == "/gone" {
            Reply::new(404, "")
        } else {
            Reply::new(200, served.clone())
        }
    });
    let folder = Folder::new();
    let urls = [
        format!("{}/gone", server.url),
        format!("{}/mirror", server.url),
    ];
    assert_eq!(run(&client(), &request(&urls, &folder, &data)).0, Ok(()));
    assert_eq!(server.requests().len(), 2, "404 не повторяется");
}

#[test]
fn s07_dead_mirror_keeps_the_partial_file() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        if s.path == "/mirror" {
            return Reply::new(404, "");
        }
        let mut reply = Reply::file(s, &served, "\"a\"");
        if s.hit < 3 {
            reply.cut = Some(10_000);
        }
        reply
    });
    let folder = Folder::new();
    let urls = [
        format!("{}/f", server.url),
        format!("{}/mirror", server.url),
    ];
    let request = request(&urls, &folder, &data);
    assert_eq!(run(&client(), &request).0, Err(Error::NotFound));
    assert_eq!(run(&client(), &request).0, Ok(()));
    assert_eq!(server.requests().last().unwrap().range(), Some(30_000));
}

#[test]
fn s07_server_errors_are_retried() {
    let data = payload(1000);
    let served = data.clone();
    let server = Server::start(move |s| {
        if s.hit < 2 {
            Reply::new(503, "").header("Retry-After", 30)
        } else {
            Reply::new(200, served.clone())
        }
    });
    let folder = Folder::new();
    // Пауза сервера ограничена настройкой.
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn s07_rate_limit_is_not_hammered() {
    let server = Server::start(|_| Reply::new(429, "").header("Retry-After", 100));
    let folder = Folder::new();
    let (result, _) = run(&client(), &one(&server, &folder, &payload(10)));
    assert!(matches!(result, Err(Error::RateLimited { .. })));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn s08_cancel_is_fast_and_removes_temporary_files() {
    let server = Server::start(|_| {
        let mut reply = Reply::new(200, vec![0; 100_000]).header("ETag", "\"a\"");
        reply.stall = Some((50_000, Duration::from_secs(3)));
        reply
    });
    let folder = Folder::new();
    std::fs::write(folder.path("file.zip"), b"previous").unwrap();
    let client = Client::new(Config {
        idle_timeout: Duration::from_secs(10),
        ..config()
    });
    let cancel = Cancel::default();
    let stop = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stop.cancel();
    });
    let mut request = one(&server, &folder, &payload(100_000));
    let started = Instant::now();
    let result = download(&client, &request, &cancel, &mut |_| {});
    assert_eq!(result, Err(Error::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(folder.names(), ["file.zip"]);

    // Закрытие программы, в отличие от отмены, сохраняет скачанное.
    let cancel = Cancel::default();
    let stop = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stop.suspend();
    });
    request.dest = folder.path("other.zip");
    let result = download(&client, &request, &cancel, &mut |_| {});
    assert_eq!(result, Err(Error::Suspended));
    assert_eq!(folder.names().len(), 3);
}

#[test]
fn s10_not_enough_space_is_found_before_writing() {
    let data = payload(1000);
    let served = data.clone();
    let server = Server::start(move |_| Reply::new(200, served.clone()));
    let folder = Folder::new();
    let client = Client::new(Config {
        free_space: Some(Arc::new(|_| Some(1500))),
        ..config()
    });
    let (result, _) = run(&client, &one(&server, &folder, &data));
    assert_eq!(result, Err(Error::NoSpace { needed: Some(2000) }));
    assert!(folder.names().is_empty());
}

#[cfg(windows)]
#[test]
fn s12_held_target_is_reported_and_retry_needs_no_network() {
    use std::os::windows::fs::OpenOptionsExt;

    let data = payload(1000);
    let served = data.clone();
    let server = Server::start(move |_| Reply::new(200, served.clone()));
    let folder = Folder::new();
    let request = one(&server, &folder, &data);
    std::fs::write(&request.dest, b"old").unwrap();
    // Как антивирус: файл открыт без права замены.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&request.dest)
        .unwrap();
    assert_eq!(
        run(&client(), &request).0,
        Err(Error::FileBlocked {
            path: request.dest.clone()
        })
    );
    drop(held);
    assert_eq!(run(&client(), &request).0, Ok(()));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn s02_stale_partial_files_are_cleaned() {
    let folder = Folder::new();
    for name in ["a.zip.0123.kkpart", "a.zip.0123.kkmeta", "keep.part"] {
        std::fs::write(folder.path(name), b"x").unwrap();
    }
    let week = Duration::from_secs(7 * 24 * 3600);
    assert_eq!(cleanup_stale(&folder.0, week, SystemTime::now()), 0);
    assert_eq!(
        cleanup_stale(&folder.0, week, SystemTime::now() + 2 * week),
        2
    );
    assert_eq!(folder.names(), ["keep.part"]);
}

#[test]
fn redirect_outside_allowed_hosts_is_refused() {
    let target = Server::start(|_| Reply::new(200, "x"));
    let location = target.url.replace("127.0.0.1", "localhost");
    let server = Server::start(move |_| Reply::new(302, "").header("Location", &location));
    let folder = Folder::new();
    let (result, _) = run(&client(), &one(&server, &folder, b"x"));
    assert!(matches!(result, Err(Error::ForbiddenUrl { .. })));
    assert!(target.requests().is_empty(), "запрос туда не уходит");
}

#[test]
fn redirect_inside_allowed_hosts_keeps_range() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        if s.path == "/f" {
            return Reply::new(302, "").header("Location", "/real");
        }
        let mut reply = Reply::file(s, &served, "\"a\"");
        if s.hit == 0 {
            reply.cut = Some(HALF);
        }
        reply
    });
    let folder = Folder::new();
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    assert_eq!(server.requests()[3].range(), Some(HALF));
}

/// 1 МБ с обрывом каждого ответа после `cut` байт.
fn breaking(cut: usize, etag_on_206: bool) -> (Vec<u8>, Server) {
    let data = payload(1_000_000);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut reply = Reply::file(s, &served, "\"a\"");
        reply.cut = Some(cut);
        if reply.status == 206 && !etag_on_206 {
            reply.headers.retain(|(n, _)| n != "ETag");
        }
        reply
    });
    (data, server)
}

#[test]
fn s02_progress_resets_the_attempt_counter() {
    let (data, server) = breaking(150_000, true);
    let folder = Folder::new();
    let (result, events) = run(&client(), &one(&server, &folder, &data));
    assert_eq!(result, Ok(()));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), data);
    let ranges: Vec<_> = server.requests().iter().map(Seen::range).collect();
    assert_eq!(ranges.len(), 7);
    assert_eq!(ranges[6], Some(900_000));
    assert!(
        !events
            .iter()
            .any(|p| matches!(p.phase, Phase::Retrying { attempt, .. } if attempt > 2))
    );
}

#[test]
fn s02_small_pieces_add_up_to_progress() {
    // За одну попытку мало, за две подряд — уже продвижение.
    let (data, server) = breaking(70_000, true);
    let folder = Folder::new();
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    assert_eq!(server.requests().len(), 15);
}

#[test]
fn s02_total_attempts_are_limited() {
    let (data, server) = breaking(150_000, true);
    let folder = Folder::new();
    let client = Client::new(Config {
        max_attempts: 4,
        ..config()
    });
    let (result, _) = run(&client, &one(&server, &folder, &data));
    assert!(matches!(result, Err(Error::Connection { .. })));
    assert_eq!(server.requests().len(), 4);
}

#[test]
fn s02_repeating_the_same_bytes_is_not_progress() {
    // Без докачки каждый ответ начинается с нуля и рвётся там же.
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |_| {
        let mut reply = Reply::new(200, served.clone());
        reply.cut = Some(200_000);
        reply
    });
    let folder = Folder::new();
    let (result, _) = run(&client(), &one(&server, &folder, &data));
    assert!(matches!(result, Err(Error::Connection { .. })));
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn s02_partial_answer_without_etag_keeps_resuming() {
    let (data, server) = breaking(400_000, false);
    let folder = Folder::new();
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    let ranges: Vec<_> = server.requests().iter().map(Seen::range).collect();
    assert_eq!(ranges, [None, Some(400_000), Some(800_000)]);
}

#[test]
fn s02_weak_etag_is_never_used_for_resuming() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| {
        let mut reply = Reply::file(s, &served, "W/\"a\"");
        if s.hit == 0 {
            reply.cut = Some(HALF);
        }
        reply
    });
    let folder = Folder::new();
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
    assert_eq!(server.requests()[1].range(), None);
}

#[test]
fn s02_server_ignoring_if_range_does_not_mix_files() {
    let old = payload(SIZE);
    let new: Vec<u8> = old.iter().map(|b| b ^ 0x55).collect();
    let (a, b) = (old, new.clone());
    let server = Server::start(move |s| {
        let (data, etag) = if s.hit == 0 {
            (&a, "\"old\"")
        } else {
            (&b, "\"new\"")
        };
        let mut seen = s.clone();
        seen.headers
            .retain(|(n, _)| !n.eq_ignore_ascii_case("if-range"));
        let mut reply = Reply::file(&seen, data, etag);
        if s.hit == 0 {
            reply.cut = Some(HALF);
        }
        reply
    });
    let folder = Folder::new();
    let (result, events) = run(&client(), &one(&server, &folder, &new));
    assert_eq!(result, Ok(()));
    assert_eq!(std::fs::read(folder.path("file.zip")).unwrap(), new);
    // Чужой кусок не дописан: до проверки дошёл только целый файл.
    let checks = events.iter().filter(|p| p.phase == Phase::Verifying);
    assert_eq!(checks.count(), 1);
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn s02_useless_answers_keep_the_partial_file() {
    let data = payload(SIZE);
    for bad in [
        Reply::new(200, "<html>login</html>").header("Content-Type", "text/html"),
        Reply::new(200, "short"),
    ] {
        let served = data.clone();
        let server = Server::start(move |s| match s.hit {
            0 => {
                let mut reply = Reply::file(s, &served, "\"a\"");
                reply.cut = Some(HALF);
                reply
            }
            1 => bad.clone(),
            _ => Reply::file(s, &served, "\"a\""),
        });
        let folder = Folder::new();
        let request = one(&server, &folder, &data);
        assert!(run(&client(), &request).0.is_err());
        assert_eq!(run(&client(), &request).0, Ok(()));
        assert_eq!(server.requests()[2].range(), Some(HALF));
    }
}

#[test]
fn same_file_from_two_threads_is_never_damaged() {
    let data = payload(SIZE);
    let served = data.clone();
    let server = Server::start(move |s| Reply::file(s, &served, "\"a\""));
    let client = client();
    for _ in 0..40 {
        let folder = Folder::new();
        let request = one(&server, &folder, &data);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    // Второй ждёт, пока первый закончит.
                    loop {
                        match run(&client, &request).0 {
                            Err(Error::Busy { .. }) => std::thread::yield_now(),
                            other => break assert_eq!(other, Ok(())),
                        }
                        if let Ok(now) = std::fs::read(&request.dest) {
                            assert!(now == data, "готовый файл испорчен");
                        }
                    }
                });
            }
        });
        assert_eq!(folder.names(), ["file.zip"]);
        assert!(std::fs::read(&request.dest).unwrap() == data);
    }
}

#[test]
fn s08_cancel_while_waiting_for_answer_tls_or_pause() {
    let silent = Server::start(|_| Reply {
        silent: Some(Duration::from_secs(3)),
        ..Reply::default()
    });
    let failing = Server::start(|_| Reply::new(503, ""));
    // Принимает соединения системой, но сам никогда не отвечает: рукопожатие TLS висит.
    let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let client = Client::new(Config {
        connect_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
        retry_delay: Duration::from_secs(5),
        max_retry_delay: Duration::from_secs(5),
        ..config()
    });
    for url in [
        silent.url.clone(),
        format!("https://{}", mute.local_addr().unwrap()),
        failing.url.clone(),
    ] {
        let folder = Folder::new();
        let request = request(&[format!("{url}/f")], &folder, b"x");
        let cancel = Cancel::default();
        let stop = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            stop.cancel();
        });
        let started = Instant::now();
        let result = download(&client, &request, &cancel, &mut |_| {});
        assert_eq!(result, Err(Error::Cancelled), "{url}");
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(150), "{url}: {took:?}");
        assert!(took < Duration::from_secs(1), "{url}: {took:?}");
        assert!(folder.names().is_empty());
    }
}

#[test]
fn s02_connection_closed_during_tls_is_retried() {
    use std::{
        io::Read,
        net::TcpListener,
        sync::atomic::{AtomicUsize, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/f", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            seen.fetch_add(1, Ordering::SeqCst);
            // Принять приветствие и вежливо закрыть.
            let _ = stream.read(&mut [0; 16 * 1024]);
        }
    });
    let folder = Folder::new();
    let (result, _) = run(&client(), &request(&[url], &folder, b"x"));
    assert!(
        matches!(result, Err(Error::Connection { .. })),
        "{result:?}"
    );
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[test]
fn redirect_with_an_address_inside_the_query() {
    let data = payload(1000);
    let served = data.clone();
    let server = Server::start(move |s| match s.path.as_str() {
        "/f" => Reply::new(302, "").header("Location", "/real?from=https://x/y"),
        _ => Reply::file(s, &served, "\"a\""),
    });
    let folder = Folder::new();
    assert_eq!(run(&client(), &one(&server, &folder, &data)).0, Ok(()));
}

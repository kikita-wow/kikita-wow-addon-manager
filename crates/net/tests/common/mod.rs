//! Маленький HTTP-сервер на 127.0.0.1 со сбоями по заказу.
#![allow(dead_code)]

use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use kikita_net::http::{Client, Config, HostPolicy, ProxyMode};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct Seen {
    pub path: String,
    pub headers: Vec<(String, String)>,
    /// Номер обращения к этому пути, с нуля.
    pub hit: usize,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Начало из `Range: bytes=N-`.
    pub fn range(&self) -> Option<usize> {
        self.header("range")?
            .strip_prefix("bytes=")?
            .strip_suffix('-')?
            .parse()
            .ok()
    }
}

#[derive(Clone, Default)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Оборвать после стольких байт тела.
    pub cut: Option<usize>,
    /// Замолчать после стольких байт тела.
    pub stall: Option<(usize, Duration)>,
    /// Порция и пауза между порциями.
    pub slow: Option<(usize, Duration)>,
    pub silent: Option<Duration>,
    pub no_length: bool,
}

impl Reply {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
            ..Self::default()
        }
    }

    pub fn header(mut self, name: &str, value: impl ToString) -> Self {
        self.headers.push((name.into(), value.to_string()));
        self
    }

    /// Обычный файл с поддержкой Range и If-Range.
    pub fn file(seen: &Seen, data: &[u8], etag: &str) -> Self {
        let resume = seen
            .range()
            .filter(|_| seen.header("if-range").is_none_or(|v| v == etag))
            .filter(|from| *from < data.len());
        match resume {
            Some(from) => Self::new(206, &data[from..]).header(
                "Content-Range",
                format!("bytes {from}-{}/{}", data.len() - 1, data.len()),
            ),
            None => Self::new(200, data),
        }
        .header("ETag", etag)
    }
}

pub struct Server {
    pub url: String,
    log: Arc<Mutex<Vec<Seen>>>,
    pub peak: Arc<AtomicUsize>,
}

impl Server {
    pub fn start(handler: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let peak: Arc<AtomicUsize> = Arc::default();
        let (seen_log, seen_peak) = (log.clone(), peak.clone());
        let active: Arc<AtomicUsize> = Arc::default();
        let handler = Arc::new(handler);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (handler, log, active, peak) = (
                    handler.clone(),
                    seen_log.clone(),
                    active.clone(),
                    seen_peak.clone(),
                );
                thread::spawn(move || {
                    peak.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    serve(stream, &*handler, &log);
                    active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Self { url, log, peak }
    }

    pub fn requests(&self) -> Vec<Seen> {
        self.log.lock().unwrap().clone()
    }
}

fn serve(stream: TcpStream, handler: &dyn Fn(&Seen) -> Reply, log: &Mutex<Vec<Seen>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((n, v)) = line.split_once(':') {
            headers.push((n.trim().to_string(), v.trim().to_string()));
        }
    }
    let seen = {
        let mut log = log.lock().unwrap();
        let hit = log.iter().filter(|s| s.path == path).count();
        let seen = Seen { path, headers, hit };
        log.push(seen.clone());
        seen
    };
    let reply = handler(&seen);
    if let Some(pause) = reply.silent {
        thread::sleep(pause);
        return;
    }
    let mut stream = stream;
    let mut head = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", reply.status);
    if !reply.no_length {
        head += &format!("Content-Length: {}\r\n", reply.body.len());
    }
    for (n, v) in &reply.headers {
        head += &format!("{n}: {v}\r\n");
    }
    head += "\r\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let end = reply.cut.unwrap_or(reply.body.len()).min(reply.body.len());
    let mut body = &reply.body[..end];
    if let Some((after, pause)) = reply.stall {
        let (first, rest) = body.split_at(after.min(body.len()));
        let _ = stream.write_all(first);
        thread::sleep(pause);
        body = rest;
    }
    if let Some((chunk, pause)) = reply.slow {
        for part in body.chunks(chunk) {
            if stream.write_all(part).is_err() {
                return;
            }
            thread::sleep(pause);
        }
    } else {
        let _ = stream.write_all(body);
    }
}

pub fn config() -> Config {
    Config {
        connect_timeout: Duration::from_secs(2),
        response_timeout: Duration::from_millis(600),
        idle_timeout: Duration::from_millis(400),
        api_deadline: Duration::from_secs(3),
        stall_notice: Duration::from_millis(100),
        retry_delay: Duration::from_millis(10),
        max_retry_delay: Duration::from_millis(50),
        hosts: HostPolicy {
            hosts: vec!["127.0.0.1".into()],
            allow_plain_loopback: true,
        },
        proxy: ProxyMode::Direct,
        has_route: || true,
        ..Config::default()
    }
}

pub fn client() -> Client {
    Client::new(config())
}

pub fn sha(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "kikita-net-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn names(&self) -> Vec<String> {
        names(&self.0)
    }
}

pub fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

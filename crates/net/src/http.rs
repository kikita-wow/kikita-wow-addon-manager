//! Один запрос GET: проверка адресов, перенаправления, разбор ошибок.
//! Сеть работает в отдельном потоке, поэтому отмена не ждёт тайм-аута.

use std::{
    io::{self, Read},
    net::UdpSocket,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ureq::{
    http::Uri,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

use crate::{BadResponse, Cancel, Error, Stage, github};

const TICK: Duration = Duration::from_millis(20);
const CHUNK: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 5;
/// Окно лимита GitHub — час; более далёкий срок означает неверные часы или данные.
pub(crate) const MAX_LIMIT_SECS: u64 = 3600;
const DEFAULT_LIMIT_SECS: u64 = 60;

/// Свободные байты на диске с этой папкой, если известны.
pub type FreeSpace = Arc<dyn Fn(&std::path::Path) -> Option<u64> + Send + Sync>;

/// Разрешённые адреса. Без TLS допускается только петлевой адрес.
#[derive(Clone, Debug)]
pub struct HostPolicy {
    /// Имя целиком; с точкой в начале (`.example.com`) — любой поддомен.
    pub hosts: Vec<String>,
    pub allow_plain_loopback: bool,
}

impl Default for HostPolicy {
    fn default() -> Self {
        Self {
            hosts: github::HOSTS.iter().map(|h| h.to_string()).collect(),
            allow_plain_loopback: false,
        }
    }
}

impl HostPolicy {
    /// Возвращает имя хоста разрешённого адреса.
    pub fn check(&self, url: &str) -> Result<String, Error> {
        let forbidden = || Error::ForbiddenUrl { url: url.into() };
        let uri: Uri = url.parse().map_err(|_| forbidden())?;
        let host = uri.host().ok_or_else(forbidden)?.to_ascii_lowercase();
        let userinfo = uri.authority().is_some_and(|a| a.as_str().contains('@'));
        let listed = self.hosts.iter().any(|h| {
            h.eq_ignore_ascii_case(&host) || h.starts_with('.') && host.ends_with(h.as_str())
        });
        let scheme_ok = match uri.scheme_str() {
            Some("https") => true,
            Some("http") => {
                self.allow_plain_loopback && matches!(host.as_str(), "127.0.0.1" | "localhost")
            }
            _ => false,
        };
        if listed && scheme_ok && !userinfo {
            Ok(host)
        } else {
            Err(forbidden())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyMode {
    /// Переменные окружения и прокси Windows.
    System,
    Direct,
}

#[derive(Clone)]
pub struct Config {
    /// Без личных данных.
    pub user_agent: String,
    pub connect_timeout: Duration,
    pub response_timeout: Duration,
    /// Сколько ждать очередной порции данных; общий срок загрузки не ограничен.
    pub idle_timeout: Duration,
    /// Общий срок коротких запросов к API.
    pub api_deadline: Duration,
    /// Сколько молчания считать состоянием «жду сервер».
    pub stall_notice: Duration,
    /// Попытки подряд без продвижения.
    pub attempts: u32,
    /// Сколько новых байт считать продвижением загрузки: счётчик попыток начинается заново.
    pub progress_step: u64,
    /// Общий предел попыток загрузки у одного источника.
    pub max_attempts: u32,
    pub retry_delay: Duration,
    pub max_retry_delay: Duration,
    pub hosts: HostPolicy,
    pub proxy: ProxyMode,
    /// Есть ли маршрут наружу: отличает «нет сети» от «адрес не найден».
    pub has_route: fn() -> bool,
    /// Свободное место на диске; даёт платформенный слой.
    pub free_space: Option<FreeSpace>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            user_agent: "KikitaWoWAddonManager".into(),
            connect_timeout: Duration::from_secs(15),
            response_timeout: Duration::from_secs(30),
            idle_timeout: Duration::from_secs(30),
            api_deadline: Duration::from_secs(45),
            stall_notice: Duration::from_secs(3),
            attempts: 3,
            progress_step: 128 * 1024,
            max_attempts: 200,
            retry_delay: Duration::from_secs(2),
            max_retry_delay: Duration::from_secs(20),
            hosts: HostPolicy::default(),
            proxy: ProxyMode::System,
            has_route: system_has_route,
            free_space: None,
        }
    }
}

/// `connect` для UDP только ищет маршрут и ничего не отправляет.
/// Адреса — зарезервированные для документации (RFC 5737, RFC 3849).
fn system_has_route() -> bool {
    [
        ("0.0.0.0:0", "192.0.2.1:53"),
        ("[::]:0", "[2001:db8::1]:53"),
    ]
    .iter()
    .any(|(local, remote)| UdpSocket::bind(local).is_ok_and(|s| s.connect(remote).is_ok()))
}

pub fn unix_now() -> u64 {
    secs(SystemTime::now())
}

pub(crate) fn secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Нужные поля ответа.
#[derive(Clone, Debug, Default)]
pub(crate) struct Head {
    pub status: u16,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_length: Option<u64>,
    pub content_range: Option<String>,
    pub content_type: Option<String>,
    pub retry_after: Option<u64>,
    pub ratelimit_remaining: Option<u64>,
    pub ratelimit_reset: Option<u64>,
}

impl Head {
    /// Ошибка по коду ответа; `None` для 2xx и 304.
    pub fn error(&self, now: u64) -> Option<Error> {
        let status = self.status;
        let limited = status == 429
            || (status == 403
                && (self.ratelimit_remaining == Some(0) || self.retry_after.is_some()));
        Some(match status {
            200..=299 | 304 => return None,
            _ if limited => Error::RateLimited {
                until: now.saturating_add(
                    self.retry_after
                        .or(self.ratelimit_reset.map(|t| t.saturating_sub(now)))
                        .filter(|wait| *wait > 0)
                        .unwrap_or(DEFAULT_LIMIT_SECS)
                        .min(MAX_LIMIT_SECS),
                ),
            },
            404 | 410 => Error::NotFound,
            511 => Error::BadResponse(BadResponse::Portal),
            500..=599 => Error::Server {
                status,
                retry_after: self.retry_after,
            },
            _ => Error::Http { status },
        })
    }
}

enum Message {
    Head(Box<Head>),
    Data(Vec<u8>),
    End,
    Fail(Error),
}

/// Идущий запрос. Брошенный объект останавливает рабочий поток не позже тайм-аута чтения.
pub(crate) struct Call {
    rx: mpsc::Receiver<Message>,
    host: String,
}

pub(crate) enum Event {
    Data(Vec<u8>),
    End,
    /// Пока тихо.
    Idle,
}

impl Call {
    fn next(&self, cancel: &Cancel) -> Result<Option<Message>, Error> {
        cancel.check()?;
        match self.rx.recv_timeout(TICK) {
            Ok(Message::Fail(e)) => Err(e),
            Ok(message) => Ok(Some(message)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::Connection {
                host: self.host.clone(),
            }),
        }
    }

    pub fn head(&self, cancel: &Cancel, mut idle: impl FnMut()) -> Result<Head, Error> {
        loop {
            match self.next(cancel)? {
                Some(Message::Head(head)) => return Ok(*head),
                Some(_) => return Err(Error::BadResponse(BadResponse::Malformed)),
                None => idle(),
            }
        }
    }

    pub fn body(&self, cancel: &Cancel) -> Result<Event, Error> {
        Ok(match self.next(cancel)? {
            Some(Message::Data(data)) => Event::Data(data),
            Some(Message::End) => Event::End,
            Some(_) => return Err(Error::BadResponse(BadResponse::Malformed)),
            None => Event::Idle,
        })
    }
}

#[derive(Clone)]
pub struct Client {
    pub config: Arc<Config>,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(config: Config) -> Self {
        let mut builder = ureq::Agent::config_builder()
            .user_agent(config.user_agent.as_str())
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_resolve(Some(config.connect_timeout))
            .timeout_connect(Some(config.connect_timeout))
            .timeout_recv_response(Some(config.response_timeout))
            .timeout_per_read(Some(config.idle_timeout))
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            );
        if config.proxy == ProxyMode::Direct {
            builder = builder.proxy(None);
        }
        Self {
            agent: builder.build().into(),
            config: Arc::new(config),
        }
    }

    /// `deadline` ограничивает весь запрос и нужен только коротким запросам.
    pub(crate) fn get(
        &self,
        url: &str,
        headers: Vec<(&'static str, String)>,
        deadline: Option<Duration>,
    ) -> Result<Call, Error> {
        let host = self.config.hosts.check(url)?;
        let (tx, rx) = mpsc::sync_channel(8);
        let client = self.clone();
        let url = url.to_string();
        thread::Builder::new()
            .name("kikita-net".into())
            .spawn(move || {
                if let Err(e) = client.run(url, &headers, deadline, &tx) {
                    // Получатель мог уже отменить запрос.
                    let _ = tx.send(Message::Fail(e));
                }
            })
            .map_err(|_| Error::Connection { host: host.clone() })?;
        Ok(Call { rx, host })
    }

    fn run(
        &self,
        mut url: String,
        headers: &[(&'static str, String)],
        deadline: Option<Duration>,
        tx: &mpsc::SyncSender<Message>,
    ) -> Result<(), Error> {
        let started = Instant::now();
        for _ in 0..=MAX_REDIRECTS {
            let host = self.config.hosts.check(&url)?;
            let mut request = self.agent.get(&url).header("Accept-Encoding", "identity");
            for (name, value) in headers {
                request = request.header(*name, value);
            }
            if let Some(limit) = deadline {
                let left = limit.saturating_sub(started.elapsed());
                request = request
                    .config()
                    .timeout_global(Some(left.max(Duration::from_millis(1))))
                    .build();
            }
            let response = request
                .call()
                .map_err(|e| self.classify(e, &host, Stage::Response))?;
            let text = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            };
            let number = |name: &str| text(name).and_then(|v| v.trim().parse::<u64>().ok());
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = text("location").ok_or(Error::BadResponse(BadResponse::Redirect))?;
                url = resolve(&url, &location)?;
                continue;
            }
            let head = Head {
                status,
                etag: text("etag"),
                last_modified: text("last-modified"),
                content_length: number("content-length"),
                content_range: text("content-range"),
                content_type: text("content-type"),
                retry_after: number("retry-after"),
                ratelimit_remaining: number("x-ratelimit-remaining"),
                ratelimit_reset: number("x-ratelimit-reset"),
            };
            let with_body = matches!(status, 200 | 206);
            if tx.send(Message::Head(Box::new(head))).is_err() {
                return Ok(());
            }
            if with_body {
                let mut body = response.into_body();
                let mut reader = body.as_reader();
                let mut buffer = vec![0; CHUNK];
                loop {
                    let n = match reader.read(&mut buffer) {
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            return Err(self.classify(ureq::Error::from(e), &host, Stage::Data));
                        }
                    };
                    if n == 0 {
                        break;
                    }
                    if tx.send(Message::Data(buffer[..n].to_vec())).is_err() {
                        return Ok(());
                    }
                }
            }
            let _ = tx.send(Message::End);
            return Ok(());
        }
        Err(Error::BadResponse(BadResponse::Redirect))
    }

    fn classify(&self, error: ureq::Error, host: &str, stage: Stage) -> Error {
        let host = host.to_string();
        let no_route = || !(self.config.has_route)();
        let dns = |host: String| {
            if no_route() {
                Error::Offline
            } else {
                Error::HostNotFound { host }
            }
        };
        match error {
            ureq::Error::HostNotFound => dns(host),
            ureq::Error::Timeout(kind) => {
                let stage = match kind {
                    ureq::Timeout::Resolve | ureq::Timeout::Connect => Stage::Connect,
                    ureq::Timeout::RecvResponse => Stage::Response,
                    _ => stage,
                };
                if stage == Stage::Connect && no_route() {
                    Error::Offline
                } else {
                    Error::Timeout { host, stage }
                }
            }
            ureq::Error::Io(e) => {
                use io::ErrorKind as K;
                let text = e.to_string();
                // Коды getaddrinfo в Windows и текст std в Unix.
                if matches!(e.raw_os_error(), Some(11001..=11004))
                    || text.contains("lookup address information")
                {
                    dns(host)
                } else if matches!(
                    e.kind(),
                    K::NetworkUnreachable | K::NetworkDown | K::HostUnreachable
                ) {
                    Error::Offline
                } else if matches!(e.kind(), K::TimedOut | K::WouldBlock) {
                    Error::Timeout { host, stage }
                } else {
                    Error::Connection { host }
                }
            }
            // Вежливо закрытое посреди рукопожатия соединение — обрыв, а не плохой сертификат.
            ureq::Error::NativeTls(e)
                if e.to_string()
                    .to_ascii_lowercase()
                    .contains("unexpected eof") =>
            {
                Error::Connection { host }
            }
            ureq::Error::NativeTls(e) => tls_error(host, e.to_string()),
            ureq::Error::Tls(e) => tls_error(host, e.to_string()),
            ureq::Error::BadUri(url) => Error::ForbiddenUrl { url },
            ureq::Error::Protocol(_) | ureq::Error::LargeResponseHeader(..) => {
                Error::BadResponse(BadResponse::Malformed)
            }
            _ => Error::Connection { host },
        }
    }
}

/// Коды SChannel/CryptoAPI «срок действия» и тексты OpenSSL.
fn tls_error(host: String, detail: String) -> Error {
    const CLOCK: &[&str] = &[
        "-2146762495", // CERT_E_EXPIRED
        "-2146893016", // SEC_E_CERT_EXPIRED
        "certificate has expired",
        "certificate is not yet valid",
    ];
    Error::Tls {
        host,
        clock_suspect: CLOCK.iter().any(|mark| detail.contains(mark)),
        detail,
    }
}

fn resolve(base: &str, location: &str) -> Result<String, Error> {
    let absolute = location.split_once("://").is_some_and(|(scheme, _)| {
        scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    });
    if absolute {
        return Ok(location.into());
    }
    let bad = || Error::BadResponse(BadResponse::Redirect);
    let uri: Uri = base.parse().map_err(|_| bad())?;
    let scheme = uri.scheme_str().ok_or_else(bad)?;
    if location.starts_with("//") {
        return Ok(format!("{scheme}:{location}"));
    }
    if !location.starts_with('/') {
        return Err(bad());
    }
    let authority = uri.authority().ok_or_else(bad)?;
    Ok(format!("{scheme}://{authority}{location}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(has_route: fn() -> bool) -> Client {
        Client::new(Config {
            has_route,
            ..Config::default()
        })
    }

    fn io_error(kind: io::ErrorKind) -> ureq::Error {
        ureq::Error::Io(io::Error::from(kind))
    }

    #[test]
    fn o03_no_network_differs_from_unknown_host() {
        let offline = client(|| false);
        let online = client(|| true);
        let classify = |c: &Client, e| c.classify(e, "h", Stage::Response);
        assert_eq!(
            classify(&offline, ureq::Error::HostNotFound),
            Error::Offline
        );
        assert_eq!(
            classify(&online, ureq::Error::HostNotFound),
            Error::HostNotFound { host: "h".into() }
        );
        assert_eq!(
            classify(&online, io_error(io::ErrorKind::NetworkUnreachable)),
            Error::Offline
        );
    }

    #[test]
    fn o04_reset_is_connection_error() {
        let c = client(|| true);
        assert_eq!(
            c.classify(
                io_error(io::ErrorKind::ConnectionReset),
                "h",
                Stage::Response
            ),
            Error::Connection { host: "h".into() }
        );
    }

    #[test]
    fn o10_expired_certificate_hints_at_clock() {
        let clock = |text: &str| {
            matches!(
                tls_error("h".into(), text.into()),
                Error::Tls {
                    clock_suspect: true,
                    ..
                }
            )
        };
        assert!(clock("expired (os error -2146762495)"));
        assert!(clock("certificate is not yet valid"));
        assert!(!clock("untrusted root (os error -2146762487)"));
    }

    #[test]
    fn default_policy_allows_only_github_over_tls() {
        let policy = HostPolicy::default();
        assert!(policy.check("https://github.com/a").is_ok());
        for bad in [
            "http://github.com/a",
            "https://github.com.evil.example/a",
            "https://user@github.com/a",
            "http://127.0.0.1/a",
            "file:///c",
        ] {
            assert!(policy.check(bad).is_err(), "{bad}");
        }
    }
}

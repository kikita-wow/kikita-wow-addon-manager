//! Ход загрузки: скорость, остаток и формат строки. Время передаётся снаружи.

use std::collections::VecDeque;

use super::i18n::{Lang, tr};

const WINDOW_MS: u64 = 5000;
const QUIET_MS: u64 = 1000;
const ETA_AFTER_MS: u64 = 2000;
const ETA_EVERY_MS: u64 = 1000;
const WAIT_AFTER_MS: u64 = 5000;
/// Нет данных так долго — попытка считается сорванной.
const STALL_LIMIT_MS: u64 = 30_000;
pub const ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Eta {
    FewSeconds,
    Seconds(u64),
    Minutes(u64),
}

impl Eta {
    /// Округление: меньше 10 с — «несколько секунд», дальше до 5 с, затем минуты.
    pub fn from_seconds(s: f64) -> Eta {
        if s < 10.0 {
            Eta::FewSeconds
        } else if s < 57.5 {
            Eta::Seconds((s / 5.0).round() as u64 * 5)
        } else {
            Eta::Minutes((s / 60.0).round().max(1.0) as u64)
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct Meter {
    samples: VecDeque<(u64, u64)>,
    last_data: u64,
    eta: Option<(u64, Eta)>,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct View {
    pub percent: Option<u8>,
    pub done: u64,
    pub total: Option<u64>,
    /// Байт в секунду за последние секунды.
    pub speed: Option<f64>,
    pub eta: Option<Eta>,
    pub waiting: bool,
    pub retry: Option<u8>,
    /// Быстрая загрузка не мигает цифрами.
    pub quiet: bool,
}

impl Meter {
    /// `done` — всего получено байт к моменту `now` (мс от начала).
    pub fn observe(&mut self, now: u64, done: u64, total: Option<u64>) {
        let grew = self.samples.back().is_none_or(|s| done > s.1);
        if grew {
            self.last_data = now;
        }
        self.samples.push_back((now, done));
        while self.samples.len() > 2 && self.samples[1].0 + WINDOW_MS <= now {
            self.samples.pop_front();
        }
        let due = self.eta.is_none_or(|(at, _)| at + ETA_EVERY_MS <= now);
        if now >= ETA_AFTER_MS
            && due
            && let (Some(total), Some(speed)) = (total, self.speed())
            && speed > 0.0
        {
            let left = total.saturating_sub(done) as f64 / speed;
            self.eta = Some((now, Eta::from_seconds(left)));
        }
    }

    pub fn speed(&self) -> Option<f64> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let span = last.0.saturating_sub(first.0);
        (span > 0).then(|| last.1.saturating_sub(first.1) as f64 * 1000.0 / span as f64)
    }

    pub fn view(&self, now: u64, done: u64, total: Option<u64>) -> View {
        let waiting = now >= self.last_data + WAIT_AFTER_MS;
        View {
            percent: total
                .filter(|&t| t > 0)
                .map(|t| (done.min(t) * 100 / t) as u8),
            done,
            total,
            speed: self.speed().filter(|_| !waiting),
            eta: self
                .eta
                .map(|e| e.1)
                .filter(|_| !waiting && total.is_some()),
            waiting,
            retry: None,
            quiet: now < QUIET_MS,
        }
    }
}

/// Что отдала сеть за один шаг.
#[allow(dead_code)] // DiskFull отдаст настоящее ядро
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chunk {
    Data(u64),
    Stall,
    Drop,
    DiskFull,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tick {
    More,
    Done,
    /// Обрыв, начата новая попытка с места обрыва.
    Retry,
    Failed {
        stalled: bool,
    },
    DiskFull,
}

/// Одна загрузка с повторами и докачкой.
#[derive(Clone, Debug)]
pub struct Transfer {
    pub size: u64,
    /// Сервер сообщил размер.
    pub known: bool,
    pub done: u64,
    pub attempt: u8,
    pub retrying: bool,
    now: u64,
    last_data: u64,
    meter: Meter,
}

impl Transfer {
    pub fn new(size: u64, known: bool) -> Transfer {
        let mut meter = Meter::default();
        meter.observe(0, 0, known.then_some(size));
        Transfer {
            size,
            known,
            done: 0,
            attempt: 1,
            retrying: false,
            now: 0,
            last_data: 0,
            meter,
        }
    }

    pub fn left(&self) -> u64 {
        self.size - self.done
    }

    pub fn tick(&mut self, ms: u64, chunk: Chunk) -> Tick {
        self.now += ms;
        match chunk {
            Chunk::Data(bytes) => {
                self.retrying = false;
                self.last_data = self.now;
                self.done = (self.done + bytes).min(self.size);
            }
            Chunk::DiskFull => return Tick::DiskFull,
            Chunk::Drop => return self.fail(false),
            Chunk::Stall if self.now >= self.last_data + STALL_LIMIT_MS => return self.fail(true),
            Chunk::Stall => {}
        }
        self.meter.observe(self.now, self.done, self.total());
        if self.done >= self.size {
            Tick::Done
        } else {
            Tick::More
        }
    }

    fn fail(&mut self, stalled: bool) -> Tick {
        if self.attempt >= ATTEMPTS {
            return Tick::Failed { stalled };
        }
        self.attempt += 1;
        self.retrying = true;
        self.last_data = self.now;
        Tick::Retry
    }

    pub fn total(&self) -> Option<u64> {
        self.known.then_some(self.size)
    }

    pub fn view(&self) -> View {
        let mut view = self.meter.view(self.now, self.done, self.total());
        if self.retrying {
            view.retry = Some(self.attempt);
            view.quiet = false;
        }
        view
    }
}

fn number(lang: Lang, value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    let text = if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.1}")
    };
    text.replace('.', tr(lang, "num.decimal"))
}

/// Всегда с одним знаком: «2,0», чтобы строка не меняла ширину на ровных числах.
fn tenths(lang: Lang, value: f64) -> String {
    format!("{value:.1}").replace('.', tr(lang, "num.decimal"))
}

fn fill(lang: Lang, key: &str, value: &str) -> String {
    tr(lang, key).replace("{0}", value)
}

/// Строка под полосой. `compact` — узкое окно: без «скачано из».
pub fn describe(lang: Lang, v: &View, compact: bool) -> String {
    const MB: f64 = 1_000_000.0;
    if let Some(attempt) = v.retry {
        return tr(lang, "progress.retry")
            .replace("{0}", &attempt.to_string())
            .replace("{1}", &ATTEMPTS.to_string());
    }
    if v.quiet {
        return String::new();
    }
    let mut parts = Vec::new();
    if let Some(p) = v.percent {
        parts.push(format!("{p}%"));
    }
    /* без процента объём — единственный признак хода */
    if !compact || v.percent.is_none() {
        let done = tenths(lang, v.done as f64 / MB);
        parts.push(match v.total {
            Some(total) => tr(lang, "progress.of")
                .replace("{0}", &done)
                .replace("{1}", &number(lang, total as f64 / MB)),
            None => fill(lang, "progress.mb", &done),
        });
    }
    if let Some(speed) = v.speed {
        parts.push(fill(lang, "progress.speed", &tenths(lang, speed / MB)));
    }
    if v.waiting {
        parts.push(tr(lang, "progress.wait").into());
    } else {
        match v.eta {
            Some(Eta::FewSeconds) => parts.push(tr(lang, "progress.left-few").into()),
            Some(Eta::Seconds(s)) => parts.push(fill(lang, "progress.left-sec", &s.to_string())),
            Some(Eta::Minutes(m)) => parts.push(fill(lang, "progress.left-min", &m.to_string())),
            None => {}
        }
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    fn feed(t: &mut Transfer, chunks: &[Chunk]) {
        for &c in chunks {
            t.tick(500, c);
        }
    }

    #[test]
    fn steady() {
        let mut t = Transfer::new(32 * MB, true);
        feed(&mut t, &[Chunk::Data(900_000); 1]);
        assert_eq!(
            describe(Lang::Ru, &t.view(), false),
            "",
            "меньше секунды — без цифр"
        );
        feed(&mut t, &[Chunk::Data(900_000); 14]);
        let v = t.view();
        assert_eq!(v.percent, Some(42));
        assert_eq!(v.eta, Some(Eta::Seconds(10)));
        assert_eq!(
            describe(Lang::Ru, &v, false),
            "42% · 13,5 из 32 МБ · 1,8 МБ/с · осталось около 10 с"
        );
        assert_eq!(
            describe(Lang::En, &v, false),
            "42% · 13.5 of 32 MB · 1.8 MB/s · about 10 s left"
        );
        assert_eq!(
            describe(Lang::Ru, &v, true),
            "42% · 1,8 МБ/с · осталось около 10 с"
        );
    }

    #[test]
    fn jagged_is_smoothed_and_eta_does_not_jump() {
        let mut t = Transfer::new(100 * MB, true);
        let mut changes = Vec::new();
        for i in 0..40 {
            let bytes = if i % 2 == 0 { 1_800_000 } else { 200_000 };
            t.tick(500, Chunk::Data(bytes));
            changes.push(t.view().eta);
        }
        let speed = t.view().speed.unwrap();
        assert!((1.7e6..2.3e6).contains(&speed), "{speed}");
        /* не чаще раза в секунду */
        for pair in changes.windows(3) {
            assert!(!(pair[0] != pair[1] && pair[1] != pair[2]), "{pair:?}");
        }
    }

    #[test]
    fn stall_waits_then_retries_and_keeps_percent() {
        let mut t = Transfer::new(32 * MB, true);
        feed(&mut t, &[Chunk::Data(MB); 8]);
        feed(&mut t, &[Chunk::Stall; 10]);
        assert!(t.view().waiting);
        assert!(describe(Lang::Ru, &t.view(), false).ends_with("Жду ответ сервера…"));
        let mut last = Tick::More;
        while last == Tick::More {
            last = t.tick(500, Chunk::Stall);
        }
        assert_eq!(last, Tick::Retry);
        assert_eq!(t.view().percent, Some(25), "докачка с места обрыва");
        assert_eq!(
            describe(Lang::Ru, &t.view(), false),
            "Соединение прервалось, пробую снова (2 из 3)"
        );
        assert_eq!(t.tick(500, Chunk::Drop), Tick::Retry);
        assert_eq!(t.tick(500, Chunk::Drop), Tick::Failed { stalled: false });
    }

    #[test]
    fn unknown_size_and_rounding() {
        let mut t = Transfer::new(32 * MB, false);
        feed(&mut t, &[Chunk::Data(MB); 10]);
        let v = t.view();
        assert_eq!((v.percent, v.eta), (None, None));
        assert_eq!(describe(Lang::En, &v, false), "10.0 MB · 2.0 MB/s");
        assert_eq!(describe(Lang::En, &v, true), "10.0 MB · 2.0 MB/s");
        assert_eq!(Eta::from_seconds(9.9), Eta::FewSeconds);
        assert_eq!(Eta::from_seconds(13.0), Eta::Seconds(15));
        assert_eq!(Eta::from_seconds(59.0), Eta::Minutes(1));
        assert_eq!(Eta::from_seconds(200.0), Eta::Minutes(3));
    }

    #[test]
    fn disk_full() {
        let mut t = Transfer::new(MB, true);
        assert_eq!(t.tick(500, Chunk::DiskFull), Tick::DiskFull);
    }
}

//! Расчёт хода загрузки. Время (от любого начала отсчёта) передаётся снаружи.

use std::{collections::VecDeque, time::Duration};

const WINDOW: Duration = Duration::from_secs(5);
const SAMPLE: Duration = Duration::from_millis(100);
const SPEED_AFTER: Duration = Duration::from_millis(500);
const ETA_AFTER: Duration = Duration::from_secs(2);
const ETA_EVERY: Duration = Duration::from_secs(1);
const EMIT_EVERY: Duration = Duration::from_millis(100);
/// Доля новой оценки в показываемом времени: гасит скачки.
const ETA_WEIGHT: f64 = 0.3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Downloading,
    /// Соединяемся или данные перестали идти.
    Waiting,
    Retrying {
        attempt: u32,
        of: u32,
    },
    Verifying,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    /// Байт в секунду.
    pub speed: Option<u64>,
    pub eta: Option<Duration>,
    pub phase: Phase,
}

impl Progress {
    /// Только при известном размере.
    pub fn percent(&self) -> Option<u8> {
        let total = self.total.filter(|t| *t > 0)?;
        Some((u128::from(self.done.min(total)) * 100 / u128::from(total)) as u8)
    }
}

#[derive(Debug, Default)]
pub struct Tracker {
    done: u64,
    total: Option<u64>,
    phase: Phase,
    samples: VecDeque<(Duration, u64)>,
    eta: Option<(Duration, Duration)>,
    emitted: Option<(Duration, Phase)>,
}

impl Tracker {
    /// Новый отрезок (первый запрос, докачка, повтор): уже имеющееся не входит в скорость.
    pub fn restart(&mut self, now: Duration, done: u64, total: Option<u64>) {
        self.done = done;
        self.total = total;
        self.samples.clear();
        self.samples.push_back((now, done));
        self.eta = None;
    }

    pub fn advance(&mut self, now: Duration, done: u64) {
        // Паузу не считаем в скорости, иначе оценка времени прыгает.
        if self.phase != Phase::Downloading {
            self.restart(now, self.done, self.total);
        }
        self.done = done;
        self.phase = Phase::Downloading;
        match self.samples.back() {
            Some((at, _)) if now.saturating_sub(*at) < SAMPLE => {}
            _ => self.samples.push_back((now, done)),
        }
    }

    pub fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
        if phase != Phase::Downloading {
            self.eta = None;
        }
    }

    fn speed(&mut self, now: Duration) -> Option<u64> {
        // Оставляем последний замер до начала окна как точку отсчёта.
        while self.samples.len() > 1 && now.saturating_sub(self.samples[1].0) >= WINDOW {
            self.samples.pop_front();
        }
        let (at, done) = *self.samples.front()?;
        let span = now.saturating_sub(at);
        (span >= SPEED_AFTER)
            .then(|| (self.done.saturating_sub(done) as f64 / span.as_secs_f64()) as u64)
    }

    fn eta(&mut self, now: Duration, speed: Option<u64>) -> Option<Duration> {
        if self.phase != Phase::Downloading {
            return None;
        }
        if let Some((at, value)) = self.eta
            && now.saturating_sub(at) < ETA_EVERY
        {
            return Some(value);
        }
        let first = self.samples.front()?.0;
        let (total, speed) = (self.total?, speed.filter(|s| *s > 0)?);
        if self.eta.is_none() && now.saturating_sub(first) < ETA_AFTER {
            return None;
        }
        let raw = total.saturating_sub(self.done) as f64 / speed as f64;
        let shown = match self.eta {
            Some((at, old)) => {
                let expected = old.saturating_sub(now.saturating_sub(at)).as_secs_f64();
                expected + (raw - expected) * ETA_WEIGHT
            }
            None => raw,
        };
        let value = Duration::from_secs(shown.max(0.0).ceil() as u64);
        self.eta = Some((now, value));
        Some(value)
    }

    pub fn snapshot(&mut self, now: Duration) -> Progress {
        let speed = match self.phase {
            Phase::Downloading | Phase::Waiting => self.speed(now),
            _ => None,
        };
        let eta = self.eta(now, speed);
        Progress {
            done: self.done,
            total: self.total,
            speed,
            eta,
            phase: self.phase,
        }
    }

    /// Событие для окна: не чаще 10 в секунду, смена состояния — сразу.
    pub fn poll(&mut self, now: Duration) -> Option<Progress> {
        if let Some((at, phase)) = self.emitted
            && phase == self.phase
            && now.saturating_sub(at) < EMIT_EVERY
        {
            return None;
        }
        self.emitted = Some((now, self.phase));
        Some(self.snapshot(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn s04_speed_and_eta_are_smooth() {
        let mut t = Tracker::default();
        t.restart(ms(0), 0, Some(100_000));
        let mut shown = Vec::new();
        for i in 1..=100 {
            // 1000 байт/с с рывками.
            let done = i * 100 + if i % 2 == 0 { 40 } else { 0 };
            t.advance(ms(i * 100), done);
            let p = t.snapshot(ms(i * 100));
            if i < 20 {
                assert_eq!(p.eta, None, "рано для оценки");
            } else {
                shown.push(p.eta.unwrap().as_secs());
            }
        }
        let speed = t.snapshot(ms(10_000)).speed.unwrap();
        assert!((950..=1050).contains(&speed), "{speed}");
        for pair in shown.windows(2) {
            assert!(pair[0].abs_diff(pair[1]) <= 3, "{shown:?}");
        }
        // Не чаще раза в секунду: ~9 разных значений за 8 секунд.
        shown.dedup();
        assert!(shown.len() <= 10, "{shown:?}");
    }

    #[test]
    fn s04_unknown_size_has_no_percent_or_eta() {
        let mut t = Tracker::default();
        t.restart(ms(0), 0, None);
        t.advance(ms(3000), 3000);
        let p = t.snapshot(ms(3000));
        assert_eq!((p.percent(), p.eta), (None, None));
        assert_eq!(p.speed, Some(1000));
    }

    #[test]
    fn s03_silence_drops_speed_and_eta() {
        let mut t = Tracker::default();
        t.restart(ms(0), 0, Some(10_000));
        t.advance(ms(1000), 1000);
        t.set_phase(Phase::Waiting);
        let p = t.snapshot(ms(20_000));
        assert_eq!((p.eta, p.speed), (None, Some(0)));
    }

    #[test]
    fn s04_resumed_bytes_do_not_inflate_speed() {
        let mut t = Tracker::default();
        t.restart(ms(0), 1_000_000, Some(2_000_000));
        t.advance(ms(1000), 1_001_000);
        assert_eq!(t.snapshot(ms(1000)).speed, Some(1000));
    }

    #[test]
    fn s04_events_are_rate_limited() {
        let mut t = Tracker::default();
        t.restart(ms(0), 0, None);
        let count = (0..1000)
            .filter(|i| {
                t.advance(ms(*i), *i);
                t.poll(ms(*i)).is_some()
            })
            .count();
        assert!(count <= 10, "{count}");
        t.set_phase(Phase::Verifying);
        assert!(t.poll(ms(1000)).is_some());
    }
}

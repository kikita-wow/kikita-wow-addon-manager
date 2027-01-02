use std::cell::Cell;

use super::*;

const PASSWORD: &str = "fictional-пароль";

/// Экран входа игры: два поля и курсор.
struct Screen {
    fields: [String; 2],
    focus: usize,
    /// Место курсора в каждом поле, в знаках.
    at: [usize; 2],
    sent: u32,
    loading: u32,
    closed: bool,
    disturbed: bool,
    verified: Res<()>,
    reply: Option<Answer>,
    /// Сколько нажатий окно ещё примет.
    accepts: u32,
}
impl Screen {
    /// Как `AccountLogin_OnShow`: с запомненным именем курсор в поле пароля.
    fn new(shown: Option<&str>) -> Self {
        Self {
            fields: [shown.unwrap_or_default().into(), String::new()],
            focus: usize::from(shown.is_some()),
            at: [shown.map_or(0, |s| s.chars().count()), 0],
            sent: 0,
            loading: 3,
            closed: false,
            disturbed: false,
            verified: Ok(()),
            reply: Some(Answer::Accepted),
            accepts: 1000,
        }
    }
    fn accept(&mut self) -> Res<()> {
        assert_eq!(self.loading, 0, "ввод до загрузки экрана");
        self.accepts = self.accepts.checked_sub(1).ok_or(E::InputInterrupted)?;
        Ok(())
    }
}
impl Window for Screen {
    fn ready(&mut self) -> Res<bool> {
        if self.closed {
            return Err(E::GameClosed);
        }
        self.loading = self.loading.saturating_sub(1);
        Ok(self.loading == 0)
    }
    fn disturbed(&mut self) -> bool {
        self.disturbed
    }
    fn verify(&mut self) -> Res<()> {
        self.verified
    }
    fn key(&mut self, key: Key) -> Res<()> {
        self.accept()?;
        match key {
            Key::Tab => self.focus = 1 - self.focus,
            Key::Home => self.at[self.focus] = 0,
            Key::Delete => {
                let at = self.at[self.focus];
                let field = &mut self.fields[self.focus];
                *field = field
                    .chars()
                    .enumerate()
                    .filter(|(i, _)| *i != at)
                    .map(|(_, c)| c)
                    .collect();
            }
            Key::Enter => self.sent += 1,
        }
        Ok(())
    }
    fn text(&mut self, units: &[u16]) -> Res<()> {
        self.accept()?;
        let typed = String::from_utf16_lossy(units);
        let (at, field) = (&mut self.at[self.focus], &mut self.fields[self.focus]);
        let head: String = field.chars().take(*at).collect();
        let tail: String = field.chars().skip(*at).collect();
        *field = head + &typed + &tail;
        *at += typed.chars().count();
        Ok(())
    }
    fn answer(&mut self) -> Option<Answer> {
        self.reply
    }
    fn wait(&mut self, _: Duration) {}
}

fn enter(w: &mut Screen, submit: bool) -> Res<LoginOutcome> {
    let shown = Some(w.fields[0].clone()).filter(|s| !s.is_empty());
    let read = || Ok(Secret::from_string(PASSWORD.into()));
    execute(
        w,
        "Tester",
        shown.as_deref(),
        submit,
        &|| true,
        &|| {},
        read,
    )
}

#[test]
fn both_fields_are_right_whatever_name_the_game_shows() {
    for shown in [None, Some("Tester"), Some("TESTER"), Some("кто-то-другой")] {
        let mut w = Screen::new(shown);
        assert_eq!(enter(&mut w, true), Ok(LoginOutcome::Accepted));
        assert!(w.fields[0].eq_ignore_ascii_case("Tester"), "{shown:?}");
        assert_eq!(w.fields[1], PASSWORD);
        assert_eq!(w.sent, 1);
    }
}

#[test]
fn fill_only_never_submits() {
    let mut w = Screen::new(Some("Tester"));
    assert_eq!(enter(&mut w, false), Ok(LoginOutcome::Filled));
    assert_eq!((w.fields[1].as_str(), w.sent), (PASSWORD, 0));
}

#[test]
fn refusal_is_reported_and_not_repeated() {
    for (reply, outcome) in [
        (Answer::Rejected, LoginOutcome::Rejected),
        (Answer::Refused, LoginOutcome::Refused),
    ] {
        let mut w = Screen::new(None);
        w.reply = Some(reply);
        assert_eq!(enter(&mut w, true), Ok(outcome));
        assert_eq!(w.sent, 1);
    }
}

#[test]
fn nothing_is_typed_after_a_click_a_change_or_a_closed_game() {
    type Spoil = fn(&mut Screen);
    let cases: [(Spoil, E); 3] = [
        (|w| w.disturbed = true, E::Disturbed),
        (
            |w| w.verified = Err(E::ServerConfigChanged),
            E::ServerConfigChanged,
        ),
        (|w| w.closed = true, E::GameClosed),
    ];
    for (spoil, error) in cases {
        let mut w = Screen::new(Some("Tester"));
        spoil(&mut w);
        assert_eq!(enter(&mut w, true), Err(error));
        assert_eq!((w.fields[1].as_str(), w.sent), ("", 0));
    }
}

#[test]
fn cancel_before_typing_types_nothing() {
    for after in 0..4 {
        let mut w = Screen::new(Some("Tester"));
        let calls = Cell::new(0);
        let allowed = || {
            calls.set(calls.get() + 1);
            calls.get() <= after
        };
        let read = || Ok(Secret::from_string(PASSWORD.into()));
        let result = execute(
            &mut w,
            "Tester",
            Some("Tester"),
            true,
            &allowed,
            &|| {},
            read,
        );
        assert_eq!(result, Ok(LoginOutcome::Cancelled));
        assert_eq!((w.fields[1].as_str(), w.sent), ("", 0));
    }
}

#[test]
fn a_lost_window_stops_before_the_password_is_sent() {
    let mut w = Screen::new(None);
    w.accepts = 2;
    assert_eq!(enter(&mut w, true), Err(E::InputInterrupted));
    assert_eq!((w.fields[1].as_str(), w.sent), ("", 0));
}

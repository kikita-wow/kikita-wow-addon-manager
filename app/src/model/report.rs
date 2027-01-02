//! «Сообщить об ошибке»: текст собирается только из разрешённых полей. Пути, имена
//! пользователя, аккаунта, сервера и персонажей в него не берутся. Сама программа ничего
//! не отправляет: игрок копирует текст или открывает страницу новой заявки.

use super::i18n::{Arg, Lang, Msg, tr};
use super::present::clock_text;
use super::store::{Level, Store};

/// Сколько последних записей журнала берётся.
const ENTRIES: usize = 15;
/// Предел адреса заявки: дальше GitHub отвечает ошибкой.
const URL_LIMIT: usize = 6000;

pub struct Report {
    pub title: String,
    pub body: String,
}

pub struct Link {
    pub url: String,
    /// В адрес вошло только начало текста.
    pub cut: bool,
}

/// `1.2` или `1.2.3`: всё прочее в поле версии может оказаться чем угодно.
fn version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Текстовые вставки журнала — только названия из описаний и номера версий.
fn safe(store: &Store, msg: &Msg) -> Msg {
    let known = |text: &str| {
        version(text)
            || text == store.game.client.short
            || store
                .catalog
                .addons
                .iter()
                .any(|a| text == a.name || text == a.short)
    };
    Msg {
        key: msg.key,
        args: msg
            .args
            .iter()
            .map(|arg| match arg {
                Arg::Text(text) if !known(text) => Arg::Text("…".into()),
                other => other.clone(),
            })
            .collect(),
    }
}

fn code(key: &str) -> &str {
    key.strip_prefix("case.").unwrap_or(key)
}

pub fn build(store: &Store, lang: Lang, program: &str, system: &str) -> Report {
    let t = |key: &'static str| tr(lang, key);
    let last = store
        .journal
        .iter()
        .rev()
        .find(|e| e.level == Level::Error)
        .map(|e| code(e.text.key));
    let client = if store.game.valid {
        format!(
            "{} ({})",
            store.game.client.title,
            store.game.client.version_text()
        )
    } else {
        t("report.no-game").into()
    };
    let mut body = format!(
        "{}\n\n\n{}: {program}\n{}: {system}\n{}: {client}\n{}: {}\n\n{}:\n",
        t("report.what"),
        t("report.program"),
        t("report.system"),
        t("report.client"),
        t("report.code"),
        last.unwrap_or(t("report.none")),
        t("report.addons"),
    );
    for addon in &store.addons {
        let installed = match &addon.installed {
            None => t("report.absent"),
            Some(v) if version(v) => v,
            Some(_) => "?",
        };
        body.push_str(&format!("- {}: {installed}\n", addon.info.short));
    }
    body.push_str(&format!("\n{}:\n", t("report.journal")));
    /* новые сверху: при обрезке адреса пропадают самые старые */
    for entry in store.journal.iter().rev().take(ENTRIES) {
        let level = match entry.level {
            Level::Info => "info",
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Error => "error",
        };
        body.push_str(&format!(
            "{} {level} [{}] {}\n",
            clock_text(entry.time),
            code(entry.text.key),
            safe(store, &entry.text).render(lang).replace('\n', " "),
        ));
    }
    let title = match last {
        Some(code) => format!("{} {code}", t("report.issue")),
        None => t("report.issue-plain").into(),
    };
    Report { title, body }
}

/// Только `https://github.com/владелец/имя`.
/// Имя из адреса страницы на GitHub; чужие и лишние адреса не годятся.
pub fn author(address: &str) -> Option<&str> {
    let name = address.strip_prefix("https://github.com/")?;
    let good = |c: char| c.is_ascii_alphanumeric() || c == '-';
    (!name.is_empty() && name.chars().all(good)).then_some(name)
}

pub fn repository(address: &str) -> Option<&str> {
    let rest = address.strip_prefix("https://github.com/")?;
    let (owner, name) = rest.split_once('/')?;
    let good = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    (good(owner) && good(name)).then_some(address)
}

fn encode(c: char, out: &mut String) {
    let mut buffer = [0; 4];
    for &b in c.encode_utf8(&mut buffer).as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
}

/// Адрес новой заявки; `None` — репозиторий не задан или задан неверно.
pub fn link(address: &str, report: &Report, cut_note: &str) -> Option<Link> {
    let mut url = format!("{}/issues/new?title=", repository(address)?);
    report.title.chars().for_each(|c| encode(c, &mut url));
    url.push_str("&body=");
    let mut body = String::new();
    report.body.chars().for_each(|c| encode(c, &mut body));
    if url.len() + body.len() <= URL_LIMIT {
        url.push_str(&body);
        return Some(Link { url, cut: false });
    }
    let mut tail = String::new();
    format!("\n{cut_note}")
        .chars()
        .for_each(|c| encode(c, &mut tail));
    /* обрезаем целыми символами, чтобы не разорвать UTF-8 */
    for c in report.body.chars() {
        let mut one = String::new();
        encode(c, &mut one);
        if url.len() + one.len() + tail.len() > URL_LIMIT {
            break;
        }
        url.push_str(&one);
    }
    url.push_str(&tail);
    Some(Link { url, cut: true })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::store::Entry;

    const REPO: &str = "https://github.com/owner/name";

    #[test]
    fn private_data_stays_out() {
        let secrets = [
            "Vasiliy",
            r"C:\Users\Vasiliy\Games\WoW",
            "/home/vasiliy/wow",
            "vasya@mail.example",
            "logon.myrealm.example",
            "192.168.10.20",
            "Frostmourne",
            "Arthasdk",
            "hunter2secret",
        ];
        let mut store = Store::scenario("updates", || 3661);
        store.game.path = secrets[1].into();
        store.addons[0].installed = Some(secrets[1].into());
        for secret in secrets {
            for key in ["case.U20", "raw", "sum.done"] {
                store.journal.push(Entry {
                    time: 3661,
                    level: Level::Error,
                    text: Msg::with(key, [Arg::Text(secret.into()), Arg::Text(secret.into())]),
                });
            }
        }
        for lang in [Lang::Ru, Lang::En] {
            let report = build(&store, lang, "1.0.0", "Windows 11");
            let link = link(REPO, &report, "cut").unwrap();
            let all = format!("{}\n{}\n{}", report.title, report.body, link.url);
            for secret in secrets {
                assert!(!all.contains(secret), "{secret}");
            }
            assert!(!all.contains("Users"));
            assert!(report.body.contains("01:01:01 error [sum.done]"));
            assert!(report.body.contains("Windows 11"));
        }
    }

    #[test]
    fn versions_and_names_survive() {
        let store = Store::scenario("updates", || 0);
        let name = store.catalog.addons[0].short;
        let msg = Msg::with("raw", [Arg::from(name), Arg::from("1.2.3")]);
        assert_eq!(safe(&store, &msg), msg);
        assert!(!version("10.0.0.1") && !version("abc") && version("0.4.2"));
    }

    #[test]
    fn long_text_is_cut_and_marked() {
        let report = Report {
            title: "t".into(),
            body: "Ж".repeat(5000),
        };
        let link = link(REPO, &report, "обрезано").unwrap();
        assert!(link.cut && link.url.len() <= URL_LIMIT);
        assert!(link.url.ends_with("%D0%BE"));
    }

    #[test]
    fn only_a_github_page_is_the_author() {
        assert_eq!(author("https://github.com/some-one1"), Some("some-one1"));
        for bad in [
            "",
            "https://github.com/",
            "https://github.com/a/b",
            "http://github.com/a",
            "https://example.org/a",
        ] {
            assert!(author(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_the_https_repository() {
        for bad in [
            "",
            "http://github.com/o/n",
            "https://evil.example/o/n",
            "https://github.com/o",
            "https://github.com/o/n/../x",
            "https://github.com/o/n?x=1",
            "https://github.com/../n",
            "https://github.com/o/n&calc",
        ] {
            assert!(repository(bad).is_none(), "{bad}");
        }
        let report = Report {
            title: "a&b #1".into(),
            body: "x".into(),
        };
        assert_eq!(
            link(REPO, &report, "").unwrap().url,
            "https://github.com/owner/name/issues/new?title=a%26b%20%231&body=x"
        );
    }
}

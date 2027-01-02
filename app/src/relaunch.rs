//! Аргументы запуска переживают перезапуск: помощник открывает программу без них.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Дольше замена и проба не идут; более старая запись забыта.
const MAX_AGE: Duration = Duration::from_secs(60 * 60);

/// Запустил помощник: он ждёт подтверждения и при неудаче вернёт прежнюю версию. Проба
/// без него (после сбоя питания) о своей ошибке должна сказать сама.
pub fn watched(args: &[OsString]) -> bool {
    args.iter().any(|a| a == "--kikita-update-trial")
}

pub fn path(exe: &Path) -> PathBuf {
    let mut name = exe.file_stem().unwrap_or_default().to_os_string();
    name.push(".relaunch.json");
    exe.with_file_name(name)
}

/// Окно открывается само: запуск в значок и сценарии нажатий не повторяются.
fn kept(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut items = args.iter();
    while let Some(arg) = items.next() {
        match arg.as_str() {
            "--autostart" | "--minimized" | "--launch-game" => {}
            "--demo" | "--open" => {
                items.next();
            }
            _ if arg.starts_with("--kikita-update-") => {}
            _ => out.push(arg.clone()),
        }
    }
    out
}

pub fn save(exe: &Path, args: &[String]) -> io::Result<()> {
    let data = serde_json::to_vec(&kept(args)).map_err(io::Error::other)?;
    std::fs::write(path(exe), data)
}

/// `Some` — запустил помощник (своих аргументов нет) и свежая запись есть. `keep` —
/// новая версия ещё на пробе: при возврате запись прочтёт прежняя.
pub fn restore(exe: &Path, args: &[OsString], keep: bool) -> Option<Vec<String>> {
    let ours = args
        .iter()
        .all(|a| a.to_string_lossy().starts_with("--kikita-update-"));
    if !ours {
        return None;
    }
    let file = path(exe);
    let age = std::fs::metadata(&file).ok()?.modified().ok()?.elapsed();
    let saved = std::fs::read(&file).ok()?;
    if !keep {
        let _ = std::fs::remove_file(&file);
    }
    if age.is_ok_and(|age| age > MAX_AGE) {
        return None;
    }
    serde_json::from_slice(&saved).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_survive_only_a_helper_restart() {
        let dir = std::env::temp_dir().join(format!("kikita-relaunch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        let args: Vec<String> = [
            "--real",
            "--launch-game",
            "--minimized",
            "--demo",
            "update-all",
            "--lang",
            "en",
        ]
        .map(String::from)
        .to_vec();
        save(&exe, &args).unwrap();
        assert_eq!(restore(&exe, &["--real".into()], false), None);
        let trial = [OsString::from("--kikita-update-trial")];
        assert!(watched(&trial) && !watched(&[]) && !watched(&["--real".into()]));
        let want = vec!["--real".to_string(), "--lang".into(), "en".into()];
        assert_eq!(restore(&exe, &trial, true), Some(want.clone()));
        assert_eq!(restore(&exe, &[], false), Some(want));
        assert_eq!(restore(&exe, &[], false), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

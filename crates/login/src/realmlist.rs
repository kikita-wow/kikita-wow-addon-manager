//! Адрес сервера входа из файлов клиента. Все найденные адреса должны совпадать с профилем.
//! Файлы клиента только читаются.

use std::fs;
use std::path::{Path, PathBuf};

use kikita_game::Client;

use crate::client::has_link;
use crate::error::{ErrorCode as E, Res};
use crate::identity::{CredentialKey, normalize_server};

fn endpoint_files(client: &Client, game: &Path) -> Res<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = client
        .realmlists
        .iter()
        .map(|parts| parts.iter().fold(game.to_path_buf(), |p, s| p.join(s)))
        .collect();
    let (dir, name) = client.locale_realmlist;
    for entry in fs::read_dir(game.join(dir)).map_err(|_| E::ServerUnconfirmed)? {
        let entry = entry.map_err(|_| E::ServerUnconfirmed)?;
        let locale = entry.file_name();
        let locale = locale.to_string_lossy();
        if locale.len() == 4 && locale.bytes().all(|c| c.is_ascii_alphabetic()) {
            files.push(entry.path().join(name));
        }
    }
    let mut existing = Vec::new();
    for path in files {
        if path.try_exists().map_err(|_| E::ServerUnconfirmed)? {
            existing.push(path);
        }
    }
    Ok(existing)
}

/// `created` — время запуска процесса игры (FILETIME).
fn written_after(meta: &fs::Metadata, created: u64) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.last_write_time() > created
    }
    #[cfg(not(windows))]
    {
        // Без времени процесса подтвердить нельзя.
        let _ = (meta, created);
        true
    }
}
fn parse_endpoint(text: &str) -> Res<Vec<String>> {
    let mut values = Vec::new();
    for line in text.lines() {
        let mut words = line.trim_start_matches('﻿').split_whitespace();
        if !words.next().is_some_and(|v| v.eq_ignore_ascii_case("set")) {
            continue;
        }
        if !words
            .next()
            .is_some_and(|v| v.eq_ignore_ascii_case("realmlist"))
        {
            continue;
        }
        let value = words.next().ok_or(E::ServerUnconfirmed)?;
        if words.next().is_some_and(|rest| !rest.starts_with('#')) {
            return Err(E::ServerUnconfirmed);
        }
        let value = if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
            &value[1..value.len() - 1]
        } else {
            value
        };
        values.push(normalize_server(value)?);
    }
    Ok(values)
}
pub(crate) fn verify_endpoint(
    client: &Client,
    key: &CredentialKey,
    created: Option<u64>,
) -> Res<()> {
    let mut found = false;
    for path in endpoint_files(client, key.game())? {
        if has_link(&path) {
            return Err(E::ServerUnconfirmed);
        }
        let meta = fs::metadata(&path).map_err(|_| E::ServerUnconfirmed)?;
        if !meta.is_file()
            || meta.len() > 64 * 1024
            || created.is_some_and(|t| written_after(&meta, t))
        {
            return Err(E::ServerConfigChanged);
        }
        let text = String::from_utf8_lossy(&fs::read(&path).map_err(|_| E::ServerUnconfirmed)?)
            .into_owned();
        for value in parse_endpoint(&text)? {
            if value != key.server() {
                return Err(E::ServerMismatch);
            }
            found = true;
        }
    }
    if !found {
        return Err(E::ServerUnconfirmed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Где искать адрес сервера, решает только описание клиента.
    #[test]
    fn realmlist_paths_come_from_the_client() {
        let root = std::env::temp_dir().join(format!("kikita-realmlist-{}", std::process::id()));
        let client = Client {
            realmlists: &[&["cfg", "server.wtf"]],
            locale_realmlist: ("Lang", "address.wtf"),
            ..kikita_game::CLIENTS[0]
        };
        fs::create_dir_all(root.join("cfg")).unwrap();
        fs::create_dir_all(root.join("Lang/enUS")).unwrap();
        let line = "set realmlist login.example.org";
        fs::write(root.join("cfg/server.wtf"), line).unwrap();
        let key = CredentialKey::stored(&root, "Wow.exe", "login.example.org", "Tester").unwrap();
        assert_eq!(verify_endpoint(&client, &key, None), Ok(()));
        let other = root.join("Lang/enUS/address.wtf");
        fs::write(other, "set realmlist other.example.org").unwrap();
        assert_eq!(verify_endpoint(&client, &key, None), Err(E::ServerMismatch));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn realmlist_parser_is_strict() {
        assert_eq!(
            parse_endpoint("set realmlist \"login.example.org\"\nSET other \"x\"").unwrap(),
            vec!["login.example.org"]
        );
        assert!(parse_endpoint("set realmlist \"a b\"").is_err());
        assert!(parse_endpoint("set realmlist").is_err());
        assert!(parse_endpoint("set realmlist a b").is_err());
    }
}

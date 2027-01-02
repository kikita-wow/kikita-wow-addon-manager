//! Замер без окна: открывает Voice во временной папке и ждёт. Команды запуска не посылает.
//!
//! `idle [none]` — `none` не открывает Voice (для сравнения).

use std::time::Duration;

use kikita_voice::{Places, Voice, system_backend};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = std::env::temp_dir().join(format!("kikita-voice-idle-{}", std::process::id()));
    let voice = (args.first().map(String::as_str) != Some("none")).then(|| {
        let places = Places {
            data: data.clone(),
            old: Vec::new(),
        };
        Voice::spawn(system_backend(&places, Vec::new()), places, |e| {
            println!("{e:?}")
        })
    });
    std::thread::sleep(Duration::from_secs(6));
    drop(voice);
    let _ = std::fs::remove_dir_all(data);
}

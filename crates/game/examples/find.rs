//! Поиск игры на этой машине. Только чтение.

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use kikita_game::platform::System;
use kikita_game::search::{Options, search};
use kikita_game::{CLIENTS, running};

fn main() {
    let started = Instant::now();
    for client in CLIENTS {
        println!("{} ({})", client.title, client.id);
        let summary = search(
            &System,
            client,
            &Options::default(),
            &AtomicBool::new(false),
            |source, found| {
                println!(
                    "  {:>6.1} с  {source:?}: {} (EXE по имени: {}), запуск: {:?}",
                    started.elapsed().as_secs_f32(),
                    found.dir.display(),
                    found.by_name,
                    running::run_state(&System, client, &found.dir),
                );
            },
        );
        println!(
            "  найдено: {}, вышло время: {}, всего {:.1} с",
            summary.found.len(),
            summary.timed_out,
            started.elapsed().as_secs_f32()
        );
    }
}

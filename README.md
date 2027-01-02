# Kikita WoW Addon Manager

Программа для установки и обновления аддонов Kikita WoW, голосового ввода (Voice) и входа в игру (Advanced Login). Windows 10/11 x64, WoW 3.3.5a.

## Скачать

1. Возьмите `KikitaWoWAddonManager.exe` на [странице выпуска](https://github.com/kikita-wow/kikita-wow-addon-manager/releases/latest) и запустите. Устанавливать не нужно.
2. Если Windows покажет «Неизвестный издатель», нажмите «Подробнее» → «Выполнить в любом случае»: у программы пока нет платной подписи.
3. Программа сама найдёт игру. Дальше она обновляется сама.

Программа бесплатна. [Поддержать автора](https://donation.kikita-labs.com/) можно по желанию.

## Для разработчиков

Обычный запуск работает с настоящей игрой. Имитация для разработки включается только ключом `--mock` (с ним же `--scenario` и `--demo`).

## Состав

- `app` — окно на Slint и логика программы; на выходе `KikitaWoWAddonManager.exe`.
- `crates/game`, `crates/net`, `crates/login`, `crates/voice` — библиотеки: игра и установка, загрузка и обновления, вход, Voice. У каждой свой README.
- `vendor/voice` — копия исходников Voice.
- `bundled` — копии аддонов, идущих внутри программы (аддон Voice берётся из `vendor/voice`).

## Сборка и проверка

Нужны Rust (MSVC) и Node.js для проверки копий. Соседние репозитории для сборки не нужны.

```
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
node tools/sync-voice.mjs --check
node tools/sync-bundled.mjs --check
```

Результат — `target/release/KikitaWoWAddonManager.exe`. Тест `app/tests/update.rs` открывает окна и перезапускает временную копию программы.

Проверка настоящего режима на поддельной игре (пустые `Data/common.MPQ` и `Wow.exe`): `KikitaWoWAddonManager.exe --game <папка> --data <папка>`. На машине разработки без этих ключей или `--mock` программу не запускать.

## Обновление копий

Копии руками не править. Соседние репозитории должны лежать рядом с этим.

| Что | Обновить | Сверить с исходником |
|---|---|---|
| Voice (`vendor/voice`) | `node tools/sync-voice.mjs` | `node tools/sync-voice.mjs --check-source` |
| Аддоны внутри программы (`bundled`) | `node tools/sync-bundled.mjs` | `node tools/sync-bundled.mjs --check-source` |

## Выпуск

`python tools/package-source.py` собирает архив соответствующих исходников, `python tools/stage-release.py` складывает файлы релиза, включая тексты лицензий от `tools/collect-licenses.py` (Python 3.11+, после коммита и release-сборки).

## Лицензии

GPL-3.0-or-later: [LICENSE](LICENSE), [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Уведомление MIT прежней программы — [LICENSE-MIT](LICENSE-MIT).

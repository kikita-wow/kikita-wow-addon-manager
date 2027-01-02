# Kikita WoW Addon Manager

Программа для установки и обновления аддонов Kikita WoW, голосового ввода (Voice) и входа в игру (Advanced Login). Windows 10/11 x64, WoW 3.3.5a.

## Скачать

1. Возьмите `KikitaWoWAddonManager.exe` на [странице выпуска](https://github.com/kikita-wow/kikita-wow-addon-manager/releases/latest) и запустите. Устанавливать не нужно.
2. Если Windows покажет «Неизвестный издатель», нажмите «Подробнее» → «Выполнить в любом случае»: у программы пока нет платной подписи.
3. Программа сама найдёт игру. Дальше она обновляется сама.

Программа бесплатна. [Поддержать автора](https://donation.kikita-labs.com/) можно по желанию.

## About (English)

Kikita WoW Addon Manager is a free, open-source Windows program for World of Warcraft 3.3.5a players. It finds the game, installs, updates and removes the Kikita WoW addons, and includes optional offline voice typing for the game chat and optional sign-in with a password kept in Windows Credential Manager. It is portable: no installer. To uninstall, use "Remove Kikita WoW from this computer" in the program settings.

## Code signing policy

Releases are not signed yet. We are applying to the SignPath Foundation program: free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

- Committers and reviewers: [kikita13](https://github.com/kikita13)
- Approvers: [kikita13](https://github.com/kikita13)

Release files are built from this repository by [GitHub Actions](.github/workflows/release.yml).

## Privacy policy

The program has no accounts, advertising, analytics or telemetry.

- It contacts GitHub to check for updates and to download the program and addons ([GitHub privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement)).
- If you choose a speech language, it downloads the speech model from GitHub or Hugging Face ([Hugging Face privacy policy](https://huggingface.co/privacy)).
- These services see your IP address, as with any download. The program sends them no personal data.
- "Report a problem" only opens a GitHub page in your browser with a text you can read and edit; nothing is sent until you send it.
- Speech is recognised on your computer, and sound is not sent anywhere.
- The game password, if you save one, is kept in Windows Credential Manager and is only typed into the game.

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

# Лицензии и исходники

Собственный код программы Kikita WoW — GPL-3.0-or-later. Готовый EXE включает Slint под GPL-3.0-only, поэтому вся сборка распространяется на условиях GPL версии 3 (без права выбрать более позднюю версию для Slint). Полный текст GPL 3 находится в [LICENSE](LICENSE). Исходный код менеджера и игровые компоненты, ранее распространявшиеся по MIT, сохраняют уведомления своих авторов. Уведомление менеджера находится в [LICENSE-MIT](LICENSE-MIT), лицензии игровых аддонов включены в их ZIP.

Voice Input включён в программу как библиотека. Соответствующие исходники и лицензия находятся в `vendor/voice`, включая исходный `Cargo.toml` и перечень SHA-256. Сборка использует библиотечный вариант манифеста. Копии встроенных аддонов с их лицензиями находятся в `bundled`.

## Прямые зависимости

Версии закреплены в `Cargo.lock`, лицензии — по манифестам пакетов.

| Пакет | Версия | Лицензия |
|---|---|---|
| slint, slint-build | 1.19.1 | GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0; используется GPL-3.0-only |
| tinyasr | [39021c53](https://github.com/dkaraush/tinyasr/tree/39021c5372df3d311c9968583c60331e03ab097b) | GPL-3.0-or-later |
| ed25519-dalek | 2.2.0 | BSD-3-Clause |
| resvg (сборка значков) | 0.49.0 | Apache-2.0 OR MIT |
| flate2, getrandom, serde, serde_json, sha2, ureq, windows, windows-sys | см. `Cargo.lock` | MIT OR Apache-2.0 |
| zip, winresource (сборка ресурсов) | см. `Cargo.lock` | MIT |

## Транзитивные зависимости

Для сборки Windows x64 встречаются также лицензии Apache-2.0, MIT, BSD-2-Clause, BSD-3-Clause, 0BSD, Zlib, ISC, BSL-1.0, CC0-1.0, Unicode-3.0, Unlicense и CDLA-Permissive-2.0. Архив соответствующих исходников (`tools/package-source.py`) содержит зависимости в `vendor/rust` с их файлами лицензий и список `DEPENDENCY-NOTICES.txt`. В сам EXE тексты не включены: они идут рядом с ним в релизе, в `THIRD-PARTY-LICENSES.txt`. Файл собирает `tools/collect-licenses.py` по `Cargo.lock` и локальному кэшу Cargo.

Пакеты, опубликованные без файла лицензии (в `THIRD-PARTY-LICENSES.txt` перечислены отдельно, тексты нужно взять из их репозиториев): clipboard-win, lyon_algorithms, lyon_extra, lyon_geom, lyon_path, rspolib, taffy. Тексты лицензий стандартной библиотеки Rust сценарий тоже не собирает.

Логотип Kikita Labs принадлежит владельцу проекта. Названия Blizzard, Warcraft и игровые материалы принадлежат их правообладателям. Проект не связан с Blizzard.

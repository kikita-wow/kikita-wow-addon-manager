# kikita-net

Сетевая часть настольной программы Kikita WoW: загрузка файлов, проверка обновлений аддонов, каталоги аддонов и моделей речи. Окна, установки в игру и текстов для игрока здесь нет. Без async; `ureq` 3.6 и системный TLS.

Клиенты берутся из таблицы `kikita-game` (`LEGACY_ID`); каталог называет только их ID, Interface берётся из описания клиента. `catalog::SHIPPED` — каталог, с которым выпускается программа.

## API

| Что | Где |
|---|---|
| Настройки сети: тайм-ауты, попытки, хосты, прокси, проверка маршрута, свободное место | `http::Config`, `http::Client::new` |
| Загрузка с докачкой, повторами, зеркалами и SHA-256 | `download::download(client, &Request, &Cancel, progress)` |
| Чистка старых незаконченных файлов (`*.kkpart`, `*.kkmeta`) | `download::cleanup_stale(dir, max_age, now)` |
| Отмена (`cancel`, временное удаляется) и остановка (`suspend`, остаётся) | `Cancel` |
| Ход загрузки, время передаётся снаружи | `progress::{Tracker, Progress, Phase}` |
| Каталог аддонов (формат 2 и прежний `addons.json`) | `catalog::parse`, данные `data/addons.json` |
| Проверка обновлений | `check::check(...) -> Vec<Outcome>` |
| Кэш релизов и срока лимита | `cache::Cache::{load, save}` |
| Модели речи | `models::{Catalog::select, install, Model::intact}`, данные `data/models.json` |
| Адреса и разрешённые хосты GitHub | `github` |
| Ошибки с данными | `Error`, `BadResponse`, `Stage` |

Как пользоваться:

- `check` и `download` блокируют вызывающий поток; программа запускает их в фоне.
- `bundled_only` в каталоге: ставится только встроенная сборка, более новая даёт `needs_app`. Заменяет прежнюю ветку по именам папок.
- `models::install` кладёт набор в `root/<id>-<version>` и старые не трогает. Пробную загрузку движком, переключение и удаление делает программа. Набор — один ZIP (`archive`) или отдельные файлы `.gz` (`files[].gzip`). Клиенту для моделей нужен `Config::hosts = models::host_policy()`.
- `data/models.json` — копия `src/models.json` из репозитория Voice; записи `unverified` отбрасываются при чтении.
- `Config::free_space` даёт платформенный слой; без него место заранее не проверяется.
- Пример с настоящим GitHub: `cargo run --example check [папка аддона]`.

## Как выпустить версию

1. Один раз: `cargo run --example owner -- keygen D:\keys\main.key` и ещё раз для запасного. Ключи хранить не на GitHub, с копией; на Windows файл получает права папки, поэтому папка должна быть только вашей.
2. Открытые ключи и адрес каталога вписать в `data/sources.json` (`keys`, `catalog`). Пока `keys` пуст, самообновления нет, аддоны идут через API.
3. В отдельной папке: файлы выпуска и `products.json` — `{"serial":N,"products":[…]}`; `serial` каждый раз больше прежнего (не больше миллиарда); дата на порядок не влияет.
4. Запись: `kind` (program/addon/model), `id` (аддон — имя папки), `version`, `url`, `file`, `notes` `{ru,en}`; по нужде `min_app`, `clients`, `platform` (`windows-x86_64`), `revoked` `[{version,reason:{ru,en}}]`.
5. `cargo run --example owner -- build <папка> versions.json <ключ>` — размер, SHA-256, дата и подпись добавятся сами.
6. `cargo run --example owner -- check versions.json <открытый ключ>`.
7. Выложить файлы по их `url`, последним — `versions.json` (`releases/latest/download/…` не видит пробные релизы).
8. Плохая версия: внести в `revoked` и выпустить номер выше.

## Самообновление и каталог: подключение

- Есть ключ (`TrustedKeys::parse` дал `Some`): `versions::refresh`, затем `versions::check_addons`; без годного каталога и при `api_fallback` — `check::check`.
- Первым в `main`: `selfupdate::startup`; `Startup::Trial` — вызвать `confirm()` сразу после показа окна; аргументы `--kikita-update-*` не отвергать.
- Обновление: `offer` → `Updater::prepare` → `queue::Queue::save` → `Staged::restart` → выйти, держа `Handoff` до конца. После запуска — `Queue::take` (старше часа отбрасывается); `game` сверить с выбранной игрой.
- До `confirm()` не переписывать настройки в новом формате: при возврате их читает прежняя версия.
- Рядом с EXE: `*.new.exe`, `*.previous.exe` (остаётся копией), `*.update.{json,lock,failed}`.
- Не покрыто: настоящее отключение питания (проверены состояния диска), антивирус, SmartScreen, Linux. Модели по-прежнему ставятся по `data/models.json`.
- Самый первый запуск с `min_serial: 0` не отличит старый подписанный каталог; повышать `min_serial` при выпуске программы.

## Откуда взято

- программа 0.4.2, `src/lib.rs` (в истории Git): `latest`, `release_from_list`, `check`, `download`, проверка адреса и SHA-256, выбор встроенной сборки; `addons.json`.
- `repos/kikita-wow-voice-input/src/net.rs` (настройка TLS, загрузка) и `speech.rs` (`install_model`, `fetch_model`, `unpack`, суммы набора `en-ru-uk`).
- Размер архива модели взят из GitHub API релиза `v0.1.1`; SHA-256 там совпал с `speech.rs`.

## Случаи и тесты

Повторы: `Config::attempts` (3) попытки подряд без продвижения. Если прибавилось не меньше `progress_step` (128 КБ) сверх прежнего наибольшего объёма, в том числе за несколько попыток, счёт начинается заново. Общий предел у одного источника — `max_attempts` (200). Те же байты, скачанные заново с нуля, продвижением не считаются.

| Случай | Тесты |
|---|---|
| О1 | `o01_updates_and_new_installs_are_found` |
| О2 | `o02_everything_up_to_date` |
| О3 | `o03_no_network_differs_from_unknown_host`, `o03_offline_keeps_installed_and_bundled` |
| О4 | `o04_reset_is_connection_error`, `o04_dropped_connection_is_retried` |
| О5 | `o05_silent_server_is_limited_in_time` |
| О6 | `o06_rate_limit_uses_cache_until_reset`, `o06_retry_after_sets_the_time`, `o06_etag_answer_304_reuses_and_persists_cache`, `o06_wrong_reset_dates_do_not_block_updates`, `o06_forbidden_without_limit_signs_is_not_a_limit` |
| О7 | `o07_server_error_is_retried_then_reported` |
| О8 | `o08_missing_release_is_not_a_network_failure` |
| О9 | `o09_captive_portal_and_broken_answers_are_rejected` |
| О10 | `o10_broken_tls_is_not_bypassed`, `o10_expired_certificate_hints_at_clock` |
| О12 | `o12_one_bad_source_does_not_affect_others` |
| О13 | `o13_newer_bundled_only_release_needs_newer_app`, `o13_newer_catalog_format_needs_newer_app` |
| О14 | `o14_newer_installed_is_never_downgraded` |
| С1 | `s01_success_leaves_only_the_verified_file` |
| С2 | `s02_download_drops_and_resumes`, `s02_partial_file_survives_restart`, `s02_ignored_range_restarts_from_zero`, `s02_changed_etag_restarts_from_zero`, `s02_wrong_content_range_is_not_appended`, `s02_stale_partial_files_are_cleaned`, `s02_progress_resets_the_attempt_counter`, `s02_small_pieces_add_up_to_progress`, `s02_total_attempts_are_limited`, `s02_repeating_the_same_bytes_is_not_progress`, `s02_partial_answer_without_etag_keeps_resuming`, `s02_weak_etag_is_never_used_for_resuming`, `s02_server_ignoring_if_range_does_not_mix_files`, `s02_useless_answers_keep_the_partial_file`, `s02_connection_closed_during_tls_is_retried` |
| С3 | `s03_download_stalls`, `s03_silent_server_times_out`, `s03_silence_drops_speed_and_eta` |
| С4 | `s04_slow_download_outlives_idle_timeout`, `s04_speed_and_eta_are_smooth`, `s04_unknown_size_has_no_percent_or_eta`, `s04_resumed_bytes_do_not_inflate_speed`, `s04_events_are_rate_limited` |
| С5 | `s05_checksum_mismatch_redownloads_once_then_uses_mirror`, `s05_corrupt_everywhere_keeps_previous_file` |
| С6 | `s06_wrong_size_stops_at_once`, `s06_too_large_without_length_is_cut_off` |
| С7 | `s07_missing_file_falls_back`, `s07_server_errors_are_retried`, `s07_rate_limit_is_not_hammered`, `s07_dead_mirror_keeps_the_partial_file` |
| С8 | `s08_cancel_is_fast_and_removes_temporary_files`, `s08_cancel_while_waiting_for_answer_tls_or_pause` |
| С10 | `s10_not_enough_space_is_found_before_writing`, `m01_space_is_checked_for_archive_and_unpacked_set` |
| С11 | `s11_disk_full_is_reported_as_no_space` (только разбор ошибки ОС) |
| С12 | `s12_held_target_is_reported_and_retry_needs_no_network` (только Windows) |
| М1 | `m01_download_unpack_and_verify` (заодно М4) |
| М2 | `m02_failure_leaves_the_previous_set`, `m02_oversized_file_in_archive_is_not_written_out`, `m02_held_folder_keeps_the_downloaded_archive` |
| М5 | `m05_newest_supported_set_and_engine_notice`, `m05_newer_catalog_format_and_unsafe_names`, `m05_absurd_sizes_in_catalog_are_rejected` |
| М6 | `m06_other_language_cancels_the_download` |
| М7 | `m07_shipped_catalog_offers_size_for_each_language` (только данные для предложения) |

Не здесь: О11, С9 (проверка вручную); М3, М8, М9 (движок и программа).

## Ограничения

- Прокси: переменные окружения и ручной прокси Windows (`ProxyServer` вида `хост:порт`). Не поддержаны PAC/автообнаружение, список исключений Windows, запись по протоколам `http=…;https=…` (тогда соединение прямое), вход на прокси через NTLM. Читается один раз при создании `Client`. VPN работает как обычная сеть.
- Неверные часы определяются по кодам ошибок SChannel и текстам OpenSSL; это подсказка, не доказательство.
- «Нет сети» и «адрес не найден» различаются по наличию маршрута. Сеть с маршрутом, но без интернета, даст «адрес не найден» или тайм-аут.
- После отмены рабочий поток может держать соединение до тайм-аута чтения (вызов уже вернулся, файл он не пишет). Пауза на проверке имени так же не мешает отмене.
- Докачка только при сильном ETag или Last-Modified и только с того же источника; смена источника начинает файл заново, как только тот ответил данными.
- Запасного источника модели в `data/models.json` нет: путь в официальном репозитории TinyASR не проверялся.
- Версии только вида `X.Y.Z`; читаются последние 20 релизов репозитория.
- Кэш и загрузки рассчитаны на одну копию программы; одновременная загрузка одного файла даёт `Error::Busy`.
- `models::install` одного и того же набора нельзя запускать дважды сразу: общая папка распаковки. После отмены дождаться возврата прежнего вызова.
- Срок лимита GitHub ограничен часом от текущего времени; прошедший срок заменяется на минуту.
- Настоящие TLS-сбой, прокси, сон компьютера и антивирус не проверялись. Linux не собирался.

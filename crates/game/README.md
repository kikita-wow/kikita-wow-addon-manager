# kikita-game

Библиотека настольной программы Kikita WoW: описание клиентов, поиск игры, проверка запуска, установка аддонов с восстановлением после сбоя. Текстов для игрока нет: ошибки и состояния — данные.

## Откуда взято

| Здесь | Источник (`repos/`) |
|---|---|
| `detect.rs` | `kikita-wow-voice-input/src/game.rs`: `is_client`, `is_client_exe` |
| `search.rs` | там же: `find_clients`, `scan`; `platform/windows/system.rs`: `game_hints` |
| `running.rs`, `platform/windows.rs` | Voice `system.rs`: `running_game`, `inspect`, `file_version`, `link_target`, `search_roots`, `registry_string` |
| `archive.rs` | `kikita-wow-addon-manager/src/lib.rs`: `safe_relative`, `unpack`, `toc_version` |
| `install.rs` | там же: `install`, `installed`, `swap`, `has_link` |
| `preserve.rs` | `kikita-wow-addon-manager/src/voice_state.rs` (переменная и поля вынесены в описание аддона) |

## API

- `CLIENTS`, `client::by_id`, `LEGACY_ID` — таблица клиентов. Новый клиент — новая строка.
- `detect::{probe, resolve, check_previous}` — папка игры, исправление выбора на уровень выше/ниже, ссылки.
- `search::{search, spawn}` — callback или канал `Event`, отмена, лимиты времени и глубины.
- `running::{run_state, wait_until_closed}` — `Unknown` считается запущенной.
- `Installer::{state, install, install_all, recover}`; `recover` вызывать при запуске для каждой известной игры.
- `AddonSpec` (serde) — папка, TOC, клиенты, сохраняемые файлы.
- `uninstall::{plan, Uninstaller, removal_set, needed_by, Outside}` — удаление по точному списку: ссылки не проходятся, чужое не трогается, всё повторяемо. Тесты — `tests/uninstall.rs`.
  - Папка, обязательная для остающегося аддона (`Dependencies`, `RequiredDeps` в его TOC), не удаляется вместе со своими настройками и копиями: остаток `Kept`, кому нужна — `needed_by`.
  - Появившееся после плана не удаляется, а попадает в остаток (`NotEmpty`); исчезнувшая игра — `Unavailable`, подменённая ссылкой — `Link`. При любом остатке список игр (`DataRoot::last`) сохраняется.
- `settings::{choose_dir, load, save}` — список установок «папка + клиент», перенос старого поля `game`.
- `platform::Platform` — всё системное; `fsops::FsOps` — все изменения на диске (точка сбоя для тестов).

Пример описания Voice (данные каталога, в коде библиотеки их нет):

```json
{"folder":"KikitaWoWVoiceInput","toc":"KikitaWoWVoiceInput.toc",
 "preserve":[{"path":"State.lua","check":{"lua_table":{
   "variable":"KikitaWoWVoice_State","max_len":65536,
   "fields":["written","stamp","key","mic","lang","words","overlay","mode","bindings",
             "whisperTarget","autoSend","sounds","mics","id","name"]}}}]}
```

## Повреждённый сохраняемый файл

Файл, не прошедший проверку (пустой, обрезанный, незнакомый), обновление не запрещает: в новой версии остаётся чистый из сборки, прежний копируется в `backups/<аддон>/<tx>/damaged-<имя>`, путь возвращается в `Installed::damaged` для предупреждения игрока.

## Журнал восстановления

Всё служебное — в `<родитель папки аддонов>/.kikita` (для 3.3.5a это `Interface/.kikita`, тот же том): `lock`, `journal.json`, `staging/<tx>/`, `backups/<аддон>/<tx>/{backup.json, <аддон>/}`.

Журнал пишется атомарно: временный файл, fsync, rename.

| Фаза | Когда | Восстановление |
|---|---|---|
| `staging` | распаковка и перенос данных, аддон не тронут | удалить staging |
| `swap` | новая версия целиком на диске; идут `аддон → копия`, `staging → аддон` | по тому, что есть на диске: довести замену, при неудаче вернуть копию |
| `abort` | решено отказаться (записывается до удаления staging) | удалить staging |

Нечитаемый журнал, как и журнал, по которому нечего восстанавливать, переименовывается в `journal.bad-*`, ничего не удаляется, один раз возвращается `Error::Recovery`. Следующий вызов работает без журнала: если в `staging/<tx>` осталась сборка, в копии с тем же `<tx>` — прежняя версия, а аддона на месте нет, прежняя версия возвращается; затем остатки `staging` удаляются.

Работающий Voice может заново создать отодвинутую папку ради одного `State.lua`. Папка без TOC при наличии копии аддоном не считается: она перекладывается в `backups/<аддон>/<tx>/stray-*`. После отодвигания прежней папки сохраняемые файлы сверяются ещё раз; если изменились — откат и одна повторная установка.

Пока игра запущена, восстановление не переименовывает папки (`GameRunning`, журнал остаётся).

Копии: хранятся 3 последних на аддон, копия текущей установки — всегда; удаляются только папки с пометкой этой программы; по ссылкам не ходит.

## Случаи и тесты

| Случай | Тест |
|---|---|
| З1 | `z01_single_game_found_once` |
| З2 | `z02_several_games_in_order_of_sources` |
| З3 | `z03_nothing_found` |
| З4 | `z04_wrong_folder_is_corrected_one_level` |
| З5 | `z05_other_version_is_reported` |
| З6 | `z06_moved_folder_is_searched_again` |
| З7 | `z07_unavailable_drive_is_not_missing` |
| З8 | `z08_linked_game_folder_opens_real_path`, `z08_link_inside_game_is_unsafe` |
| З10 | `z10_damaged_settings_are_copied`, `z10_old_and_newer_settings` |
| З11 | `z11_unwritable_program_folder` (вместо папки без прав — файл) |
| З12 | `z12_next_launch_completes_replacement`, `z12_recovery_waits_for_the_game`, `z12_damaged_journal_is_set_aside`, `z12_damaged_journal_during_replacement_returns_previous`, `z12_journal_without_files_does_not_block_forever`, `z12_planted_journal_touches_nothing_foreign` |
| З13 | `z13_renamed_folder_and_exe`, `z13_exe_without_version_only_by_standard_name` |
| З14 | `z14_renamed_running_game`, `z14_install_refused_while_renamed_game_runs`, `z14_process_path_that_does_not_open`, `z14_real_renamed_process` (Windows: ссылка и имя 8.3), `z14_real_process_on_linux` |
| З15 | `z15_background_search_reports_immediately_and_cancels`, `z15_time_depth_and_links_are_limited` |
| У1 | `u01_install_and_update` |
| У2 | `u02_one_failure_does_not_stop_others` |
| У3 | `u03_waits_for_the_game_to_close` |
| У4 | `u04_game_opened_before_replacement`, `u04_started_replacement_is_finished` |
| У5 (Voice пишет во время замены) | `u05_voice_recreates_folder_{during_replacement,before_recovery}` |
| У6 | `u06_no_permission`, `u06_denied_while_folder_is_writable_means_busy` (только ошибка) |
| У7 | `u07_busy_file_is_retried_then_reported`, `u07_really_open_file` (Windows) |
| У8 | `u08_bad_archives_change_nothing`, `u08_wrong_declared_sizes` |
| У9 | `u09_failed_replacement_restores_previous` |
| У10 | `u10_failed_rollback_keeps_copy_and_recovers` |
| У11 | `u11_power_loss_after_every_step_{update,fresh}`, `u11_every_single_failure_{update,fresh}`, `u11_power_loss_again_during_recovery` |
| У12 | `u12_cancel_before_replacement` |
| У13 | `u13_hand_edited_addon_is_copied`, `u13_damaged_preserved_file_is_set_aside_and_update_goes_on` |
| У14 | `u14_changed_during_install_is_read_again`, `u14_change_right_before_replacement_is_not_lost`, `u14_constantly_changing_data_is_reported` |
| У15 | `u15_incomplete_addon_is_restored` |
| У16 | `u16_settings_are_never_touched` |
| У17 | `u17_keeps_three_own_copies`, `u17_foreign_folders_and_links_survive`, `u17_fresh_copy_survives_wrong_clock` |
| У18 | `u18_long_cyrillic_paths_with_spaces` |
| С10, С11 (при установке) | `c10_not_enough_space`, `c11_space_ends_during_write` |
| Второй клиент | `second_client_search_install_rollback_settings`, `old_catalog_record_means_legacy_client` |

Не закрыты: З9 (вторая копия программы), У5 (остановка Voice), У6 (запрос прав). Интерфейсная часть всех случаев — на стороне программы.

## Не проверено

- Настоящая игра под Wine/Proton. На Linux тесты проходят; процессы читаются из `/proc` (`cmdline` и `maps`), проверено на обычных процессах. Из Flatpak чужих процессов не видно — ответ `Unsupported`. Версия EXE, реестр, ярлыки, диски и свободное место на Linux не поддерживаются: переименованный EXE не узнаётся при поиске, а любой EXE, запущенный из папки игры, считается игрой (`Unknown`).
- Установка в настоящую игру и загрузка аддона клиентом.
- Настоящее отключение питания (сбой имитируется отказом операций), антивирус, папка без прав, сетевые и отключённые диски.
- Запущенный настоящий клиент, в том числе переименованный и от администратора.
- Реестр и ярлыки на настоящей машине: пример `find` нашёл игру обходом диска, эти источники ничего не дали.

## Ограничения

- Между последней проверкой процесса и переименованием игру теоретически можно успеть запустить.
- Проверка «нет ссылок» и следующее переименование — два действия: подмену родительской папки между ними библиотека не исключает. Само удаление дерева от подмены защищено.
- При удалении проверка пути повторяется перед каждым файлом и каждой попыткой, но проверка и само удаление — тоже два вызова.
- Зависший диск или сетевой ярлык нельзя прервать: лимит времени и отмена проверяются между обращениями к диску. Поиск идёт в фоновом потоке, но `Finished` и `Handle::join` ждут его.
- Папка клиента другой версии распознаётся как наша, если в ней случайно лежит посторонний EXE версии нашего клиента.
- Копии и временные папки программы 0.4.2 (`Interface/.KikitaBackups`, `.kikita-stage-*`) не переносятся и не удаляются.

## Проверка

```
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo run --example find     # только чтение
```

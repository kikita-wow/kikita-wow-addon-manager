# kikita-voice

Voice внутри общей программы: команды на входе, события на выходе. Окна и текстов нет.

## Подключение к окну

```rust
let places = kikita_voice::Places::new(&data_dir, &program_dir);
let backend = kikita_voice::system_backend(&places, known_game_dirs);
let voice = kikita_voice::Voice::spawn(backend, places, move |event| {
    // Поток Voice: переслать в окно (slint::invoke_from_event_loop) и не ждать.
});
voice.send(kikita_voice::Command::Start);
```

- Держите один `Voice` на программу. `send` не блокирует; `Drop` освобождает микрофон и клавиши и ждёт этого (из обработчика событий не вызывать).
- Программе нужен `panic = "unwind"`, иначе паника Voice закроет её целиком.
- Тексты по `ErrorCode` и `State` хранит окно в файлах языков.
- `Start` отправляется только по действию игрока или его настройке «включать вместе с программой».

## Поведение

- `Start` без модели: `Preparing` → `Download` (байты, скорость) → `ModelReady` → `Starting` → `Running`.
- `Running` без игры нормально: Voice ждёт. `GameAttached { elevated: true }` — предложить запуск от администратора.
- `OldProgram`: работает отдельный Voice или другая копия. Не завершается; когда закроется, придёт `Stopped`.
- `AddonOutdated`: переустановить аддон Voice; установка — забота программы.
- `Cancel` отменяет загрузку и отложенный запуск, `Stop` ещё и останавливает распознавание.
- `ModelReady` может прийти дважды: модель скачана и загружена движком.

## Данные и перенос

- `<data>/voice`: `config.json`, `models/<набор>` (общие для всех игр), `log.txt`.
- При открытии из `%LOCALAPPDATA%\KikitaWoWVoice` (отдельный Voice и менеджер 0.4.2) и из папки программы копируются настройки и целые модели. Оригиналы остаются, повтор ничего не меняет.
- Игры берутся из таблицы клиентов `kikita-game`; имя EXE и папки любое. Из нескольких — активная. `known_game_dirs` нужны и для поиска игры от имени другого пользователя: её путь система скрывает.

## Платформы

Настоящий Voice есть только под Windows. На других системах состояние `Unsupported`; сборка под Linux пока не проверялась.

## Проверка

`cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`. Замер: `cargo build --release --example idle`. Сам движок с набором `en-ru-uk-1` занимает около 55 МБ, после закрытия игры память возвращается.

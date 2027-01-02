# Kikita UI для Slint

Общий внешний вид программ Kikita: токены, компоненты, значки и логотип. Кит не знает о данных, текстах и логике программы. Эталон — страница «UI-кит» макета `experiments/kikita-wow-manager-lab/kit`.

## Правила

1. Цвета, размеры, отступы и время — только из `Theme`. Цветовые литералы запрещены (проверяется).
2. Новый элемент сначала добавляется в кит и галерею, потом в программу. Изменение кита переносится и в аддоны.
3. `ui/theme.slint`, `ui/icons.slint` и `reference/` руками не правят.
4. Тексты передаются свойствами; действия — callback.

```
node tools/sync-ui-kit.mjs                 взять эталон из макета и пересоздать токены и значки
node tools/sync-ui-kit.mjs --check         код совпадает с копией эталона, лишних цветов нет (CI)
node tools/sync-ui-kit.mjs --check-source  копия совпадает с макетом
```

Другая папка эталона — переменная `KIKITA_UI_SOURCE`. Сборка читает только эту папку.

## Подключение в новой программе

Скопировать `ui-kit` и `tools/sync-ui-kit.mjs`. В `build.rs`:

```rust
let config = slint_build::CompilerConfiguration::new()
    .with_library_paths([("kit".into(), "../ui-kit/ui/kit.slint".into())].into());
```

В `.slint`: `import { Theme, Button } from "@kit";`. Особенности Slint: программный рендерер, `slint ~1.19`.

Окно:

- `default-font-family: Theme.font-sans; default-font-size: Theme.fs;`
- плавная смена темы: `property <float> theme-t: Theme.light ? 1 : 0; animate theme-t { duration: Theme.dur; } changed theme-t => { Theme.t = self.theme-t; }`; при запуске задать `Theme.t` сразу;
- фокус клавиатуры: ставить `Ui.keyboard = true` при Tab, стрелках, пробеле, Enter;
- открыт модальный слой — `Ui.modal = true` (внутри него у элементов `in-dialog: true`);
- `TooltipLayer` растянуть поверх всего окна;
- `Theme.motion = false` отключает движение.

Экспортировать из корневого файла `Theme` и `Ui`, чтобы видел Rust.

## Компоненты

Общее у нажимаемых (`Press`): `disabled`, `tip`, `focus-key` (возврат фокуса), `autofocus`, `in-dialog`, `tabbable`, `ring-offset`, `no-ring`, callback `clicked`.

| Компонент | Параметры |
| --- | --- |
| `Button` | `label`, `icon`, `variant` (`primary`, `danger`, `ghost`), `size` (`sm`, `md`, `lg`), `off`, `loading`, `icon-only`, `active`, `block`, `badge` |
| `WinButton` | `icon`, `icon-size`, `danger` |
| `Badge` | `count`, `tone` (`ok`, `warn`, `danger`), `inline` |
| `Pill` | `text`, `icon`, `tone` (`ok` по умолчанию, `warn`, `danger`, `accent`, `""`) |
| `Alert` | `text`, `title`, `tone` (`warn`, `ok`, `danger`, `info`), `bar`; действие дочерним элементом |
| `Progress` | `value`, `tone`, `still`, `indeterminate` |
| `Steps` | `total`, `done` |
| `Spinner` | `size`, `color` |
| `Tooltip`, `TooltipLayer` | `title`, `text`, `limit` |
| `Toast` | `text`, `tone` (`info`, `ok`, `warn`, `danger`, `gone`), `close` |
| `EmptyState` | `icon`, `title`, `text`, `busy`; кнопки дочерними элементами |
| `Input` | `label`, `value`, `hint`, `error`, `placeholder`, `size`, `password`, `live`, `accepted`, `grab()` |
| `InlineEdit` | `text`, `label`, `edited(string)`, `finish(bool)` |
| `TextArea` | `value`, `off`, `error` |
| `Check` | `checked`, `mixed` |
| `CheckRow` | `label`, `checked`, `mixed`, `radio` |
| `SwitchRow` | `label`, `note`, `checked` |
| `Slider` | `label`, `minimum`, `maximum`, `step`, `value`, `range` + `low`, `off`, `changed-by-user` |
| `Keybind` | `label`, `value`, `capturing` (захват делает программа) |
| `Dropdown` | `text`, `size`, `open`; список — `Popup` с `MenuItem` |
| `Segmented` | `options` (`label`, `count`, `no-count`; до 8), `current`, `size`, `still`, `chosen(int)` |
| `Choice` | `labels`, `current`, `chosen(int)` |
| `NavItem` | `icon`, `label`, `active`, `badge` |
| `Popup` | `px`, `py`, `menu-width`, `count`, `at`, `request`, `dismiss` |
| `MenuFrame`, `MenuSeparator` | панель и линия меню |
| `MenuItem` | `idx`, `focus-request`, `icon`, `label`, `sub`, `sub-full`, `hint`, `checked`, `danger` |
| `OptionRow` | `label`, `note`, `checked`, `cursor`, `clicked` |
| `Backdrop`, `DialogPanel` | затемнение и панель диалога |
| `DialogHeader` | `title`, `subtitle`, `closable`, `close-focus`, `close` |
| `Collapse` | `open`, `still` |
| `Scroll` | `content-height`, `offset`, `view-width` |
| `Divider` | — |
| `IconTile` | `icon` (`logo` — знак), `tone`, `size`, `icon-size`, `round` |
| `ListRow`, `ListCursor` | `name`, `sub`, `icon`, `mark-icon`, `mark-tone`, `checkable`, `checked`, `selected`, `selecting`, `focused`, `open`, `toggle` |
| `JournalLine` | `time`, `level`, `text` |
| `Fact`, `FactBox` | `label`, `value`, `mono`, `copy`, `copy-tip`, `copied` |
| `PathButton` | `path`, `note`, `valid`, `current` |
| `StepperItem` | `label`, `state` (`wait`, `active`, `done`, `error`), `first`, `tiny`, `still` |
| `NumberedStep` | `number`, `done`, `title`, `detail`, `tiny`, `has-action`, `action-label`, `action-off`, `action-reason`, `key`, `action` |
| `Icon`, `Icons`, `Logo` | `name`, `size`, `color`; `Icons.names` |

## Галерея

```
cargo run -p kikita-ui-gallery
cargo run -p kikita-ui-gallery -- --theme light --page 1 --size 1000x980 --shot gallery.png
```

Страницы: 0 кнопки и сообщения, 1 поля и выбор, 2 списки и меню, 3 диалог и прочее. В EXE программы не входит.

## Отличия от эталона

Ограничения Slint:

- `font-weight: 500` эталона записан как 600: у Segoe UI нет Medium, браузер берёт Semibold.
- Нет `line-height`, `tabular-nums`: высота строк и ширина цифр чуть другие.
- `filter: brightness()` повторён пересчётом цвета.
- Кривые анимаций не бывают токенами: `--ease-out`, `--ease-in-out` записаны числами.
- `--font-sans` и `--font-mono` — одно семейство (Segoe UI, Consolas), без списка замен.
- `--z-*` не действуют: слои задаются порядком элементов.
- Фокус виден по `Ui.keyboard` вместо `:focus-visible`.
- Тени и сглаживание рисует программный рендерер: они могут отличаться от браузера.

Чего в ките нет или устроено проще:

- `KUI.Window`: заголовок окна программы собирается из `WinButton` и `Logo`; внешней рамки и тени окна нет.
- `KUI.Menu`: нет подменю; `Dropdown` — только кнопка, список собирает программа.
- `KUI.Keybind`: захват клавиш не встроен.
- `KUI.TextArea`: не растягивается мышью.
- `KUI.Slider`: с клавиатуры двигает верхний бегунок, с Shift — нижний.
- Подсказки программы показываются под элементом, без заголовка.

Чего нет в эталоне (взято из варианта B макета или добавлено программой): `ListRow`, `ListCursor`, `IconTile`, `Fact`, `FactBox`, `StepperItem`, `NumberedStep`, `OptionRow`, `Choice`, `InlineEdit`.

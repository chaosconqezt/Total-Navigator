# Карточка F3-13/F4-11/F4-19: выделение текста в просмотре и правке — из модели

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает строкой «Заход N» в `PLAN.md`, а файл удаляется).

**Статус:** [~]

**Заход:** 52 · задание человека (02.12.2026: «копирование-вставка текста в редакторе и вьюере;
выделение в модели, каретка, буфер ОС») и находка «второй агент» из `F4-19`/`FM-48`.

**Зачем:** выделение просмотра сейчас живёт только в окне (его нет), правки — в буфере, а
`state`/футер считают числа сами. Один `Shell::text_selection(kind)` с форматом
`{start, end, chars, lines, words}` даёт окну, протоколу и футеру один ответ; `Ctrl+C` копирует
выделенное в системный буфер, а не весь файл.

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-core/src/textwin.rs` | `TextSelection`, `selected_text` — общие числа выделения | — |
| `crates/tn-shell/src/textwindow.rs` | `Shell::text_selection(kind)`, `viewer_selection`, `viewer_cursor` | — |
| `crates/tn-shell/src/viewer.rs` | `Viewer` (каретка/якорь), `toggle_cursor`, `selection`, `move_caret`, `press_in_viewer`, `viewer_copy_text` | — |
| `crates/tn-shell/src/editor.rs` | `editor_selection`, `editor_copy` — через общую дверь | — |
| `crates/tn-shell/src/state.rs` | `viewer_state_json`, `editor_state_json`, `selection_json` | — |
| `crates/tn-shell/src/windowmenu.rs` | `window_toggle_on`, `window_state_value` — состояние `cursor` | — |
| `crates/tn-core/src/winmenu.rs` | пункты `F6` «текстовый курсор» и `Ctrl+A` «Выделить всё» | — |
| `crates/tn-tui/src/protocol/text.rs` | двери `view cursor`, `view select all\|clear`, `view copy` | — |
| `crates/tn-tui/tests/editor.rs` | тест выделения просмотра через протокол | — |
| `crates/tn-ui/src/windows.rs` | `text_line`, отрисовка каретки/выделения в `ViewerWindow::render`, мышь правки | — |
| `crates/tn-ui/src/gui.rs` | `editor_pointer_down`, `editor_pointer_drag` — двери `NavigatorRoot` | — |

Больше в коде ничего не открывать. Нужен адрес, которого нет в таблице — вопрос человеку.

## Что сделать

1. `tn_core::textwin::TextSelection` — `start`/`end` `(строка, колонка)` в символах,
   `chars`/`lines`/`words`; `selected_text(lines, start, end)` режет по границам символов.
2. `Shell::text_selection(kind)` — одна дверь для правки и просмотра; `state.editor.selection` и
   `state.viewer.selection` печатаются из неё, без второго подсчёта.
3. Просмотр: `F6` включает каретку (как в Lister), `Shift`-стрелки/`Home`/`End`/`PgUp`/`PgDn`
   тянут выделение, `Ctrl+A` — весь текст, `Esc` сперва снимает выделение, потом гасит каретку,
   только затем закрывает окно. Каретка работает и в hex/«двоичном» дампе, и в разметке (при
   каретке окно показывает её строками модели); при переносе строк — отказ `wrap-on`, у картинки —
   `no-text-cursor`. В правке то же выделение тянется мышью: нажатие ставит якорь, протяжка
   двигает каретку.
4. `Ctrl+C`/`view copy` в просмотре: есть выделение — в системный буфер уходит оно; нет — как
   раньше, весь показанный текст. Правка уже копирует выделение через тот же `SystemClipboard`.
5. Окно: каретка и выделение рисуются из модели (`text_line`, роль `framework_selection`), каретка
   поверх выделения; своей арифметики в `windows.rs` нет.
6. Меню просмотра: `F6` и `Ctrl+A` больше не `✗`; `state.viewer.cursor` и `selection` видны
   в протоколе.

## Чего не трогать

- запись в просмотре: окно остаётся только для чтения, вставка (`Ctrl+V`) — только в правке;
- перетаскивание выделенного (drag-and-drop) — не делаем, мышь только выделяет;
- форму футера/шапки целиком — её сводит `F4-19`;
- тесты, которых нет в таблице адресов (`AGENTS.md` §5.9).

## Проверка

```bash
cargo test -p tn-core textwin
cargo test -p tn-shell
cargo test -p tn-tui --test editor
cargo test -p tn-tui --test docs
cargo check -p tn-app --features gui
```

## Приёмка (что должно быть видно)

- [x] `view cursor` + `key shift-down` дают `state.viewer.selection` с теми же полями, что
      `state.editor.selection`;
- [x] `view copy` при выделении кладёт в буфер выделенное, без выделения — весь текст;
- [x] `F6` рисует каретку в окне просмотра, `Shift` тянет фоном роли `framework_selection`;
- [x] каретка и выделение работают в hex/«двоичном» дампе и в разметке, а не только в текстовом виде;
- [x] в правке нажатие и протяжка мышью дают выделение от точки нажатия;
- [x] `Esc` в просмотре: выделение → каретка → закрытие, окно не пропадает раньше времени;
- [~] `docs` 8/8, все тесты затронутых крейтов зелёные; вид каретки проверяет человек.

## Доки, которые надо поправить

- `docs/HEADLESS.md` — `state.viewer.cursor/selection`, двери `view cursor`, `view select`.
- `docs/KEYS.md` — `F6`, `Shift`-выделение и `Ctrl+A`/`Ctrl+C` в просмотре.
- `docs/UI.md` — §7а: выделение и каретка обоих окон рисуются из модели.
- `docs/GUI.md` — абзац про `F6` и выделение в просмотре.
- `docs/PLAN.md` — «Заход 52».
- `roadmap/VIEWER_roadmap.md` — `F3-13`.
- `roadmap/EDITOR_roadmap.md` — `F4-11`.

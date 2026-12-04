# Карточка F4-20: полосы панелей, шапка `F4`, подсветка строки, каретка

**Вид:** дефект+фича   **Тема:** окна   **Приоритет:** P1   **Ждёт:** —   **Вместе с:** FM-49   **Проверка:** окно

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает в `archive/`, её итог — строка «Заход N» в `docs/JOURNAL.md`).

**Статус:** [~] — код написан, типы и правила вёрстки зелёные; вид проверяет человек.

**Зачем (дословно, заход 118):** «Сделай скроллбары для панелей, например. и вот эти панели сверху
справа надо пофиксить. И режим выделения/посветки строки проверь в педакторе. И курсор-каретку в
редакторе и вьюере».

## Что не так (по скриншотам `image-6.png` = F3, `image-7.png` = F4)

| Что | Код до правки | Чем плохо |
|---|---|---|
| полос у панелей нет | `gui.rs::pane_element` — полосы нет вовсе | длинный каталог виден только колесом, ползунка нет |
| шапка `F4` | `theme_icon_button("editor-encoding", FileText)`, `…("editor-eol", Replace)` | два непонятных квадрата вместо `UTF-8`/`LF` |
| тулбар `F4` | `editor_toolbar_icon` + `item.stub` | три `×` подряд (заглушки), `undo/redo` = ←/→ как у «соседей», `cut` = `delete` |
| подсветка строки | `line.bg(fade(accent, 0.12))` + посимвольное выделение | выделенная целиком строка — обрубок по длине текста, номер в поле не в плашке |
| каретка | `text_line` — `bg(accent)` на куске до следующей границы; в поиске — литерал `▏` | плашка на всю строку; литерал зависит от шрифта |

## Что сделано

1. **Полоса панели** — `gui.rs::panel_scroll_bar` рядом с панелью (не поверх): ползунок по
   `tn_core::textwin::ScrollTrack`, клик/протяжка → модельная дверь `Shell::panel_scroll_fraction` →
   `Pane::scroll_to` (курсор подтягивается в окно). Протокол: `scroll <доля 0..1> [left|right]`.
2. **Шапка** — кодировка и концы строк стали `theme_button` со значением (`UTF-8`, `LF`).
3. **Строка целиком** — `whole_row` (начало ≤ нулевой колонки, конец ≥ нулевой колонки следующей
   строки; только без переноса) рисуется сплошной плашкой `SELECTION_ALPHA`, номер — в ней же;
   посимвольная заливка в такой строке не дублируется.
4. **Каретка** — плашка ровно в один знак (`text_line`), в поиске просмотра — `div` шириной `1.5 px`.
5. **Тулбар** — заглушки не рисуются; `undo/redo` → `Undo2`/`Redo2`, `save` → `HardDrive`,
   `cut` → `Close`, `paste` → `Inbox`, комментарий → `Asterisk`/`Dash` (только имена набора темы).

## Адреса

| Файл | Что смотреть |
|---|---|
| `crates/tn-ui/src/gui/mod.rs` | `panel_scroll_bar`, `panel_geometry`, `PANEL_SCROLLBAR_WIDTH`, раскладка `panes` |
| `crates/tn-ui/src/windows/mod.rs` | `text_line` (каретка), тело правки (`whole_row`), `editor_toolbar_bar`, `editor_toolbar_icon`, поиск просмотра |
| `crates/tn-core/src/pane.rs` | `scroll_to` |
| `crates/tn-shell/src/nav.rs` | `panel_scroll_fraction` |
| `crates/tn-tui/src/protocol/input.rs` | дверь `scroll` |

## Чем проверено

`cargo check --workspace --all-targets` — 0 ошибок (весь слой `gui` компилируется);
`cargo test --workspace --exclude tn-gui-tests` — 39 бинарников, 1197/0/5, EXIT=0; `tn-ui::ui_rules`
16/16; новые тесты `the_panel_scrollbar_fraction_moves_the_window_and_pulls_the_cursor_inside`,
`the_panel_scrollbar_door_takes_a_fraction_and_refuses_words`. Пиксели — за человеком
(`GAPS.md`, раздел захода 118; `tn-gui-tests` здесь не линкуется без `libxkbcommon`).

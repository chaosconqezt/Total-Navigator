# Карточка FM-45: перенос и горизонтальный сдвиг — состояние строк, а не окна

**Вид:** правка   **Тема:** окна   **Приоритет:** P1   **Ждёт:** —   **Вместе с:** —

`**Статус:** [x]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает строкой «Заход N» в `docs/JOURNAL.md`, а файл уезжает в `archive/`).

**Статус:** [ ]

**Заход:** 45 · аудит F3/F4 (находки B1, B2 и пункт 1 отчёта `/home/user/audit-f3-f4-2026-12-02.md`).

**Зачем:** `state.viewer.wrap = true` и `view right 10` модель помнит, но `view`/`frame` показывают
неперенесённые и несдвинутые строки, а `hscroll` в `state` нет вовсе — протокол видит не то окно,
которое видит человек.

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-shell/src/viewer.rs` | `Viewer::rows`, `hscroll`, `shift_horizontal`, `shell.viewer_rows`, `viewer_shift_horizontal` | — |
| `crates/tn-shell/src/editor.rs` | `Editor::rows`, `window_top` — у правки сдвига нет совсем | — |
| `crates/tn-shell/src/textwindow.rs` | `TextWindow` — сюда переезжает `hscroll` и ширина окна | — |
| `crates/tn-shell/src/render.rs` | `render_frame` (тело без диалога берётся из `render_opts`) | — |
| `crates/tn-shell/src/tools.rs` | `wrap_toggle`, `zoom_by`, `has_text_window` — общие двери окна текста | — |
| `crates/tn-shell/src/state.rs` | блоки `viewer`/`editor`/`wrap` в `state_json` | — |
| `crates/tn-shell/src/lib.rs` | `text_rows`, `text_wrap`, `set_text_rows`, `text_capacity` | — |
| `crates/tn-ui/src/windows.rs` | `shifted`, `whitespace_normal`, `h_offset`, `text_rows` — что можно убрать из окна | — |
| `crates/tn-tui/src/protocol/text.rs` | двери `view left/right`, `view cols` (новая), `frame` | — |
| `crates/tn-tui/tests/protocol.rs` | `the_frame_holds_its_width_and_keeps_the_buttons_on_the_last_body_line` | — |

Больше в коде ничего не открывать. Нужен адрес, которого нет в таблице — вопрос человеку.

## Что сделать

1. Воспроизвести: `view open long.txt` (одна строка в 300 знаков), `cmd toggle_wrap`, `view` — строка
   одна; `view right 10` — текст не сдвинулся, а `state` про сдвиг молчит.
2. Ширина окна — в модели: `Shell::set_text_cols(kind, cols)` (как `set_text_rows`), дверь
   `view cols <n>` и `editor cols <n>`, поле `state.text.cols`. Без ширины перенос считать нечем.
3. `Viewer::rows(visible)` и `Editor::rows(visible)` отдают строки **как их видно**: при `text_wrap`
   строка ломается по `cols` (правило — в `tn-core`, новый `textwin::fold`), при выключенном переносе
   сдвиг `hscroll` срезает начало у обеих окон.
4. `hscroll` переезжает в `TextWindow` (у правки он появляется впервые); в `state` — `hscroll` у
   `viewer` и у `editor`. Перенос по-прежнему обнуляет сдвиг (`wrap_toggle`).
5. `view`/`frame` печатают сложенные строки; `frame` берёт ширину из `cols`, если её не задали числом.
6. Часть для окна: `tn-ui/src/windows.rs` перестаёт делать `shifted`/`whitespace_normal` сам и рисует
   готовые строки — правку окна собирает человек (`AGENTS.md` §6: сборка `--features gui` не в песочнице).

## Сделано в заходе 96 (не-GUI часть)

| Пункт карточки | Что сделано | Чем доказано |
|---|---|---|
| 1 | Воспроизведено и закрыто: `view` печатает строки **как их видно** | `wrap_and_shift_are_visible_in_the_view_and_in_the_state` |
| 2 | Ширина в модели: `Shell::text_cols`/`set_text_cols`, двери `view cols`/`editor cols`, `state.text.cols` | тот же тест (`state.text.cols == 4`) |
| 3 | `tn_core::textwin::fold` (по знакам, не по байтам) и `textwin::shift`; `Viewer::rows(visible, wrap, cols)`, `Editor::rows(visible, wrap, cols)` | `a_long_line_is_folded_by_the_width_of_the_window`, `a_shift_cuts_the_start_and_nothing_more` |
| 4 | `hscroll` переехал в `TextWindow` и появился у правки: `editor left/right`, `state.editor.hscroll`; перенос обнуляет сдвиг **у обоих** окон | `the_editor_has_a_shift_too_and_the_caret_stays_visible` |
| 5 | `view`/`frame` берут строки из модели | тот же панельный тест |
| 6 | **За человеком:** `tn-ui/src/windows.rs` (код `tn-ui` агент не трогает, GUI-сборка запрещена). Список ожидаемого — в `docs/UI.md` §7: окно рисует готовые строки, своих `shifted`/`whitespace_normal` у него быть не должно |

Правило, которое появилось по ходу: у правки окно не уходит левее каретки
(`Editor::effective_hscroll` = `min(hscroll, col)`), иначе человек правил бы текст, которого не видит.
Это же число уходит в `state.editor.hscroll` — «в окне одно, в протоколе другое» не расходится.

Мутации: перенос отключён — падает панельный тест; `textwin::shift` не применяется — падает он же;
у правки снят зажим по каретке — падает тест правки.

## Чего не трогать

- `tn-core/src/textwin.rs` — прокрутка и шаг совпадений остаются как есть (только новый `fold` рядом);
- `docs/GUI.md` — приёмка окна за человеком, здесь только список ожидаемого;
- тесты, которых нет в таблице адресов (`AGENTS.md` §5.9).

## Проверка

```bash
cargo test -p tn-core textwin
cargo test -p tn-shell viewer
cargo test -p tn-shell editor
cargo test -p tn-tui --test protocol
```

## Приёмка (что должно быть видно)

- [ ] `wrap on` + `cols 40`: `view` и `frame` показывают сложенные строки, а `state` называет ширину и перенос;
- [ ] `view right 10` сдвигает строки в `view`/`frame`, а `state.viewer.hscroll` равно 40;
- [ ] у правки сдвиг есть: `editor left/right` двигает длинную строку и виден в `state.editor.hscroll`;
- [ ] включение переноса обнуляет сдвиг у обоих окон.

## Доки, которые надо поправить

- `docs/HEADLESS.md` — `state.text` (`cols`), `state.viewer.hscroll`, `state.editor.hscroll`, двери `view cols`/`editor cols`.
- `docs/UI.md` — §7/§8 (обрезка и сдвиг): правило «строки складывает модель».
- `roadmap/FM_roadmap.md` — пункт F3-12/F4-06 (перенос и сдвиг) ссылается сюда как на общий корень.

# Карточка FM-106: кастомный заголовок окна семейной темы (меню в полосе)

**Вид:** фича   **Тема:** окна   **Приоритет:** P2   **Ждёт:** —   **Вместе с:** —   **Проверка:** окно

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает в `archive/`, её итог — строка «Заход N» в `docs/JOURNAL.md`).

**Статус:** [~]

Файл: `tasks/fm-106-kastomnyy-title-bar.md`

**Зачем:** окно получает заголовок семейной темы (активный/неактивный, кнопки, перетаскивание),
а меню главного окна переезжает в его левую часть — без второй полосы и без расхождения окна
с протоколом.

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `/mnt/vibecode/gpui-kit-theme/examples/theme_check.rs` | эталон: `TitleBar::title_bar_options`/`window_options`, `title_bar`, `menu_row`, `window_controls` | ~52–67, ~883–1075 |
| `/mnt/vibecode/gpui-kit-theme/src/roles.rs` | `title_bar_look` — активный/неактивный | ~88 |
| `/mnt/vibecode/gpui-kit-theme/src/tokens.rs` | `TITLE_BAR_HEIGHT` | ~53 |
| `crates/tn-app/src/main.rs` | `WindowOptions`, `open_window`, `install/watch` | ~55–100 |
| `crates/tn-ui/src/windows/mod.rs` | `open_options`, `window_menu`, `menu_host!` | ~726–905 |
| `crates/tn-ui/src/windows/viewer.rs` | `on_window_should_close`, `set_window_title` | ~37, ~412 |
| `crates/tn-ui/src/windows/editor.rs` | `on_window_should_close`, заголовки, `style_title_bar` | ~113, ~551, ~1382–1404 |
| `crates/tn-ui/src/gui/mod.rs` | `window_title`, `menu_panel`, `menu_bar`, `close_viewer/close_editor`, корень, `set_window_title` | ~829, ~924, ~1939, ~2445, ~2655, ~3090 |
| `crates/tn-ui/src/dropdown.rs` | `menu_bar`, `dropdown`, `dropdown_layer` | ~23–200 |
| `crates/tn-ui/src/titlebar.rs` | новый модуль (создать) | — |
| `crates/tn-ui/src/lib.rs` | регистрация модуля `titlebar` под фичей `gui` | — |
| `crates/tn-ui/tests/ui_rules.rs` | сторож меню, кнопок и `.on_mouse_down` | ~275, ~334, ~407 |
| `docs/UI.md` | §2, §3, §14, §15 | — |
| `docs/ARCHITECTURE.md` | §1а, строка про `tn-ui/src/gui/mod.rs` | — |
| `docs/GUI.md` | «Запуск», WSL | — |

Эталон темы — только читать, не править. Больше в коде ничего не открывать.

## Что сделать

**Уточнение (06.12):** по указанию человека полоса собрана в theme-kit
(`gpui-kit-theme::title_bar`) на компоненте `gpui_kit::component::TitleBar`; он сам ведёт
перетаскивание (включая X11/Wayland через `start_window_move`) и рисует кнопки окна. TN —
тонкий делегат `tn-ui/src/titlebar.rs`, своего перетаскивания в TN нет; пример темы ходит тем
же путём, поэтому его окно тоже таскается. Меню окон `F3`/`F4` переехало в ту же полосу:
второй строки разделов под заголовком больше нет.

1. **Опции окна.** В `main.rs` и `open_options` собрать `WindowOptions` как в стенде:
   `TitleBar::title_bar_options()` → своё `title` → `..TitleBar::window_options()` последним.
   Свои `window_bounds`, `window_min_size`, `display_id` сохранить. Не выставлять
   `appears_transparent`/`window_decorations` руками: это делает `window_options()`.
2. **Модуль `titlebar.rs`.** Полоса `h(TITLE_BAR_HEIGHT)`, фон/текст из
   `roles::title_bar_look(palette, window.is_window_active())`. Слева — ряд меню (только главное
   окно), в середине — `window_control_area(Drag)` с `flex_1`, `min_w_0`, двойной клик —
   `zoom_window()`, правый клик — `show_window_menu(position)`. Справа — три зоны
   `window_control_area(WindowControlArea::{Min,Max,Close})` с `minimize_window`,
   `zoom_window`, `remove_window`. Ширина кнопок — `TITLE_BAR_HEIGHT` (квадрат), не 40/42 из стенда.
3. **Главное окно.** `titlebar` — первый ребёнок корня (`gui/mod.rs`, `div().flex().flex_col()`).
   `self.menu_bar` переезжает внутрь `titlebar`; в корне остаются `toolbar → panes`. В
   `menu_panel` якорь попапа — `TITLE_BAR_HEIGHT`, не `row_px(window)`; сам попап — тот же
   `dropdown`/`dropdown_layer`.
4. **`dropdown::menu_bar`** получает высоту от хоста: заголовок — `TITLE_BAR_HEIGHT`, меню `F3`/`F4`
   под шапкой — `ROW_HEIGHT` (как сейчас). Для заголовка разделы идут влево, прижатие
   `RIGHT_SECTIONS` снимается (право занимают кнопки окна); это поведение фиксируется в доке.
5. **`F3`/`F4`.** Своя полоса с тем же `title_bar_look`; заголовок — из модели
   (`viewer_title` / `editor_window_titles`). Меню окна (`winmenu`) **входит в ту же полосу**
   заголовка (второй строки под ней нет), попап начинается под `TITLE_BAR_HEIGHT`; считалка
   видимых строк (`text_rows`) учитывает заголовок и больше не отнимает несуществующую строку
   меню.
   `gpui_kit_theme::style_title_bar` из `open_viewer`/`open_editor` убрать. Крестик зовёт тот же
   путь, что `on_window_should_close`: `close_viewer`/`close_editor`, а не `remove_window`.
6. **Меню — модель.** Разделы и строки — `menu::SECTIONS`/`menu_view()`; состояние —
   `Shell::menu()`. Локальный `open_menu: Option<usize>` и подписи из стенда не переносить.
7. **Тесты.** Поправить `ui_rules`: срез `fn menu_panel`…`fn menu_bar`, `.h(ROW_HEIGHT)` в
   `dropdown.rs`, разрешённые `.on_mouse_down` (новая строка `"titlebar.rs" => 5`). Добавить
   `ui_rules::the_title_bar_uses_the_theme_path`: `TitleBar::window_options()` в обоих местах,
   `title_bar_look` в `titlebar.rs`, нет `style_title_bar` у трёх окон, меню — из `menu_view`.
8. **Доки.** `docs/UI.md` §2/§3/§14/§15 — полоса заголовка и правило «свой заголовок только
   путём темы»; `docs/ARCHITECTURE.md` §1а — `tn-ui/src/titlebar.rs`; `docs/GUI.md` — WSL-строка
   и пункт приёмки.

## Чего не трогать

- `tn-core`, `tn-shell`, `tn-tui`: протокол `menu`, `menu at`, `frame`, `state` остаётся байт в байт.
- `MenuLine`, `MenuState`, `menu_view` — никакого локального состояния меню.
- Тесты, которых нет в «Адресах» (`AGENTS.md` §5.9); исключение — три названных в п. 7.
- Numeric-литералы: ни hex, ни `.rounded(px(...))`, ни 24/40/42 из стенда; только токены темы.
- `Button::new(` вне `dialog.rs`: кнопки окна — зоны `window_control_area`, а не `gpui_kit::Button`.
- Анимации, тени, скругления «для красоты»; `remove_window` у `F3`/`F4`.
- Правку `gpui-kit-theme` (в т.ч. `skills/ui/SKILL.md` §17): это отдельный репозиторий темы,
  делает человек; в TN — только синк по `docs/SKILLS.md`.

## Доказано

- `cargo check -p tn-app --features gui` — ok (41 с), оба `TitleBar::window_options()` собираются.
- `cargo clippy -q -p tn-ui --features gui` — ok (exit 0).
- `cargo test` — ok, включая `ui_rules::the_window_menus_are_the_same_dropdown_as_the_panels`
  (меню `F3`/`F4` теперь в полосе заголовка) и `ui_rules::the_title_bar_uses_the_theme_path`.
- `cargo clippy -q --all-targets` — ok (exit 0; предупреждения прежние, вне правок).
- `scripts/check.sh --card tasks/fm-106-kastomnyy-title-bar.md` — 13 шагов: `clippy tn-ui --features gui` ok;
  красный только шаг «границы карточки» (чужие правки в дереве, см. «На слово»).
- `cargo test -p tn-tui --test docs` — 33 ok после `python3 scripts/cards.py --roadmap`.
- `cd /mnt/vibecode/gpui-kit-theme && cargo test` — ok; `cargo check --example theme_check` — ok.
- `scripts/smoke.sh` — 295 ок, 1 провал `корзина пуста — отказ` в `tn-fs` (до задачи, не трогали).

## На слово

- Живое окно не запускалось: песочница. Пункты приёмки про активное/неактивное окно,
  перетаскивание, 100/150/200 % и WSL проверяет человек по `docs/GUI.md`.
- `scripts/scope.sh` красный: в рабочем дереве до задачи уже были правки `tn-fs`, `tn-shell`,
  `docs/FS-SAFETY.md`, `docs/KEYS.md`, `AUDIT_OPEN.md`, `README.md`, `Cargo.lock`, `scripts/audit-io.sh`;
  плюс `roadmap/*` пересобраны `scripts/cards.py --roadmap` (иначе красный `docs.rs`). Своих правок
  вне карточки, кроме `crates/tn-ui/src/lib.rs` (регистрация модуля), нет.
- `gpui-kit-theme` живёт отдельным репозиторием: там новый `src/title_bar.rs` и правка
  `examples/theme_check.rs`; `cargo clippy --all-targets` в нём падает на прежнем
  `approx_constant` (строка ~4266, не наша правка), `cargo check`/`cargo test` зелёные.

## Проверка

```bash
cargo check -p tn-app --features gui      # человек: GUI в песочнице не компилируется
cargo clippy -q -p tn-ui --features gui   # человек
cargo test
cargo clippy -q --all-targets
scripts/smoke.sh
scripts/check.sh --card tasks/fm-106-kastomnyy-title-bar.md
scripts/scope.sh tasks/fm-106-kastomnyy-title-bar.md
Приёмка (что должно быть видно)
- ☐ Главное окно: один заголовок темы, нативного нет; активный/неактивный различимы.
- ☐ Меню открывается мышью и F10, ходит за мышью по разделам, Esc закрывает ровно слой,
попап начинается под полосой и не обрезан.
- ☐ Пустая середина тащит окно; двойной клик разворачивает; Свернуть/Развернуть/Закрыть работают.
- ☐ F3/F4: та же полоса, имя из модели, меню окна — в самой полосе, попап под ней; крестик на
грязном буфере спрашивает «Сохранить?».
- ☐ 100/150/200 % текста: подписи меню не обрезаны.
- ☐ WSL/Linux: нет двух заголовков; если платформа оставила свою рамку — это записано, есть фолбэк.
- ☐ frame, menu, state не изменились.
```

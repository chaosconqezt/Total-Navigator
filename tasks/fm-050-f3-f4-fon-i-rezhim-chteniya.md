# Карточка FM-50: окна `F3`/`F4` — фон («бумага») и режим чтения

**Вид:** фича   **Тема:** окна   **Приоритет:** P3   **Ждёт:** —   **Вместе с:** —   **Проверка:** окно

**Статус:** [ ] — в очереди, `[x]` — закрыта (закрытая уезжает строкой «Заход N» в `docs/JOURNAL.md`,
уезжает в `archive/`).

**Зачем:** читать длинный текст в окне просмотра неудобно: строка растянута на всю ширину, слева
мешают номера строк, между строками тесно, а фон задаёт тема ОС. Нужны две вещи — **бумага**
(`System`/`Dark`/`Light`, независимо от темы ОС) и **режим чтения** (узкая колонка, воздух, хром
убран). В `TC` ни того, ни другого нет: Lister умеет менять шрифт и цвета окна только через
настройки, а «режима чтения» не имеет вовсе.

## Связь с другими карточками

| Карточка | Отношение |
|---|---|
| `tasks/fm-049-f3-f4-mysh-polosa-i-vid.md` (FM-49) | вид текста: отступы, скобки, маркеры — **другой** заход |
| `tasks/fm-042-tulbar-ikonki-32-tultipy-shortkaty.md` (FM-42 + F4-18) | состав шапки: в режиме чтения шапка **уже** сокращается, состав кнопок не меняется — он там |
| `docs/UI.md` §3 (четыре полосы), §7а (выделение), §14 (нет hex) | закон, а не пожелание |

## Адреса

| Файл | Что смотреть |
|---|---|
| `crates/tn-core/src/textwin.rs` | рядом с `TextKind`, `TextSelection` — место для `TextPaper` |
| `crates/tn-shell/src/lib.rs`, `crates/tn-shell/src/boot.rs` | `text_wrap`, `text_zoom`, `text_specials` — рядом кладутся `text_paper`, `reading_mode` |
| `crates/tn-shell/src/tools.rs` (или `lib.rs`) | методы-переключатели на `Shell` |
| `crates/tn-core/src/command.rs`, `keys.rs`, `winmenu.rs` | команда → клавиша → пункт меню, строго в этом порядке |
| `crates/tn-shell/src/textwindow.rs` | `text_header(kind)` — шапка/футер из модели |
| `crates/tn-tui/src/protocol/text.rs` | двери `view paper`, `view reading` |
| `crates/tn-ui/src/windows.rs` | `ViewerWindow::render`, `EditorWindow::render`, `text_rows`, `GUTTER_WIDTH`, `LINE_HEIGHT` |
| `crates/tn-app/src/main.rs` | как тема отдаёт встроенные документы (`embedded_documents`) |

## Клавиши (сверено с картой TC — `docs/KEYS.md` §1, §7d)

| Действие | Клавиша | Почему такая |
|---|---|---|
| Режим чтения | `F11` | в карте TC `F11` **не назначена** (hotlist — `Ctrl+D`; `Alt+F11`/`Alt+F12` — крошки пути), в Lister такой функции нет вовсе → пометка «наше» |
| Бумага | `Ctrl+Shift+P` | в карте TC `Ctrl+Shift+P` свободна (`Ctrl+P` — путь в командную строку, потому только с `Shift`) |

**Отвергнуто:** `Ctrl+Shift+T` — занято вкладкой в фоне (TC); `Alt+T` — мнемоника раздела меню
«Вкладки»; `Ctrl+E` — кодировка в правке; `Ctrl+Q` — быстрый просмотр (TC); `Ctrl+L` — подсчёт
занятого места (TC). Обе новые клавиши обязаны быть в `KEYS.md` с источником «наше: в TC такой
функции нет» — иначе следующий агент снова придумает `Ctrl+Shift+T`.

## Что сделать

1. **Состояние в модели.** `TextPaper { System, Dark, Light }` (`Default = System`) и
   `reading_mode: bool` (`false`). Поля — рядом с `text_wrap`/`text_zoom`: одно состояние на оба
   окна (I16), окно своих флагов не держит.
2. **Двери `Shell`.** `cycle_text_paper()` — `System → Dark → Light → System`;
   `toggle_reading_mode()` — при включении запоминает `text_wrap` и включает перенос, при выключении
   возвращает прежнее значение. Обе возвращают `Outcome`, как соседние двери.
3. **Команда → клавиша → меню (строго в этом порядке).** `Command::{ToggleReadingMode, CycleTextPaper}`
   с `id`; клавиши в `keys.rs`; пункты в раздел «Вид» меню `F3` и `F4` (`WindowEntry::Command` или
   `Toggle` с галочкой `✓`); `menu::NOT_IN_MENU` не трогать.
4. **`state`.** `state.text.reading_mode` и `state.text.paper` (`"system" | "dark" | "light"`).
   Протокол: `view paper <system|dark|light>` (без аргумента — по кругу), `view reading on|off|toggle`;
   обе двери — в `tn-tui/src/protocol/text.rs`.
5. **Бумага в окне.** Чистая функция `window_palette(paper, cx) -> Palette`: `System` —
   `active_palette(cx)`; `Dark`/`Light` — палитра из `embedded_documents()`, нет такой — откат на
   `active_palette(cx)`. Прокинуть её во **всё** дерево `ViewerWindow::render`/`EditorWindow::render`
   (`.bg(palette.content)`, `chrome_bar`, `status_bar`, `text_line`, `ansi_line`, `scroll_bar`).
   Ни одного hex-литерала — тест `ui_rules` `the_family_language_and_the_family_palette_are_the_only_ones`.
6. **Режим чтения в окне.**
   - Тело — центрированная колонка `.w_full().max_w(px(760.0)).mx_auto()`, отступы `.px_6().py_4()`;
     760 px даёт ~80 знаков моноширинного текста.
   - `F3`: колонка номеров строк (`GUTTER_WIDTH`) скрыта; в `F4` — по флагу (по умолчанию видна).
   - Высота строки для рендера — `line_height(zoom) × 1.25`, и **тот же** множитель передать в
     `text_rows(window, zoom, external, reading_mode)`, иначе прокрутка и число видимых строк
     разъедутся на четверть.
   - Хром: `menu_bar` не рисуется (меню остаётся по `F10`); в шапке — имя файла, «Бумага» и «Выйти
     (F11)»; футер ужимается до `строка N из M · 125 %`.
7. **Выход.** Порядок `Esc` не ломать (I20): поиск/меню закрываются первыми, `Esc` в чистом окне
   закрывает окно, как и раньше; из режима чтения выходят `F11` и кнопка в шапке. Тест-контракт
   «`Esc` закрывает окно» остаётся в силе.

## Чего не трогать

- Клавиши `Esc`, `Ctrl+W`, `Ctrl+F`, `F5`, `F2` — их поведение закреплено тестами
  (`tn-gui-tests`, `tn-tui/tests/protocol.rs`).
- Состав полей `state` не менять — только добавлять (`text.reading_mode`, `text.paper`).
- Палитру ОС не переключать: бумага касается **только** окон `F3`/`F4`, главное окно живёт по теме ОС.
- Никакой локализации: строки русские в коде, как везде.

## Проверка

```bash
cargo test -q -p tn-core -p tn-shell -p tn-tui       # состояние, двери, протокол
scripts/smoke.sh                                     # сценарий: view paper / view reading / state
cargo test -q -p tn-ui --features gui --test ui_rules   # за человеком (GUI в песочнице запрещён)
```

Сценарий смоука: `view paper dark`, `state` (ожидается `"paper":"dark"`), `view reading on`, `state`
(`"reading_mode":true`, `wrap:true`), `view reading off` (`wrap` вернулся прежним), `view paper system`.

## Приёмка

- [ ] `F11` включает и выключает режим чтения; `Esc` по-прежнему закрывает окно.
- [ ] `Ctrl+Shift+P` и «Вид → Бумага» переключают `System → Dark → Light`; окно перекрашивается
      целиком, включая полосу прокрутки, номера строк и выделение.
- [ ] В режиме чтения текст в колонке ~760 px, номера строк в `F3` скрыты, строки выше в 1.25 раза,
      прокрутка совпадает с высотой строк.
- [ ] `state.text.reading_mode` и `state.text.paper` меняются и видны в протоколе.

## Доки

- `docs/KEYS.md` §7d — `F11`, `Ctrl+Shift+P` с источником «наше: в TC нет».
- `docs/GUI.md` — полосы окон в режиме чтения, бумага.
- `docs/HEADLESS.md` — `state.text.reading_mode`, `state.text.paper`, двери `view paper`/`view reading`.
- `roadmap/FM_roadmap.md` — `FM-50` после закрытия.

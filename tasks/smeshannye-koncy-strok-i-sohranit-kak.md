# Карточка F4-17: смешанные концы строк и «Сохранить как…» в правке

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает строкой «Заход N» в `PLAN.md`, а файл удаляется).

**Статус:** [ ]

**Заход:** 49 · аудит F3/F4 (пункт 12 и пункт 3 раздела «Что добавить» отчёта `/home/user/audit-f3-f4-2026-12-02.md`).

**Зачем:** файл, где `CRLF` и `LF` вперемешку, показывается одним стилем, а запись молча приводит всё
к одному — человек не знает, что переписал файл. И у правки нет «Сохранить как», хотя у просмотра есть.

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-fs/src/textfile.rs` | `TextFile::line_ending`, `crlf`, `write_text_file_checked`, `WrittenText` | — |
| `crates/tn-shell/src/textwindow.rs` | `TextWindow::{line_ending, set_line_ending}` | — |
| `crates/tn-shell/src/editor.rs` | `editor_set_line_ending`, `editor_toggle_line_ending`, `save_editor`, `editor_file_name` | — |
| `crates/tn-shell/src/viewer.rs` | `open_save_view_as`, `viewer_save_as` — образец «сохранить как» | — |
| `crates/tn-shell/src/state.rs` | блоки `editor`/`viewer` (`line_ending`) | — |
| `crates/tn-core/src/dialog.rs` | `Dialog::confirm`/`save_view_as` — образец вопроса и формы | — |
| `crates/tn-tui/src/protocol/text.rs` | дверь `editor eol <метка>`, `editor toggle-eol` | — |

Больше в коде ничего не открывать. Нужен адрес, которого нет в таблице — вопрос человеку.

## Что сделать

1. `tn-fs`: у `TextFile` появляется `mixed: bool` — в файле есть и `\r\n`, и `\n` вне `\r\n`.
2. `state.editor.line_ending` / `state.viewer.line_ending` получают значение `"mixed"`; в футере и
   заголовке — `CRLF+LF`, а не `CRLF`.
3. Запись файла с `mixed` спрашивает: «Концы строк разные (CRLF+LF). Привести к LF?» с кнопками
   «Привести к LF» / «Оставить как есть» / «Отмена», по умолчанию «Отмена». «Оставить как есть»
   пишет байты без перевода (нужна запись «как было», а не через `write_text_file_checked`).
4. `editor save-as <путь>` + пункт меню «Файл → Сохранить как…»: пишет буфер в новый путь тем же
   `write_text_file_checked`, существующий файл не перезаписывает (как `viewer_save_as`), после записи
   окно продолжает смотреть на новый путь.
5. `state.editor.path` после «сохранить как» — новый путь; панель перечитывается (`refresh_both`).

## Чего не трогать

- `editor_set_line_ending`/`toggle`: они меняют **намерение** буфера, а не файл — правило остаётся;
- `crates/tn-shell/src/viewer.rs::viewer_save_as` — образец, не место правки (кроме чтения);
- тесты, которых нет в таблице адресов (`AGENTS.md` §5.9).

## Проверка

```bash
cargo test -p tn-fs textfile
cargo test -p tn-shell editor
cargo test -p tn-tui --test protocol
```

## Приёмка (что должно быть видно)

- [ ] файл с `CRLF` и `LF` показывает `mixed` в `state` и `CRLF+LF` в подписи;
- [ ] `F2` на таком файле спрашивает, а не переписывает молча; «Отмена» ничего не пишет;
- [ ] `editor save-as /новый/путь` создаёт файл, а существующий не затирает;
- [ ] после «сохранить как» `state.editor.path` новый, панель видит новый размер.

## Доки, которые надо поправить

- `docs/HEADLESS.md` — `editor save-as`, `state.*.line_ending` (`mixed`).
- `docs/FS-SAFETY.md` — абзац про концы строк: смешанные не переписываем без ответа.
- `docs/KEYS.md` §7d — «Сохранить как…» в правке.
- `roadmap/EDITOR_roadmap.md` — F4-02 дополнить.

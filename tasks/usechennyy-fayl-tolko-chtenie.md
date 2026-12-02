# Карточка F4-16: усечённый файл открывается в правку только на чтение

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает строкой «Заход N» в `PLAN.md`, а файл удаляется).

**Статус:** [ ]

**Заход:** 49 · аудит F3/F4 (находка B10 и пункт 6 отчёта `/home/user/audit-f3-f4-2026-12-02.md`).

**Зачем:** файл больше 8 МБ открывается в правку, печатать в нём можно, а `F2` каждый раз отвечает
`truncated-file` — человек узнаёт об этом после правки. Плюс `state.viewer.lines` выдаёт число строк
прочитанной части за число строк файла.

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-shell/src/editor.rs` | `open_edit_path_now` (флаг `readonly`), `save_editor` (отказ), `editor_title` | — |
| `crates/tn-shell/src/viewer.rs` | `Viewer::line_count`, `viewer_title`, `render_viewer` («показано начало») | — |
| `crates/tn-shell/src/state.rs` | блоки `editor`/`viewer` в `state_json` | — |
| `crates/tn-fs/src/textfile.rs` | `TextFile::{truncated, bytes, lines}` | — |
| `crates/tn-ui/src/windows.rs` | заголовок и футер окон (`chrome_title`, `status_bar`) — читать | — |
| `crates/tn-tui/tests/protocol.rs` | тест про «показано начало» у просмотра | — |

Больше в коде ничего не открывать. Нужен адрес, которого нет в таблице — вопрос человеку.

## Что сделать

1. Воспроизвести: файл 17 МБ, `edit open` → «открыто начало», `edit type X` проходит,
   `edit save` → `error: truncated-file: saving a partial buffer is disabled`.
2. На открытии усечённого файла `readonly = true` сразу (как у файла с битом «только чтение»), а не
   после первой попытки записи; попытка печатать отвечает `read-only`, а не молчанием.
3. Причина видна в модели: `state.editor.truncated: true` и `state.editor.lines_total: null`;
   у просмотра то же поле (`lines_total`) — `null`, если прочитано целиком, число — если нет.
4. Подсказка/футер окна правки говорит словами: «открыто начало (16.3 Мб): правка только для чтения,
   `F3` покажет начало, `F5` перечитает».
5. `EDIT_LIMIT` не менять: 8 МБ остаются.

## Чего не трогать

- `crates/tn-shell/src/lib.rs` — предел не трогать (сведение пределов — FM-46);
- `crates/tn-fs/src/textfile.rs` — усечение не переписывать;
- тесты, которых нет в таблице адресов (`AGENTS.md` §5.9).

## Проверка

```bash
cargo test -p tn-shell editor
cargo test -p tn-shell viewer
cargo test -p tn-tui --test protocol
```

## Приёмка (что должно быть видно)

- [ ] 17 МБ файл в правке: `edit type X` → `error: read-only`, а не «принято, но не сохранить»;
- [ ] `state.editor.truncated` и `lines_total` называют правду;
- [ ] `state.viewer.lines_total` не даёт принять прочитанную часть за весь файл;
- [ ] маленький файл по-прежнему открывается на запись без лишних предупреждений.

## Доки, которые надо поправить

- `docs/HEADLESS.md` — `state.editor.truncated`, `state.editor.lines_total`, `state.viewer.lines_total`.
- `docs/FS-SAFETY.md` — абзац «частичный буфер не пишем»: теперь и «печатать не даём».
- `roadmap/EDITOR_roadmap.md` — F4-10 (постраничная правка) сослаться на эту карточку как на временную меру.

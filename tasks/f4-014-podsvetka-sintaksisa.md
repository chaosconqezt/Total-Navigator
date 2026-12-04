# Карточка F4-14: подсветка синтаксиса — `tn-core/src/syntax.rs`

**Вид:** фича   **Тема:** редактор   **Приоритет:** P3   **Ждёт:** —   **Вместе с:** —

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает строкой «Заход N» в `docs/JOURNAL.md`, а файл уезжает в `archive/`).

**Статус:** [ ]

**Заход:** 48 · аудит F3/F4 (пункт 1 раздела «Что добавить» отчёта `/home/user/audit-f3-f4-2026-12-02.md`).

**Зачем:** F4-07 в роадмапе помечен `[x]` как «подсветка синтаксиса», а подсветки в коде нет вообще:
есть только журнальные классы строк (`highlight::classify`) и ANSI. После этой карточки `.rs`, `.json`,
`.toml`, `.md` и `.diff` читаются цветом, а роадмап перестаёт врать.

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-core/src/lib.rs` | список модулей — здесь появляется `syntax` | — |
| `crates/tn-core/src/highlight.rs` | `LineClass`, `AnsiSpan` — образец «тон строки + куски» | — |
| `crates/tn-core/src/markdown.rs` | `render` → `{text, runs}` — образец кусков строки | — |
| `crates/tn-shell/src/viewer.rs` | `ViewerRow`, `Viewer::rows` — сюда приходят `runs` | — |
| `crates/tn-shell/src/editor.rs` | `Editor::rows` — то же для правки | — |
| `crates/tn-shell/src/state.rs` | блоки `viewer`/`editor` (новое поле `syntax`) | — |
| `crates/tn-ui/src/windows/mod.rs` | `ansi_line`, рисование `runs` — читать, не править | — |
| `roadmap/EDITOR_roadmap.md` | пункт F4-07: разбить на сделанное и это | — |

Больше в коде ничего не открывать. Нужен адрес, которого нет в таблице — вопрос человеку.

## Что сделать

1. Новый модуль `tn-core/src/syntax.rs`: `Kind::from_path` (json, toml, rust, markdown, diff, log,
   иначе `plain`), `tokenize(line: &str, kind) -> Vec<Span>` где `Span { start, end, tone }` и
   `Tone` — ключевое слово, строка, число, комментарий, ключ/раздел, пунктуация. Без новых зависимостей
   и без состояний между строками (многострочные блоки — не в этой карточке).
2. `ViewerRow.runs` заполняется в `Viewer::rows` (сейчас заполняется только веткой Markdown) и в
   `Editor::rows`; Markdown-разметка остаётся как есть — свой рендер главнее.
3. `state.viewer.syntax` / `state.editor.syntax` — имя языка словами (`rust`, `toml`, `plain`).
4. Пункт F4-07 в `roadmap/EDITOR_roadmap.md` привести к правде: «подсветка синтаксиса — F4-14», а
   скобки, палитра цветов и автопроверка — уже сделаны (они там же).
5. Окно рисует `runs` тем же путём, что ANSI-куски (`ansi_line`) — правку окна проверяет человек.

## Чего не трогать

- `crates/tn-core/src/highlight.rs` — журнальные классы и ANSI не переписываются;
- `crates/tn-core/src/markdown.rs` — рендер Markdown не переписывается;
- правила трея/темы (`tn-core/src/color.rs`, `gpui-kit-theme`) — цвета берутся из ролей, как у ANSI;
- тесты, которых нет в таблице адресов (`AGENTS.md` §5.9).

## Проверка

```bash
cargo test -p tn-core syntax
cargo test -p tn-shell viewer
cargo test -p tn-shell editor
cargo test -p tn-tui --test protocol
```

## Приёмка (что должно быть видно)

- [ ] `.rs` с `fn`, `"строка"`, `// комментарий`, `42` даёт разные куски в `runs`;
- [ ] `.json`/`.toml`: ключи и строки различаются, `#`-комментарий в TOML виден;
- [ ] `.md` по-прежнему показывается рендером разметки, а не лексером;
- [ ] `state.viewer.syntax` называет язык, для незнакомого файла — `plain`;
- [ ] строка F4-07 в роадмапе больше не обещает сделанного.

## Доки, которые надо поправить

- `docs/ARCHITECTURE.md` §1а — карта «фича → файл»: `syntax.rs`.
- `docs/UI.md` — абзац про цвет строки: синтаксис главнее журнального класса, ANSI главнее обоих.
- `roadmap/EDITOR_roadmap.md` — F4-07 и `roadmap/VIEWER_roadmap.md` (F3-11 рядом).

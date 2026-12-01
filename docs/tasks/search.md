# Карточка: поиск файлов `Alt+F7`

**Зачем:** пункт «Поиск файлов…» перестаёт быть `✗`.

## Адреса

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-core/src/filter.rs` | `glob`, `matches` — маски | вся (короткая) |
| `crates/tn-fs/src/lib.rs` | как устроен `scan_branch` (обход, защита от циклов) | по имени |
| `crates/tn-core/src/menu.rs` | «Инструменты»: `Missing("Поиск файлов…")` | ~245 |

## Что сделать

1. `crates/tn-fs/src/search.rs`: `SearchQuery{root, mask, subdirs, content, limit, skip_hidden}`,
   `SearchHit{path, size, line, text}`, `SearchReport{hits, scanned, truncated, cancelled}`,
   `search(&query, cancel: &AtomicBool)`.
2. Маска — через `tn_core::filter::glob`; обход — свой стек, симлинки не разворачивать; содержимое
   читать только при `content`, до 1 МБ на файл; отмена каждые 128 записей.
3. `tn-core`: `Command::SearchFiles` (`search_files`), `keys.rs` → `alt-f7`,
   `menu.rs` → `MenuEntry::Item`, диалог `DialogKind::Search` (маска, «в содержимом», «с подкаталогами»).
4. `tn-shell`: запуск в очереди задач, `Esc` — отмена, результат — `Dialog::pick`,
   `Enter` — переход в каталог файла и курсор на нём.
5. `tn-tui`: `search <маска>`, `search content <текст>`, `search cancel`, `search close`,
   `state.search{query,hits,scanned,truncated}`.

## Чего не трогать

- панель до `Enter` не меняется — это правило, а не недоработка;
- regex и индексация не делаются.

## Проверка

```bash
cargo test -p tn-fs search
cargo test -p tn-shell search
cargo clippy -q --all-targets
```

## Приёмка

- [ ] маска `*.rs;*.toml` находит файлы и в подкаталогах;
- [ ] `subdirs = false` не заходит вглубь;
- [ ] `content` возвращает номер строки и текст;
- [ ] лимит 10 000 даёт `truncated: true`;
- [ ] `Esc` останавливает обход (`cancelled: true`), панель не тронута.

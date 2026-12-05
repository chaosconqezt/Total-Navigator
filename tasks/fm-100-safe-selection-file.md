# Карточка FM-100: безопасное чтение внешних файловых входов

**Вид:** правка   **Тема:** надёжность   **Приоритет:** P1   **Ждёт:** FM-87   **Вместе с:** —   **Проверка:** тест

**Исходные пункты:** A9/A20 (файл отметок) и A12 (конфигурация, SFV, `.trashinfo`). Слои объединены по общей проблеме неограниченного чтения; разные форматы и эффекты остаются отдельными подпунктами этой карточки. В эту карточку поглощена прежняя FM-101 (отдельный файл карточки удалён).

**Статус:** [~] — A12 bounded reader и A9/A20 worker/read-format регрессии перепроверены в этом заходе: `cargo test --locked -p tn-fs` — 348 passed, 2 ignored; `-p tn-shell` — 413 passed, 1 ignored; protocol 81/81, docs 33/33. Сценарии exact-limit/limit+1, FIFO/ссылка, JSON v2, round-trip whitespace/tab/%/Unicode/LF, non-UTF8 save refusal и stale response входят в зелёные тестовые наборы. Scope gate общего рабочего дерева не прошёл из-за изменений вне карточки; FM-87 остаётся открытой зависимостью, поэтому FM-100 не закрываю.

**Подтверждено чтением кода, не runtime:**
- До текущей правки `load_selection_file` синхронно делал `read_to_string`, затем `trim()` каждой строки; это было статической находкой A9/A20. Теперь добавлены очередь FM-87, предел 1 MiB, привязка результата к панели/вкладке/каталогу/поколению и формат v2; эксплуатационное поведение ещё требует тестового прогона.
- A12 подтверждённо исправлен: `config::read`, `verify_sfv_with` и `restore_one` используют общий bounded reader; пределы и текущие проверки ниже. Чтение ограничено и всё равно сохраняет прежние caller-ошибки, а `.trashinfo` не применяется при превышении.

**Зачем:** все недоверенные или потенциально большие файловые входы получают обоснованные пределы и явный отказ при превышении; файл отметок дополнительно читается в worker и сохраняет пути обратимо.

## Адреса

| Файл | Что смотреть |
|---|---|
| `crates/tn-shell/src/compare.rs` | `save_selection_file`, `load_selection_file` |
| `crates/tn-shell/src/jobs.rs` | `ReportWork`, постановка/результат чтения в worker |
| `crates/tn-fs/src/ops.rs`, `textfile.rs` | bounded/no-follow чтение и проверки стабильности |
| `crates/tn-core/src/pane.rs` | `restore_marks` — применение прочитанных отметок |
| `crates/tn-fs/src/config.rs` | `config::read` и его callers |
| `crates/tn-fs/src/digest.rs` | чтение списка в `verify_sfv_with` |
| `crates/tn-fs/src/trashbin.rs` | чтение `.trashinfo` в `restore_one` |
| тесты `tn-shell`, `tn-fs`, `tn-tui` | границы чтения, parser/round-trip и протокольные ответы |
| `docs/KEYS.md`, `HEADLESS.md`, `FS-SAFETY.md` | форматы, пределы и wire-ошибки |

## Объём работ

### A9/A20 — файл отметок

1. **Реализовано, не проверено тулчейном:** предел 1 MiB через bounded reader; отказ без частичного применения.
2. **Реализовано, runtime не проверено:** worker FM-87 и привязка ответа к стороне/активной вкладке/каталогу/поколению; ошибка и stale response не снимают/не заменяют отметки.
3. **Частично реализовано:** v2 — JSON-массив UTF-8 путей; legacy line-format остаётся читаемым с точным сохранением пробелов/табов. Обычное сохранение явно отказывает для non-UTF8; ANSI-режим остаётся прежним и lossy. Нужны проверки CR/LF, `%`, Unicode, non-UTF8 отказа и повреждённого файла.
4. Семантика `Pane::restore_marks` для путей вне каталога не менялась.

### A12 — конфигурация, SFV и `.trashinfo`

1. **Готово:** конфигурация — 1 MiB (обычно килобайты), SFV — 16 MiB (сотни тысяч типовых строк), `.trashinfo` — 64 KiB (запас для процентного кодирования практического пути и заголовков); лимиты описаны в FS-SAFETY.md.
2. **Готово:** reader проверяет metadata и читает до `limit + 1`; ровно limit принимается, limit+1 — явный отказ, усечённое содержимое не возвращается.
3. **Готово с платформенной оговоркой:** тип проверяется до открытия; Linux использует no-follow open и post-read сверку, FIFO/ссылка отвергаются до чтения. На других ОС гонка между проверкой и открытием остаётся.
4. **Готово:** предел возвращается как `FsError::Io` с числом байт; SFV caller не получает частичный отчёт, config не выдаёт умолчания, `.trashinfo` даёт `refused` и не переносит файл.

## Проверки и критерии готовности

- **A12 проверено:** `ops::tests::bounded_text_reader_*` (точный предел/предел+1, ссылка и FIFO), `config::tests::configuration_read_accepts_exact_limit_and_refuses_limit_plus_one`, `digest::tests::sfv_list_accepts_exact_limit_and_refuses_limit_plus_one`, `trashbin::restore_tests::trashinfo_read_accepts_exact_limit_and_refuses_limit_plus_one_without_restoring`.
- **A9/A20 Linux-проверки прошли:** `tn-shell` — 409 passed, 1 ignored (после последней правки); integration round-trip whitespace/tab/%/Unicode/LF; exact 1 MiB принят reader-ом, limit+1 отказал без изменения отметок; повреждённый JSON отказал без применения; non-UTF8 save refusal. Handler guard покрывает другую панель/вкладку/каталог/поколение; отдельный integration test ставит настоящий `load_selection_file` в Jobs, переключает на новую вкладку с тем же каталогом, а затем доставляет результат через `wait_jobs`: результат отклонён и отметки старой вкладки сохранены. Linux runtime-путь worker-to-UI теперь проверен; Windows открытия файла остаётся только cross-target, не runtime.
- Linux проверяет закреплённый no-follow путь; Windows cross-target проверяет компиляцию, не runtime-свойства открытия.
- `FM-87` согласует очередь selection-read; остальные операции не переводить в worker автоматически без проверки их UI-пути.

# Не-GUI аудит Total Navigator (CORE-001 … CORE-025)

**Ревизия кода:** `7ce6256` (`crates/tn-fs`, `crates/tn-platform`, `crates/tn-core`, `crates/tn-shell`, `crates/tn-tui`, `crates/tn-app/src/main.rs`)  
**Область:** файловые операции и безопасность ФС, платформенные обёртки, текстовые движки/буферы, логика `Shell` (очередь задач, панели, поиск, редактор `F4`, просмотрщик `F3`, диалоги), headless-протокол `tn-tui` и маршрутизация ввода.  
**Метод:** полный статический анализ всего не-тестового кода не-GUI крейтов (дополнительно проверены точки стыка с `crates/tn-ui/src/windows/editor.rs` и `crates/tn-ui/src/input.rs`). Тесты и Clippy запускались — результаты в разделе 5; сборка GUI и платформенная проверка Windows/macOS не проводились.

---

## Сводный реестр исходных находок

> **Статус после второго прохода (раздел 6):** CORE-001…CORE-023 исправлены и перепроверены по коду; CORE-024 исправлен **неполно** — три читающие двери остались синхронными (6.5); CORE-025 закрыт по всем пунктам, кроме выбора правил регистра тома в массовом переименовании (6.4). Открытые мелочи перечислены в 6.2, 6.4, 6.5; отдельно в 6.3 названо поведение, которое не дефект, но требует явного текста в отчёте. Таблица ниже — история исходных находок, а не список открытых задач.

| ID | Приоритет | Подсистема | Исходная проблема | Файл / точка | Статус |
|---|---|---|---|---|---|
| **CORE-001** | Высокий | `tn-fs`, текст/кодировки | `utf16_has_no_lone_surrogates` принимает оба порядка байтов, пропуская невалидный UTF-16 с последующей порчей через `U+FFFD` | `crates/tn-fs/src/textfile.rs:570-600` | Исправлено в коде |
| **CORE-002** | Высокий | `tn-fs`, копирование/перенос | Отмена `copy_tree` пишется не в возвращаемый `out.canceled`, а циклы копирования не проверяют `report.canceled` | `crates/tn-fs/src/ops.rs:865-895, 952-980, 1335-1339` | Исправлено в коде |
| **CORE-003** | Высокий | `tn-platform`, терминал | На Linux для `xterm` передаётся `xterm -e <dir>` — каталог запускается как команда вместо `current_dir` | `crates/tn-platform/src/terminal.rs:28, 40-42` | Исправлено в коде |
| **CORE-004** | Высокий | `tn-core`, редактор `Buffer` | `replace_span` сбрасывает `redo`/`saved_revision`; `apply_block` стирает весь `undo`/`redo` и неверно сдвигает курсор | `crates/tn-core/src/edit.rs:793-804, 1168-1183` | Исправлено в коде |
| **CORE-005** | Высокий | `tn-shell`, очередь/буфер обмена | При конфликте в `cut-paste` разбиение на `PendingRest` оставляет перенесённые файлы в cut-буфере и дублирует журнал | `crates/tn-shell/src/queue.rs:448-460` | Исправлено в коде |
| **CORE-006** | Высокий | `tn-shell`, очередь/диалоги | `result_wants_a_dialog` не учитывает `finished.dupes.is_some()`, поэтому отчёт дубликатов сносит открытый диалог | `crates/tn-shell/src/queue.rs:381-388, 876-886` | Исправлено в коде |
| **CORE-007** | Высокий | `tn-shell`/`tn-core`, поиск и фокус | `search_panel_activate` теряет фокус целевого файла из-за старых строк панели; `rebuild(true)` сбрасывает фокус в каталогах >200 файлов | `crates/tn-shell/src/search.rs:134-150`, `pane.rs:394-403, 1085-1091`, `boot.rs:373-386` | Исправлено в коде |
| **CORE-008** | Высокий | `tn-shell`, панели и вкладки | `SwapPanes` не меняет `search_panel`/`branch`/`scan_failed`; `NewTabBackground` создаёт незагруженную пустую вкладку | `crates/tn-shell/src/dispatch.rs:247-253, 366-370` | Исправлено в коде |
| **CORE-009** | Обычный | `tn-shell`, вкладки | `TabbedPane::close` кладёт путь в `closed` до отказа по `active_lock() == 2` | `crates/tn-shell/src/lib.rs:327-338` | Исправлено в коде |
| **CORE-010** | Обычный | `tn-shell`, размеры папок | `enqueue_all_sizes` не отфильтровывает `..` (`!entry.is_parent()`), ставя родительский каталог на замер | `crates/tn-shell/src/layout.rs:364-385` | Исправлено в коде |
| **CORE-011** | Высокий | `tn-shell`, диалоги/редактор | `SaveEditorAs` не вызывает `resume_editor_intent()`, оставляя окно открытым и вооружённый `editor_intent` | `crates/tn-shell/src/dialogs.rs:421`, `editor.rs:1093-1285` | Исправлено в коде |
| **CORE-012** | Обычный | `tn-shell`, редактор `F4` | `editor_set_encoding` при пустом `editor.bytes` у безымянного буфера падает `NotFound` на `"Без имени"` | `crates/tn-shell/src/editor.rs:1487-1497` | Исправлено в коде |
| **CORE-013** | Обычный | `tn-shell`, редактор `F4` | `editor_set_line_ending` не проверяет и не сбрасывает `mixed`, оставляя вопрос `EditorMixedEol` при `F2` | `crates/tn-shell/src/editor.rs:1554-1570` | Исправлено в коде |
| **CORE-014** | Высокий | `tn-shell`/`tn-core`/`tn-ui`, набор в `F4` | Через `press_in` / `editor_press_typing` не вводятся `space`, `+`, `-`, `*`, `/`, а заглавные буквы из `key_char` сбрасываются в строчные | `crates/tn-shell/src/editor.rs:2109-2128`, `keys.rs:58-72, 134-164` | Исправлено в коде |
| **CORE-015** | Обычный | `tn-shell`/`tn-core`, выделение | Протяжка мышью после 2×/3× клика назад до `anchor` выбрасывает из выделения стартовое слово/строку | `crates/tn-shell/src/viewer.rs:734-764`, `edit.rs:371-399` | Исправлено в коде |
| **CORE-016** | Обычный | `tn-shell`, просмотр `F3` | Клик включает курсор при `text_wrap == true` вопреки запрету; `viewer_close` не сбрасывает `viewer_follow` | `crates/tn-shell/src/viewer.rs:698-707, 1910-1959, 2623-2649` | Исправлено в коде |
| **CORE-017** | Обычный | `tn-shell`, диалоги/поиск | `QueryRename` делает `query_edit.take()` до валидации, ломая повторный ввод; `query_edit` не чистится при отмене | `crates/tn-shell/src/dialogs.rs:313-331, 375-397, 416-419` | Исправлено в коде |
| **CORE-018** | Обычный | `tn-shell`, диалоги `F3`/`F4` | `open_goto_line`, `open_replace`, `open_outline` ставят `self.dialog = Some(...)` в обход `dialog_open` | `crates/tn-shell/src/editor.rs:531-558`, `viewer.rs:1269-1279` | Исправлено в коде |
| **CORE-019** | Обычный | `tn-core`, HTML-просмотр | `tag_name` чувствителен к регистру: `<SCRIPT>`, `<STYLE>`, `<P>`, `<BR>`, `<DIV>` не обрабатываются | `crates/tn-core/src/html.rs:21-36` | Исправлено в коде |
| **CORE-020** | Высокий | `tn-tui`, протокол | `editor toolbar` без аргумента возвращает `None` после вывода, порождая `error: unknown-command: editor` | `crates/tn-tui/src/protocol/text.rs:224-228` | Исправлено в коде |
| **CORE-021** | Обычный | `tn-tui`, протокол | Ошибочные аргументы `copy`/`move`/`delete`/`paste`/`sort`/`wheel` печатают второй терминатор `.` | `crates/tn-tui/src/protocol/{ops.rs,panes.rs,input.rs}` | Исправлено в коде |
| **CORE-022** | Обычный | `tn-tui`, протокол | Команда `type` проверяет `editor` раньше `dialog`, печатая под открытым модальным диалогом | `crates/tn-tui/src/protocol/input.rs:64-73` | Исправлено в коде |
| **CORE-023** | Обычный | `tn-tui`, протокол | `sort` и `sort-column` не принимают `type` (`SortKey::Type`), хотя он заявлен в сообщении об ошибке | `crates/tn-tui/src/protocol/panes.rs:43-50, 161-168` | Исправлено в коде |
| **CORE-024** | Инвариант | `tn-shell`, UI-поток (`I24`) | `set_branch_selected` (`scan_branch`) и `delete_exact` выполняют синхронный файловый I/O на потоке интерфейса | `crates/tn-shell/src/layout.rs:390-428`, `tools.rs:796-818` | Исправлено в коде; неполно — см. 6.5 |
| **CORE-025** | Низкий | Разное (мелкие дефекты) | `svg_size` ловит `stroke-width=`; кнопки `F4` тулбара не согласованы с `unsaved-changes`/`truncated`; файлы выделения без `refresh_both()` | См. раздел 3 | Исправлено в коде, кроме регистра тома в mass rename — см. 6.4 |

---

## 1. Подтверждённые баги (High / Medium)

### CORE-001. Строгая проверка UTF-16 допускает противоположный порядок байтов и портит текст
- **Где:** `crates/tn-fs/src/textfile.rs:570-600` (`decode_file_bytes_strict`, `utf16_has_no_lone_surrogates`).
- **Причина:** для `TextEncoding::Utf16Le | TextEncoding::Utf16Be` вызывается `utf16_has_no_lone_surrogates(bytes)`, которая проверяет `String::from_utf16(&units).is_ok() || String::from_utf16(&big).is_ok()`, не различая запрошенный порядок байтов.
- **Следствие:** если байты валидны как LE, но содержат непарные суррогаты как BE (или наоборот), при смене кодировки на неверную через `editor_set_encoding` строгая валидация пропускает их, а `decode_bytes` (`textfile.rs:588`) молча превращает ошибки в `U+FFFD`, искажая файл при последующем сохранении.

### CORE-002. Потеря флага отмены и продолжение цикла после отмены в `ops.rs`
- **Где:** `crates/tn-fs/src/ops.rs:865-895` (`run_copy_confirmed`), `952-980` (`run_copy`), `1335-1339` (`one_entry_hooked`).
- **Причина:**
  1. В `one_entry_hooked` при `!copied` выставляется `report.canceled = true;` (`1337`), но возвращается `Ok(out)` (`1338`), где `out.canceled` остаётся `false`.
  2. Циклы в `run_copy_confirmed` (`891`) и `run_copy` (`977`) после `report.merge(part)` выходят только при `report.pending.is_some() || report.error.is_some()`, игнорируя `report.canceled`.
- **Следствие:** отмена, сработавшая внутри `copy_tree`, теряет флаг `canceled` в итоговом отчёте и не прерывает обход оставшихся элементов списка.

### CORE-003. Неверный запуск `xterm` на Linux
- **Где:** `crates/tn-platform/src/terminal.rs:28, 40-42` (`candidates`, `open_terminal`).
- **Причина:** в таблице кандидатов указано `("xterm", &["-e"])`, и `open_terminal` добавляет путь каталога позиционным аргументом (`command.args(*args).arg(dir)`).
- **Следствие:** запускается `xterm -e /path/to/dir`, где `-e` требует команду, а не рабочий каталог; для `xterm` рабочий каталог нужно задавать через `.current_dir(dir)` без `-e <dir>`.

### CORE-004. Поломка undo/redo, `saved_revision` и расчёта колонки в `Buffer`
- **Где:** `crates/tn-core/src/edit.rs:793-804` (`Buffer::replace_span`), `1168-1183` (`Buffer::apply_block`).
- **Причина:**
  - `replace_span` делает `*self = Buffer::from_text(&updated)` и восстанавливает только `self.undo`, сбрасывая `redo`, `revision` и `saved_revision`. После `Ctrl+Z` до исходного текста `is_dirty()` остаётся `true`.
  - `apply_block` (используется для блочных отступов) после `self.snapshot()` также присваивает `*self = Buffer::from_text(&updated)` вообще без восстановления `self.undo` (а также `redo` и `saved_revision`), полностью стирая историю правок.
  - В `apply_block` (`1178-1180`) новая колонка курсора считается как `col + edit.text.lines().next().map_or(0, |line| line.len().saturating_sub(self.line(row).map_or(0, str::len)))` — вычитая длину **уже обновлённой** строки `self.line(row)` и смешивая символьную позицию `col` с байтовой длиной `str::len`.

### CORE-005. Несброшенные «вырезанные» файлы и повторный intent после конфликта в `cut-paste`
- **Где:** `crates/tn-shell/src/queue.rs:448-460` (`take_job_result`), а также логика продолжения `PendingRest` в `dialogs.rs`/`queue.rs`.
- **Причина:** после завершения `"cut-paste"` (`report.pending.is_none() && !report.canceled`) очистка `self.clipboard` защищена сравнением `self.clipboard_confirmed.as_ref() == finished.confirmed.as_ref()` (`queue.rs:451`).
- **Следствие:** при любом конфликте на первом из нескольких вырезанных файлов очередь дробит перенос на префикс и `PendingRest`. После разрешения конфликта каждая из подзадач имеет `finished.confirmed` короче исходного `self.clipboard_confirmed` (`N`), проверка равенства никогда не срабатывает, и уже перенесённые файлы остаются «вырезанными» в буфере обмена; дополнительно `PendingRest` записывает второй intent в журнал и перезаписывает `last_op`.

### CORE-006. Отчёт о дубликатах перекрывает открытый модальный диалог
- **Где:** `crates/tn-shell/src/queue.rs:381-388, 876-886` (`take_job_result`, `result_wants_a_dialog`).
- **Причина:** ветка `if let Some(done) = finished.dupes.clone()` в `take_job_result` открывает `Dialog::report("Одинаковые файлы", ...)` (`386`), но `result_wants_a_dialog` (`876-886`) не проверяет `finished.dupes.is_some()`.
- **Следствие:** при открытом другом диалоге завершение задачи поиска дубликатов не откладывается в `held_results`, а затирает активный диалог.

### CORE-007. Потеря фокуса на целевом файле из поиска и при многопакетном сканировании
- **Где:** `crates/tn-shell/src/search.rs:134-150` (`search_panel_activate`), `crates/tn-core/src/pane.rs:394-403, 1085-1091`, `crates/tn-shell/src/boot.rs:373-386`.
- **Причина:**
  1. `search_panel_activate` снимает панель поиска (`search_panel_off`), запускает асинхронный `self.navigate(side, &dir)` (причём игнорирует ошибку — например, на заблокированной вкладке список поиска уже потерян, а возвращается `Outcome::Done`) и сразу вызывает `self.pane_mut(side).set_cursor_to_path(&path)` (`search.rs:148`).
  2. На этом шаге в `pane.rows` ещё находятся старые строки результатов поиска, включая `&path`. Поэтому `set_cursor_to_path` находит индекс в старых строках и выставляет `self.focus = None` (`pane.rs:396-398`). Когда приходит скан нового каталога, фокус потерян.
  3. Дополнительно, при чтении крупных каталогов (>200 записей) `set_entries_partial` (`boot.rs:373`) на первой партии вызывает `Pane::rebuild(true)`, где `self.focus.take()` (`pane.rs:1085`) поглощается до прихода последующих партий, а `staged_cursor` в `boot.rs:380` сохраняется только при `!moving`.

### CORE-008. Рассинхрон `SwapPanes` и пустые вкладки при `NewTabBackground`
- **Где:** `crates/tn-shell/src/dispatch.rs:247-253, 366-370`.
- **Причина:**
  - `Command::SwapPanes` меняет только `self.left.active_mut()` и `self.right.active_mut()`, оставляя на прежних сторонах индексированные по `Side` поля `branch`, `branch_failed`, `scan_failed`, `search_panel` и `pending_scans`.
  - `Command::NewTabBackground` открывает новую вкладку без запуска загрузки каталога, а переключение вкладок (`NextTab`, `PrevTab`, `tab_select`) не проверяет, была ли вкладка загружена — при переходе на фоновую вкладку панель остаётся пустой до ручного `Refresh`.

### CORE-009. `TabbedPane::close` мутирует стек закрытых вкладок до проверки блокировки
- **Где:** `crates/tn-shell/src/lib.rs:327-338`.
- **Причина:** путь вкладки помещается в `self.closed` (`331-334`) перед проверкой `if self.active_lock() == 2 { return false; }` (`335`). Попытка закрыть заблокированную вкладку засоряет стек `reopen` (`Ctrl+Shift+T`) и вытесняет старые записи.

### CORE-010. `enqueue_all_sizes` ставит на замер родительский каталог `..`
- **Где:** `crates/tn-shell/src/layout.rs:364-385`.
- **Причина:** фильтр `.filter(|entry| entry.is_dir())` (`370`) не проверяет `!entry.is_parent()`. Для `EntryKind::Parent` метод `is_dir()` возвращает `true`, поэтому в очередь ставится рекурсивный обход родительского каталога `..`.

### CORE-011. `SaveEditorAs` не возобновляет `editor_intent`
- **Где:** `crates/tn-shell/src/dialogs.rs:421`, `crates/tn-shell/src/editor.rs:1093-1285`.
- **Причина:** при закрытии или смене файла с несохранённым безымянным (`unnamed`) буфером устанавливается `self.editor_intent` (`Close` / `OpenPath`), а выбор «Сохранить» открывает `DialogKind::SaveEditorAs`. Обработчик в `dialogs.rs:421` вызывает только `self.editor_save_as(...)`, без `self.resume_editor_intent()`.
- **Следствие:** после «Сохранить как…» редактор не закрывается (или не открывает запрошенный файл), а сохранённый в памяти `editor_intent` неожиданно срабатывает позже при другом диалоге сохранения (`EditorOverwrite`, `EditorMixedEol`, `EditorSaveWarning`).

### CORE-012. Отказ смены кодировки на пустом безымянном буфере
- **Где:** `crates/tn-shell/src/editor.rs:1487-1497` (`editor_set_encoding`).
- **Причина:** когда `editor.bytes.is_empty()` (`1489`), метод перечитывает файл через `tn_fs::read_text_file(&path, EDIT_LIMIT)`. У безымянного буфера после `editor_new()` `bytes` пуст и `path == "Без имени"`, поэтому вызов завершается `NotFound`.

### CORE-013. `editor_set_line_ending` не очищает признак смешанных концов строк
- **Где:** `crates/tn-shell/src/editor.rs:1554-1570`, `crates/tn-shell/src/textwindow.rs:363-370, 432-434`.
- **Причина:**
  1. Проверка `if editor.window.line_ending() == ending { return Outcome::Done; }` (`editor.rs:1564`) не учитывает `editor.window.mixed()`.
  2. Установка нового окончания строки не вызывает `editor.window.set_mixed(false)`.
- **Следствие:** файл со смешанными концами строк и преобладающим `LF` нельзя перевести в `LF` через `editor eol LF`, а `F2` продолжает запрашивать `EditorMixedEol` даже после смены окончания строк.

### CORE-014. Пробел, `+ - * /` и верхний регистр из `key_char` ломаются в наборе текста `F4`
- **Где:** `crates/tn-shell/src/editor.rs:2109-2128` (`editor_press_typing`), `crates/tn-core/src/keys.rs:58-72, 134-164` (`Key::from_name`, `Chord::parse`), `crates/tn-ui/src/windows/editor.rs:346-369`.
- **Причина:**
  - Редактор `F4` пересылает весь пользовательский ввод через `editor_key_text_with_char` → `press_in` → `editor_press_typing`, не вызывая `editor_type`.
  - `Chord::parse` разбирает `"space"` в `Key::Space`, а `+`/`-`/`*`/`/` (и `num+`/`num-`/`num*`/`num/`) в `Key::Plus`/`Minus`/`Star`/`Slash`, тогда как `editor_press_typing` принимает только `Key::Char(ch)` (`2113`) — все эти клавиши возвращают `None` и не печатаются (а голое `"-"` дополнительно не поддерживается в `editor_press`).
  - Одиночная заглавная буква от раскладки (`key_char`, например при `Shift` или `CapsLock`) приходит как `"A"` или `"Д"`; `Chord::parse` создаёт `Chord { key: Key::Char('A'), shift: false, ... }`, а `editor_press_typing` (`2116-2120`) при `chord.shift == false` переводит букву обратно в нижний регистр.

### CORE-015. Протяжка выделения назад теряет стартовое слово или строку
- **Где:** `crates/tn-shell/src/viewer.rs:734-764` (`Viewer::pointer_drag`), `crates/tn-core/src/edit.rs:371-399` (`Buffer::extend_to_word`, `Buffer::extend_to_line`).
- **Причина:** 2×/3× клик ставит `anchor` в начало слова/строки (`start` или `0`), а каретку — в конец. При протяжке назад (`(row, start) < anchor` или `(row, 0) < anchor`) `anchor` не переносится на правую границу исходного слова/строки, поэтому начальный фрагмент выпадает из выделения.

### CORE-016. Клик в `F3` обходит запрет каретки при `text_wrap`; `viewer_close` не сбрасывает `follow`
- **Где:** `crates/tn-shell/src/viewer.rs:698-707, 1910-1959, 2623-2649`.
- **Причина:**
  - `viewer_toggle_cursor` (`1918`) и `viewer_select_all` (`1947`) запрещают включать курсор/выделение при `self.text_wrap`, но `viewer_pointer_click` → `Viewer::pointer_down` (`707`) включает `self.cursor = true` без проверки `text_wrap`.
  - `viewer_close` (`2623-2649`) не сбрасывает `self.viewer_follow = false`, оставляя автодочитывание хвоста включённым для следующего открытого файла.

### CORE-017. Потеря состояния `query_edit` при повторном вводе в `QueryRename` и при отмене
- **Где:** `crates/tn-shell/src/dialogs.rs:313-331, 375-397, 416-419`.
- **Причина:** `DialogKind::Name(NameAction::QueryRename)` помечен как `reusable` (`400`), но `self.query_edit.take()` выполняется до `apply_query_rename` (`416`). После первой ошибки валидации диалог переоткрывается уже без `query_edit`, и повторный `Enter` всегда возвращает `Outcome::Error("no-query-edit")`. При закрытии диалога (`Choice::Cancel | Choice::No` и `dialog_cancel_now`) `self.query_edit` также не очищается.

### CORE-018. Прямое присваивание `self.dialog` в обход `dialog_open(...)`
- **Где:** `crates/tn-shell/src/editor.rs:531-558` (`open_goto_line`, `open_replace`), `crates/tn-shell/src/viewer.rs:1269-1279` (`open_outline`).
- **Причина:** запись `self.dialog = Some(...)` напрямую минует `dialog_open`, не обновляя `dialog_owner` и не сбрасывая остаточные контексты предыдущих диалогов (`pending_delete`, `rename_target` и т.п.).

### CORE-019. Регистрозависимый разбор тегов в HTML-просмотрщике
- **Где:** `crates/tn-core/src/html.rs:21-36` (`to_text`, `tag_name`).
- **Причина:** `tag_name(tag)` не приводит имя тега к нижнему регистру, поэтому `<SCRIPT>`, `<STYLE>`, `<P>`, `<BR>`, `<DIV>` не отбрасывают содержимое скриптов/стилей и не создают переводов строк.

### CORE-020. `editor toolbar` без аргументов ломает парсер команд `tn-tui`
- **Где:** `crates/tn-tui/src/protocol/text.rs:224-228`.
- **Причина:** после вывода тулбара при пустом `arg` выполняется `return None;`, сигнализируя диспетчеру `protocol::handle`, что команда не распознана; клиент получает текст тулбара, а затем `error: unknown-command: editor`.

### CORE-021. Двойной терминатор `.` в ответах об ошибках `tn-tui`
- **Где:** `crates/tn-tui/src/protocol/ops.rs:19, 36, 70`; `crates/tn-tui/src/protocol/panes.rs:73`; `crates/tn-tui/src/protocol/input.rs:102`.
- **Причина:** при ошибочных аргументах у `copy`, `move`, `delete`, `paste`, `sort` и `wheel` обработчик печатает `writeln!(out, ".");` перед `return Some(Control::Continue)`, после чего главный цикл в `crates/tn-tui/src/main.rs:80` печатает второй разделитель `.`.

### CORE-022. Неверный приоритет фокуса у команды `type` в `tn-tui`
- **Где:** `crates/tn-tui/src/protocol/input.rs:64-73`.
- **Причина:** ветка проверяет `shell.editor().is_some()` раньше `shell.dialog().is_some()`. Если поверх редактора открыт модальный диалог, команда `type` вводит текст в редактор под диалогом.

### CORE-023. В протоколе `sort` и `sort-column` отсутствует сортировка `type`
- **Где:** `crates/tn-tui/src/protocol/panes.rs:43-50, 161-168` (`SortKey::Type` в `crates/tn-core/src/sort.rs:15`).
- **Причина:** подсказка об ошибке в `panes.rs:59` перечисляет `name|ext|type|size|mtime|ctime|none`, однако ветка `"type" => Some(SortKey::Type)` отсутствует в `match name` как в `sort`, так и в `sort-column`.

---

## 2. Нарушения инвариантов (`docs/INVARIANTS.md` / `docs/FS-SAFETY.md`)

### CORE-024. Синхронный файловый I/O на основном потоке модели (`I24`)
- **`Shell::set_branch_selected` (`crates/tn-shell/src/layout.rs:390-428`):** вызывает `tn_fs::scan_branch(&root)` синхронно в потоке интерфейса вместо фонового сканера. Кроме того, при возврате `Err(error)` на строке `417` остаётся `self.branch_selected = true`, предварительно установленное в `dispatch.rs:373`.
- **`Shell::delete_exact` (`crates/tn-shell/src/tools.rs:796-818`):** синхронно выполняет `tn_fs::trashbin::put_exact_in` и `ops::remove_exact` на потоке UI, хотя асинхронный метод постановки в очередь `Jobs::enqueue_delete` уже реализован в `crates/tn-shell/src/jobs.rs:902`.

---

## 3. Мелкие дефекты и краевые случаи (`CORE-025`)

- **`crates/tn-fs/src/image.rs:176-194` (`svg_size` / `attr_px`):** поиск `tag.find("width=")` может ложно сработать на атрибуте вроде `stroke-width="..."` вместо `width="..."`.
- **`crates/tn-shell/src/editor.rs:2204-2213, 2307-2314` (`editor_toolbar` и `open_edit_path_from_dialog`):** кнопки `new`, `open` и `saveas` остаются доступными в тулбаре при несохранённых изменениях или усечённом файле (`truncated`), тогда как `editor_new` и `open_edit_path_from_dialog` отказывают с `unsaved-changes` без вопроса о сохранении.
- **`crates/tn-shell/src/editor.rs:1726` (`editor_transform`):** при отсутствии синтаксиса комментариев (`comment == None`) `Transform::Comment` возвращает `Outcome::Error("no-comment")`, а `Transform::Uncomment` падает в `"nothing-to-change"`.
- **`crates/tn-shell/src/compare.rs:300-440` (`columns_save`, `save_selection_file`):** при создании файла колонок/выделения в текущей папке панели не вызывают `self.refresh_both()` и выполняют запись через `OpenOptions` синхронно.
- **`crates/tn-shell/src/tools.rs:888` (`rename_cursor`):** в `OpReport` при переименовании всегда выставляется `files: 1`, даже если переименован каталог.

---

## 4. Что проверено и признано корректным

- **Запрет паник в продакшене (`I26`):** во всём не-тестовом коде единственные вызовы `.expect` / `unreachable!` — парсинг статических констант в `crates/tn-core/src/keys.rs:473` и недостижимая (защищённая предварительной проверкой `ButtonKind::Missing` на строках `2350-2352`) ветка в `crates/tn-shell/src/editor.rs:2387`.
- **Защита от гонок и подмен ФС на Linux (`tn-fs`):** `delete.rs`, `trashbin.rs`, `dupes.rs`, `dupes_verify.rs`, `split.rs`, `search.rs`, `link.rs`, `attributes.rs`, `digest.rs` и `ops.rs` последовательно применяют дескрипторные проверки `O_PATH | O_NOFOLLOW`, валидацию `/proc/self/fd` (`fstatfs == 0x9fa0`) и сверку идентичности `Snapshot::same_element`; `RemovalPlan::execute` осознанно возвращает `trash_removal_unavailable()` без удаления по имени; `drives.rs` гарантирует корневой фолбэк `/`.
- **Минимальный `unsafe`:** единственное место с `unsafe` во всей кодовой базе — FFI-вызовы `libc::statvfs` и `GetDiskFreeSpaceExW` в `crates/tn-platform/src/disk.rs` с документированными инвариантами безопасности.

---

## 5. Результаты исправлений и проверки

- Исправления для CORE-001…CORE-025 внесены; отдельные регрессии добавлены в `tn-fs`, `tn-shell` и `tn-tui`. В частности, CORE-024 теперь ставит сканирование выбранной ветки и подтверждённое удаление в очередь; CORE-025 переносит сохранение колонок/выделения в worker, обновляет панели и считает переименование каталога как каталог.
- Проверка: `cargo test -q -p tn-core -p tn-fs -p tn-platform -p tn-shell -p tn-tui -- --skip scripts_are_runnable_and_say_what_they_need` завершилась успешно; протокольные тесты `tn-tui` — 77/77, тесты `tn-shell` — 365 passed, 1 ignored. `cargo clippy -q -p tn-core -p tn-fs -p tn-platform -p tn-shell -p tn-tui --all-targets` завершился с кодом 0 (с предупреждениями); `git diff --check` чистый.
- Не запускался один известный тест `scripts_are_runnable_and_say_what_they_need`: `audit-io.sh` в исходном состоянии не имеет бита исполнения; метаданные скрипта не менялись.
- Не проверялись GUI-сборка/GUI-тесты и платформенные ветви `#[cfg(windows)]` / `#[cfg(target_os = "macos")]`; для них нужна отдельная среда. Поэтому статус «исправлено» означает исправление исходного дефекта и прохождение указанного набора тестов, но не полный platform acceptance.

---

## 6. Второй проход (перепроверка вердиктов по коду)

> Этот раздел дописывается по ходу второго чтения. Каждая запись — либо **подтверждённый остаток**, либо **снятый кандидат** с ссылкой на точку в коде, где видно, почему дефекта нет. Тесты и Clippy в этом проходе не запускались: в рабочей среде нет `cargo`/`rustc` (exit 127), вердикты — только по коду.

### 6.1. Снятые кандидаты (дефекта нет)

- **`dialog.rs` `rows[index]` без проверки.** `set_date` берёт индекс через `self.rows.iter().position(...)` по тому же `self.rows` и сразу после этого индексирует его же (`crates/tn-core/src/dialog.rs:1499`). Между `position` и индексацией нет ни мутации, ни вызова наружу, поэтому `None` уже обработан `else`-веткой; паники нет. Единственное `rows[...]` в файле — эта строка.
- **`svg_size` ловит `stroke-width`.** `attr_px` отбрасывает вхождение, перед которым стоит не пробельный байт (`crates/tn-fs/src/image.rs`, проверка `at > 0 && !bytes[at - 1].is_ascii_whitespace()`), затем требует `=` после имени. `stroke-width=` не проходит по первому условию. CORE-025 в этой части подтверждён как исправленный.
- **`keys.rs` `.expect`.** Единственный `expect` — `chord()` в `default_bindings` (`crates/tn-core/src/keys.rs:473`), разбор **статичной** таблицы привязок; подписан `#[allow(clippy::expect_used)]` и назван исключением в `docs/INVARIANTS.md` (I26). Это не дефект, а разрешённое исключение.
- **`ops.rs` `unreachable!()`.** Строка 4351 лежит внутри `#[cfg(test)] mod tests {` (открывается на `ops.rs:3254`). I26 прямо разрешает `unwrap`/`panic` тестам. Продакшен-кода это не касается.
- **Полоса поиска `F4` и «лишние» клавиши (`f8`/`f11`).** `F4` пропускает `f2|f5|f8|f10|f11|alt-z` (`crates/tn-ui/src/windows/editor.rs:361`), `F3` — `f5|f8|f10|f11|alt-z` (`crates/tn-ui/src/windows/viewer.rs:225`). Разница — только `f2`, и она осмысленна: в просмотре сохранять нечего. Не дефект.
- **Клик/протяжка при включённом переносе в `F3`.** `viewer_pointer_click` и `viewer_select_all` отказывают с `wrap-on` (`crates/tn-shell/src/viewer.rs:1999`), `viewer_toggle_cursor` разрешает только **выключение** каретки при переносе (`:1944`). Заявленный CORE-016 закрыт по всем трём дверям; клик при переносе честно возвращает ошибку, а не ставит каретку «не туда».

### 6.2. Подтверждённые остатки (мелкие, открыты)

- **`match_positions`: колонка считается по `to_lowercase`, а не по исходной строке.** `crates/tn-core/src/textwin.rs:37-60`: `haystack = line.to_lowercase()`, и `col = haystack[..byte].chars().count()`. На знаках, которые меняют длину при смене регистра (`İ` → `i` + U+0307, `ẞ`), байтовое смещение в нижнем регистре не совпадает с исходной строкой, и подсветка/каретка переезжает на знак. Паники нет (это закрыто `get`), но колонка — верна не всегда. Затрагивает `edit.rs:807`, `viewer.rs:632/1167`, `editor.rs:262`.

### 6.3. Поведение, закреплённое тестами (не дефект, но должно быть названо)

- **Межтомовый перенос и перенос с заменой не удаляют источник.** `crates/tn-fs/src/ops.rs:1405-1417` после успешной копии **всегда** уходит в `Partial` с текстом «копия создана: …; источник не удалён: безопасное завершение копирующего переноса недоступно». Это осознанно: проверка и `unlink` не атомарны, и удалять единственную версию нельзя. Закреплено тестами `cross_device_directory_move_keeps_source_and_reports_the_copy` (`ops.rs:4138`) и `overwrite_move_keeps_the_source_and_reports_the_replaced_destination` (`:4160`), названо в `docs/FS-SAFETY.md:381`. Следствие для человека: перенос на другой том **всегда** оставляет обе копии и требует ручного удаления источника — это надо писать в отчёте явнее, чем сейчас.

### 6.4. Mass rename: регистр понимается по машине, а не по тому назначения

- **Где:** `tn-fs::massrename::plan` → `plan_for(..., NameRules::Current, ...)` (`crates/tn-fs/src/massrename.rs:173`), `ignores_case(NameRules::Current) = cfg!(windows)` (`:351-366`).
- **В чём расхождение:** `plan_for` документирован как «регистр берётся у **места назначения**» и назван исправлением `FM-55, №9`. Но `plan` (единственная дверь, которой пользуется оболочка — `crates/tn-shell/src/menus.rs:564` и `:577`) подставляет `NameRules::Current`, то есть **платформу процесса**, а не том каталога. На Linux, смонтированном `vfat`/`exfat`/`ntfs3`/`cifs`, том регистронезависим, а план считает `README.txt` и `Readme.txt` разными именами (и наоборот — на Windows в каталоге с `CaseSensitiveDir`). Для панели, которая показывает такой том, превью расходится с тем, что скажет `rename` на диске.
- **Почему это осталось:** параметр `rules` в `plan_for` есть, но дверь, которая знает каталог (`menus.rs::refresh_mass_rename`/`apply_mass_rename`), зовёт `plan` без правил; `NameRules` для тома нигде не определяется — в `tn-fs` нет чтения флага регистра тома (`/proc`/mount options/`GetVolumeInformation`).
- **Тесты не покрывают:** `massrename.rs:715-771` гоняют `Unix`/`Windows` явно, то есть механика проверена, а выбор правил по тому — нет.
- **Вердикт:** дефект остаётся (тонкий: срабатывает только на несовпадении платформы и ФС), и это единственная из старых «мелочей», которую нельзя закрыть чтением кода — нужно решение, откуда брать регистр тома.

### 6.5. I24: синхронный I/O на потоке интерфейса (что осталось после CORE-024)

`docs/INVARIANTS.md` (I24) обещает: «в главном потоке ни одного файлового вызова по данным пользователя; исключение — собственный `keys.conf`». По коду после CORE-024 остаются читающие двери, которые зовутся прямо из обработчика:

- **`load_selection_file`** — `std::fs::read_to_string` в потоке интерфейса (`crates/tn-shell/src/compare.rs:412`). Пишется файл при этом через очередь (`jobs::ReportWork::WriteFile`), то есть запись асинхронна, а чтение — нет. Симметрия нарушена в одну сторону.
- **`trash_restore`** — `tn_fs::trashcan::restore(...)` синхронно (`crates/tn-shell/src/tools.rs:781-791`), при том что само удаление в корзину идёт очередью. Восстановление из корзины на сетевом/медленном томе блокирует кадр.
- **`editor` open/encoding set** — `tn_fs::read_text_file` / `read_text_file_as` (`editor.rs:650`, `:1500`, `:1647`). Здесь ограничение своё: файл ≤ `EDIT_LIMIT` (2 MiB), и открытие обязано быть синхронным, чтобы отдать `Done`/ошибку в одном ответе протокола. Но это ровно тот случай, который I24 не оговаривает: для `edit open` на медленном сетевом файле кадр стоит всё время чтения.

Строки проверены: в `tools.rs:781` — именно `trashcan::restore`, не очередь. Это не регрессия CORE-024, а его **неполнота**: исправлены две двери из четырёх.

### 6.6. Состояние после второго прохода

- **Реально закрыто и подтверждено кодом:** CORE-001…CORE-023 (места исправлений на месте: `utf16_has_no_lone_surrogates(bytes, little_endian)` — `textfile.rs:576-609`; `report.canceled` в `run_copy`/`run_copy_confirmed` и ранний выход по `report.canceled` — `ops.rs:867/954`, выход из циклов — `ops.rs:891` и `:977`; отказ закрытия вкладки до записи истории — `lib.rs:331-335`; `!entry.is_parent()` в `enqueue_all_sizes` — `layout.rs:370`; `resume_editor_intent` после `SaveEditorAs` — `dialogs.rs:426+`; `mixed` сбрасывается — `editor.rs:1574-1578`; `space/+/−/*//` и регистр — `editor.rs:2124-2152`; `wrap-on` на всех дверях каретки — `viewer.rs:1944/1972/1999`; `query_edit` живёт до успеха — `dialogs.rs:418-424`; регистр тега в HTML — `tag_name` отдаёт имя как есть (`html.rs:68-74`), а сравнивают его в нижнем регистре вызывающие (`normalized_name`, `html.rs:22-30`, и `is_block`, `:78`); `type` по `SortKey::Type` — `panes.rs:43/146`; приоритет `dialog` над `editor` в `type` — `input.rs:64-68`).
- **Открыто по коду (мелкое, перечислено выше):** 6.2 `match_positions` (колонка на `İ`/`ẞ`), 6.4 регистр тома в mass rename, 6.5 три синхронные читающие двери (`load_selection_file`, `trash_restore`, открытие/смена кодировки в `F4`).
- **Не дефект, но требует явного текста в отчёте:** 6.3 межтомовый перенос оставляет источник (осознанно, закреплено тестами) — сейчас это видно только в строке `summary`, и человек читает «ошибка», хотя данные целы в двух местах.

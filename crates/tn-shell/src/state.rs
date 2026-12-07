//! Состояние машиной: одна строка JSON — контракт протокола (`docs/HEADLESS.md` §3).
//! Порядок ключей — часть контракта: протокольные тесты и агенты ищут подстроки вида `"viewer":{"path":`,
//! поэтому каждый блок собирается своей функцией, а склейка идёт в исходном порядке.

use serde_json::{Value, json};

use super::*;

impl Shell {
    /// Состояние целиком — контракт протокола (`docs/HEADLESS.md` §3).
    /// Собирается `serde_json`, а не `format!`: поле названо рядом со значением, строки экранирует
    /// библиотека, и перестановка двух чисел не проходит молча (позиционная склейка
    /// `format!` ошибку порядка компилятору не показывает).
    pub fn state_json(&self) -> String {
        use serde_json::json;

        // Системный буфер отдельным блоком: `clipboard` — это файловые операции,
        // и смешивать их в одном JSON значило бы обещать не то.

        // Очередь задач: агент видит и «сколько открыто», и «где сейчас» —
        // одно число `jobs` в статусе недостаточно, чтобы отменить нужное.

        // Кэш превью — отдельным блоком, а не внутри `viewer`: он живёт дольше
        // окна, и `F3`, `Esc`, `state` должны видеть те же числа.
        let preview = self.preview_cache.stats();

        let state = json!({
            "active": self.active.id(),
            "left": pane_json(
                self.left.active(),
                &self.left,
                self.active == Side::Left,
                self.branch[0],
                &self.branch_failed[0],
                self.scan_failed[0].as_deref(),
                self.free_space(Side::Left),
                self.search_panel[0].as_ref(),
            ),
            "right": pane_json(
                self.right.active(),
                &self.right,
                self.active == Side::Right,
                self.branch[1],
                &self.branch_failed[1],
                self.scan_failed[1].as_deref(),
                self.free_space(Side::Right),
                self.search_panel[1].as_ref(),
            ),
            "dialog": self.dialog_state_json(),
            "menu": self.menu_state_json(),
            // Меню окон `F3`/`F4`: раскрытый раздел (`shown` — раскрывашка в окне, `item` — курсор).
            "window_menu": self.window_menu_state_json(),
            "palette": self.palette_state_json(),
            "keys": self.keys_state_json(),
            "clipboard": self.clipboard_json(),
            "system": self.system_json(),
            "thumbs": self.thumbs_json(),
            "quick": self.quick_json(),
            "last_op": self.last_op_json(),
            "jobs": self.jobs_json(),
            // Что прервалось в прошлый раз: `null`, когда разбирать нечего.
            "recovery": self.recovery_json(),
            // Одинаковые файлы: `null`, пока отчёта нет. Отчёт — данные, а не действие:
            // группы, пропуски с причинами и цена чтения числом.
            "dupes": self.dupes_json(),
            "snapshot": self.dirsnapshot_json(),
            // Куда уйдёт клавиша без приставки: `viewer`, `editor` или `null`.
            // Поле читают агент и тесты: `key @viewer …` не должен быть догадкой.
            "text": json!({
                "focus": self.text_focus().map(|kind| kind.id()),
                // Ширина окна, которому сейчас идёт клавиша; без фокуса — умолчание модели.
                // Без неё `view`/`frame` нечем считать перенос.
                "cols": self
                    .text_focus()
                    .map(|kind| self.text_cols(kind))
                    .unwrap_or(DEFAULT_TEXT_COLS),
                "wrap": self.text_wrap,
                // бумага окон `F3`/`F4` и режим чтения — состояние модели, а не окна.
                "paper": self.text_paper.id(),
                "reading_mode": self.reading_mode,
            }),
            "viewer": self.viewer_state_json(),
            "editor": self.editor_state_json(),
            "search": self.search_state_json(),
            // Пределы чтения и проверки — числами: на вопрос «почему не открылось/не
            // проверилось» агент отвечает данными, а не догадкой. Текст —
            // одно число на показ и правку (`tn_fs::TEXT_LIMIT`).
            "limits": json!({
                "text": VIEW_LIMIT,
                "check": CHECK_LIMIT,
                "check_now": CHECK_NOW_LIMIT,
                "search": tn_fs::search::LIMIT,
                "search_content": tn_fs::search::CONTENT_LIMIT,
            }),
            "theme": self.theme_json(),
            "keys_config": self.keys_path.display().to_string(),
            "keys_note": self.keys_note,
            "layout": {
                "stacked": self.layout.stacked,
                "hide_inactive": self.layout.hide_inactive,
                "equal": self.layout.equal,
                // Доля левой панели — то же число, что тянет мышь.
                "split": self.layout.split,
            },
            // Настройка передачи, а не факт: с ней уйдут задачи, поставленные после переключения.
            "transfer": { "verify": self.verify.id() },
            "sync": self.sync_dirs,
            "watching": self.watching,
            "excludes": self.exclude_list,
            "branch_selected": self.branch_selected,
            "favorites": self.favorites.len(),
            "command_line": {
                "text": self.command_line,
                "history": self.command_history.len(),
                "output": self.command_output,
            },
            "preview": {
                "hits": preview.hits,
                "misses": preview.misses,
                "entries": preview.entries,
            },
            "stats": {
                "scans": self.stats.scans,
                "navigations": self.stats.navigations,
                "entries": self.stats.entries_seen,
                "errors": self.stats.errors,
                "stale": self.stats.stale,
            },
        });
        state.to_string()
    }

    /// Блок `dialog` контракта `state`.
    fn dialog_state_json(&self) -> Value {
        match self.dialogs.last() {
            Some(slot) => {
                let dialog = &slot.dialog;
                json!({
                "kind": dialog_kind_id(dialog.kind),
                "modal": dialog.is_modal(),
                "focused": slot.focused,
                "title": dialog.title,
                "prompt": dialog.prompt,
                "text": dialog.text,
                // Выделение в поле — байтами `[начало, конец]`: переименование открывается с
                // выделенной основой, а `Shift+F6` прыгает «основа ↔ всё имя».
                "selection": dialog.selection(),
                // Поля формы (у массового переименования) — чтобы протокол видел
                // правило целиком, а не только активное поле.
                "fields": dialog.pick_items(),
                "field": dialog.active_field(),
                "choices": dialog.choices.iter().map(|choice| choice.id()).collect::<Vec<_>>(),
                "selected": dialog.selected_choice().map(|choice| choice.id()),
                // Карточка свойств: таблица `свойство / значение` целиком, курсор
                // строк и признак «есть что применить». Пусто у остальных окон.
                "rows": dialog
                    .rows()
                    .iter()
                    .map(|row| json!({
                        "id": row.id,
                        "label": row.label,
                        "letter": row.letter.map(|letter| letter.to_string()),
                        "kind": row.value.kind(),
                        "value": match &row.value {
                            tn_core::dialog::RowValue::Check { value, .. } => json!(value.id()),
                            tn_core::dialog::RowValue::Date { text, .. } => json!(text),
                            tn_core::dialog::RowValue::Text(text) => json!(text),
                        },
                        // Правится и галочка, и дата: у первой нажатие, у второй набор.
                        "editable": row.is_check() || row.is_date(),
                        "group": row.group.id(),
                        "touched": row.touched(),
                    }))
                    .collect::<Vec<_>>(),
                "row": dialog.row_cursor(),
                "dirty": dialog.dirty(),
                "policy": matches!(dialog.kind, tn_core::dialog::DialogKind::Transfer { .. })
                    .then(|| dialog.transfer_policy_id()),
                "verify": matches!(dialog.kind, tn_core::dialog::DialogKind::Transfer { .. })
                    .then(|| dialog.transfer_verify_id()),
                "compare_mode": matches!(dialog.kind, tn_core::dialog::DialogKind::Transfer { .. })
                    .then(|| dialog.transfer_compare_mode_id()),
                // Список сравнения: строки с отметками целиком; пусто у остальных.
                "compare": dialog
                    .compare_lines()
                    .iter()
                    .map(|line| json!({
                        "id": line.id,
                        "text": line.text,
                        "checked": line.checked,
                        "selectable": line.selectable,
                    }))
                    .collect::<Vec<_>>(),
                // Сколько объектов в окне: галочка «разное» имеет смысл только
                // когда их больше одного (`UI.md` §5).
                "objects": match &slot.pending {
                    PendingAction::Properties { targets, .. } => targets.len(),
                    _ => 0,
                },
                "context": dialog.context,
                "id": slot.id,
                "owner": match slot.owner {
                    DialogOwner::Main => "main",
                    DialogOwner::Window(tn_core::winmenu::WindowKind::Editor) => "editor",
                    DialogOwner::Window(tn_core::winmenu::WindowKind::Viewer) => "viewer",
                },
                "count": self.dialogs.len(),
                })
            },
            None => Value::Null,
        }
    }

    /// Блок `menu` контракта `state`.
    fn window_menu_state_json(&self) -> Value {
        use tn_core::winmenu::WindowKind;
        let one = |kind: WindowKind| {
            json!({
                "section": self.window_menu_section(kind),
                "shown": self.window_menu_is_open(kind),
                "item": self.window_menu_item(kind),
            })
        };
        json!({ "editor": one(WindowKind::Editor), "viewer": one(WindowKind::Viewer) })
    }

    fn menu_state_json(&self) -> Value {
        match self.menu {
            Some(state) => json!({
                "section": state.section,
                "section_id": menu::SECTIONS
                    .get(state.section)
                    .map(|section| section.id)
                    .unwrap_or(""),
                "item": state.item,
                "context": state.context,
                "target": self.menu_target(),
            }),
            None => Value::Null,
        }
    }

    /// Блок `palette` контракта `state`.
    fn palette_state_json(&self) -> Value {
        match &self.palette {
            Some(palette) => json!({
                "query": palette.query,
                "matches": self.palette_matches().len(),
            }),
            None => Value::Null,
        }
    }

    /// Блок `keys` контракта `state`.
    /// Выбор темы: текущий id кита, его список и что случилось с файлом.
    fn theme_json(&self) -> Value {
        json!({
            "current": self.theme_id,
            "options": self.theme_options
                .iter()
                .map(|(id, title)| json!({"id": id, "title": title}))
                .collect::<Vec<_>>(),
            "note": self.theme_note,
            "path": self.theme_path.display().to_string(),
        })
    }

    fn keys_state_json(&self) -> Value {
        match &self.keys {
            Some(screen) => {
                let rows = self.keys_rows();
                json!({
                    "selected": screen.selected,
                    "command": rows.get(screen.selected).map(|row| row.command.id()).unwrap_or("-"),
                    "label": rows
                        .get(screen.selected)
                        .and_then(|row| row.chord)
                        .map(|chord| chord.label())
                        .unwrap_or_default(),
                    "capturing": screen.capturing,
                    "filter": screen.query,
                    "rows": rows.len(),
                    "message": screen.message,
                })
            }
            None => Value::Null,
        }
    }

    /// Блок `quick` контракта `state`.
    fn quick_json(&self) -> Value {
        match (&self.quick.view, &self.quick.error) {
            (Some(view), _) => json!({
                "on": true,
                "path": view.path.display().to_string(),
                "kind": view.kind,
                "note": view.note,
                "lines": view.lines,
            }),
            (None, Some(error)) => json!({
                "on": self.quick.on,
                "path": requested_path_json(&self.quick.requested),
                "kind": "error",
                "note": error,
                "lines": Vec::<String>::new(),
            }),
            (None, None) => json!({
                "on": self.quick.on,
                "path": requested_path_json(&self.quick.requested),
                "kind": Value::Null,
                "note": "",
                "lines": Vec::<String>::new(),
            }),
        }
    }

    /// Блок `thumbs` контракта `state`.
    fn thumbs_json(&self) -> Value {
        json!({
            "mode": self.pane(self.active).view().id(),
            "left": self.pane(Side::Left).view().id(),
            "right": self.pane(Side::Right).view().id(),
            "cached": self.thumbs.len(),
            "pending": self.thumbs_pending.len(),
            "failed": self.thumbs_failed.len(),
            "labels": self
                .thumbs_labels_limited(8)
                .iter()
                .map(|(path, label)| json!({"path": path, "label": label}))
                .collect::<Vec<_>>(),
            "errors": self
                .thumbs_failures_limited(8)
                .iter()
                .map(|(path, why)| json!({"path": path, "error": why}))
                .collect::<Vec<_>>(),
        })
    }

    /// Блок `system` контракта `state`.
    fn system_json(&self) -> Value {
        json!({
            "clipboard": self.last_clipboard,
            "terminal": self.terminal_program,
        })
    }

    /// Блок `clipboard` контракта `state`.
    fn clipboard_json(&self) -> Value {
        match &self.clipboard {
            Some(clip) => json!({
                "mode": if clip.cut { "cut" } else { "copy" },
                "count": clip.paths.len(),
            }),
            None => Value::Null,
        }
    }

    /// Блок `last_op` контракта `state`.
    fn last_op_json(&self) -> Value {
        match &self.last_op {
            Some(last) => json!({
                "kind": last.kind,
                "files": last.report.files,
                "dirs": last.report.dirs,
                "bytes": last.report.bytes,
                "skipped": last.report.skipped.len(),
                "pending": match &last.report.pending {
                    Some(pending) => Value::String(pending.destination.display().to_string()),
                    None => Value::Null,
                },
                // Итог одним словом и оговорка (например, «полнота ряда не подтверждена»):
                // считает их движок, а не каждая дверь по-своему.
                "state": super::props::state_word(last.report.state()),
                "possibly_changed": last.report.possibly_changed.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                "summary": last.report.summary(),
                "note": match last.report.notes.first() {
                    Some(note) => Value::String(note.clone()),
                    None => Value::Null,
                },
                // Проверка копии: сколько не сошлось и что именно — по одному полю на
                // строку, чтобы агент отвечал данными, а не «наверное, скопировалось».
                "verify_failed": last
                    .report
                    .verify_failed
                    .iter()
                    .map(|failed| {
                        json!({
                            "path": failed.path.display().to_string(),
                            "what": failed.what.id(),
                            "text": failed.what.text(),
                        })
                    })
                    .collect::<Vec<Value>>(),
            }),
            None => Value::Null,
        }
    }

    /// Блок `dupes`: группы одинаковых файлов и причины пропусков.
    /// Блок `snapshot`: имена сохранённых снимков, где они лежат, что снято
    /// последним и что показало последнее сравнение. Числа и имена — без догадок.
    fn dirsnapshot_json(&self) -> Value {
        // Неполный список честно помечен, а не выдан за полный с меньшим count.
        let (names, names_error) = match self.dirsnapshot_names() {
            Ok(names) => (names, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let last = self.dirsnapshot_last_taken().map(|done| {
            json!({
                "name": done.name,
                "root": done.root.display().to_string(),
                "saved": done.saved,
                "files": done.made.as_ref().map(|snapshot| {
                    snapshot.entries.iter().filter(|entry| entry.is_file).count()
                }),
                "bytes": done.made.as_ref().map(tn_fs::dirsnapshot::snapshot_bytes),
                "truncated": done.made.as_ref().is_some_and(|snapshot| snapshot.truncated),
                "incomplete": done.made.as_ref().is_some_and(|snapshot| snapshot.incomplete),
                "error": done.error,
            })
        });
        let diff = self.dirsnapshot_report().map(|(name, report)| {
            json!({
                "name": name,
                "added": report.added.len(),
                "removed": report.removed.len(),
                "modified": report.modified.len(),
                "failed": report.failed.len(),
                "changes": report.changes(),
                "notes": report.notes,
                "summary": report.summary(),
            })
        });
        json!({
            "dir": self.dirsnapshot_dir_text(),
            "count": names.len(),
            "names": names,
            "names_error": names_error,
            "last": last,
            "diff": diff,
        })
    }

    fn dupes_json(&self) -> Value {
        let Some(report) = self.dupes.as_ref() else {
            return Value::Null;
        };
        json!({
            "state": super::props::state_word(report.state()),
            "summary": report.summary(),
            "limited": report.limited,
            "canceled": report.canceled,
            "read_files": report.read_files,
            "read_bytes": report.read_bytes,
            "unique": report.unique,
            "groups": report
                .groups
                .iter()
                .map(|group| {
                    json!({
                        "size": group.size,
                        "sha256": group.sha256,
                        "empty": group.empty,
                        "copies": group.copies(),
                        "files": group
                            .members
                            .iter()
                            .map(|member| {
                                json!({
                                    "path": member.path.display().to_string(),
                                    "same_link": member.same_link,
                                })
                            })
                            .collect::<Vec<Value>>(),
                    })
                })
                .collect::<Vec<Value>>(),
            // Причины словами: «пропущен: менялся» — это не «уникальный».
            "skipped": report
                .skipped
                .iter()
                .map(|skip| {
                    json!({
                        "path": skip.path.display().to_string(),
                        "why": skip.why.id(),
                        "text": skip.why.text(),
                        "detail": skip.detail,
                    })
                })
                .collect::<Vec<Value>>(),
        })
    }

    /// Блок `current_job` контракта `state`.
    fn current_job_json(&self) -> Value {
        match self.jobs.current() {
            Some(job) => json!({
                "id": job.id,
                "kind": job.kind,
                "moving": job.moving,
                "files_done": job.files_done,
                "files_total": job.files_total,
                "bytes_done": job.bytes_done,
                "bytes_total": job.bytes_total,
                "current_file": job.current_file,
                "file_done": job.file_done,
                "file_total": job.file_total,
                "detail": job.detail,
                "trash": job.trash,
            }),
            None => Value::Null,
        }
    }

    /// Блок `jobs` контракта `state`.
    fn jobs_json(&self) -> Value {
        // Открытые задачи списком: по нему агент выбирает, что отменять.
        let open_ids: Vec<u64> = self.jobs.open_ids().to_vec();
        json!({
            "open": self.open_jobs(),
            "queued": self.jobs.queued(),
            "done": self.jobs.finished_count(),
            "paused": self.jobs.paused(),
            "open_ids": open_ids,
            "current": self.current_job_json(),
        })
    }

    /// Общая часть блоков `viewer` и `editor` — из одного снимка шапки (`F4-19`).
    ///
    /// Набор полей у обоих окон **один**: агент не должен различать окна по форме ответа,
    /// различие видно только в значениях (`mode: "text"` у правки, `dirty: false` у просмотра
    /// и так далее). Считает это одна функция, поэтому поля не могут разъехаться.
    fn text_common_json(&self, kind: tn_core::winmenu::WindowKind) -> Option<Value> {
        let header = self.text_header(kind)?;
        Some(json!({
            // У справки пути нет: в `path` — её название, в `builtin` — кто это.
            "path": header.name,
            "builtin": header.builtin,
            "lines": header.lines,
            // Все строки файла — только если он прочитан целиком; у усечённого
            // половина не выдаётся за целое (`null`, `F4-16`).
            "lines_total": header.lines_total,
            "bytes": header.bytes,
            "scroll": self.text_scroll(kind),
            // Координаты в `state` — с нуля, как `row`/`col` в `selection`: у снимка
            // место считается с единицы, потому что его читает человек.
            "row": header.row.saturating_sub(1),
            "col": header.col,
            "dirty": header.dirty,
            "encoding": header.encoding,
            // `true` — кодировку выбрал определитель, а не человек.
            "encoding_auto": header.encoding_auto,
            // Метка стиля или `mixed`, когда в файле и CRLF, и LF (`F4-17`).
            "line_ending": header.line_ending,
            "mixed": header.line_ending == "mixed",
            // Вид показа: `auto`, `text`, `binary`, `hex`, `image`, `html`.
            "mode": header.mode,
            "markup": header.markup,
            "raw": header.raw,
            "binary": header.binary,
            "truncated": header.truncated,
            "read_only": header.read_only,
            "external_change": header.external_change,
            "zoom": header.zoom,
            "wrap": header.wrap,
            // Показ невидимых символов: `·`, `→`, `¶` (`F4-19`).
            "specials": header.specials,
            // Сдвиг и ширина — числами: `view right 10` двигает строки, и протокол
            // обязан видеть то же окно, что человек.
            "hscroll": self.text_hscroll(kind),
            "cols": self.text_cols(kind),
            "query": self.text_query(kind),
            // Поиск: совпадения — вхождения (`F4-13`), `0` и `null` — «не искали» или «не нашли».
            "matches": header.matches,
            "current": header.current,
            "hit": header.hit,
            // Каретка: у просмотра она включается `F6` и может быть выключена (`null`),
            // у правки есть всегда. Форма одна на два окна — как у `selection`.
            "cursor": match kind {
                tn_core::winmenu::WindowKind::Viewer => self
                    .viewer_cursor()
                    .map(|(row, col)| json!({"row": row, "col": col})),
                tn_core::winmenu::WindowKind::Editor => header
                    .col
                    .map(|col| json!({"row": header.row.saturating_sub(1), "col": col})),
            },
            // Выделение: две точки и число знаков — один формат у обоих окон (`F3-13`).
            "selection": header.selection.map(|selection| json!({
                "start": [selection.start.0, selection.start.1],
                "end": [selection.end.0, selection.end.1],
                "chars": selection.chars,
                "lines": selection.lines,
                "words": selection.words,
            })),
            "image": header.image,
            // Слово под выделением: мягкая подсветка вхождений и счётчик в футере.
            // `null` — выделен не один знак или выделено не слово: подсвечивать нечего.
            "word": self.text_word_json(kind),
            // Риски на треке полосы: строки совпадений поиска и строка ошибки проверки.
            // Считает модель — окно только красит, своей арифметики строк у него нет.
            "track": self.text_track_json(kind),
            // Тянем выделение мышью: окно по этому флагу решает, ждать ли движения за краем.
            "dragging": self.text_dragging(),
        }))
    }

    /// Блок `word` контракта `state`: слово под выделением, его вхождения и подпись футера.
    fn text_word_json(&self, kind: tn_core::winmenu::WindowKind) -> Value {
        let word = match kind {
            tn_core::winmenu::WindowKind::Viewer => self.viewer_word(),
            tn_core::winmenu::WindowKind::Editor => self.editor_word(),
        };
        let Some((word, matches)) = word else {
            return Value::Null;
        };
        json!({
            "text": word,
            "count": matches.len(),
            "label": tn_core::textwin::word_label(&word, matches.len()),
            "matches": matches
                .iter()
                .map(|(row, col)| json!([row, col]))
                .collect::<Vec<_>>(),
        })
    }

    /// Блок `track` контракта `state`: строки с нуля для рисок на полосе прокрутки.
    fn text_track_json(&self, kind: tn_core::winmenu::WindowKind) -> Value {
        match kind {
            tn_core::winmenu::WindowKind::Viewer => json!({
                "matches": self.viewer_track_lines(),
                "error": Value::Null,
            }),
            tn_core::winmenu::WindowKind::Editor => json!({
                "matches": self.editor_track_lines(),
                "error": self.editor.as_ref().and_then(|editor| editor.error_line()),
            }),
        }
    }

    /// Прокрутка окна: своя у каждого, но спрашивается одним именем.
    fn text_scroll(&self, kind: tn_core::winmenu::WindowKind) -> usize {
        match kind {
            tn_core::winmenu::WindowKind::Viewer => self
                .viewer
                .as_ref()
                .map(|viewer| viewer.scroll())
                .unwrap_or(0),
            tn_core::winmenu::WindowKind::Editor => self
                .editor
                .as_ref()
                .map(|editor| editor.scroll())
                .unwrap_or(0),
        }
    }

    /// Сдвиг окна по горизонтали: у правки он ограничен кареткой (`effective_hscroll`), иначе
    /// человек правил бы текст, которого не видит.
    fn text_hscroll(&self, kind: tn_core::winmenu::WindowKind) -> usize {
        match kind {
            tn_core::winmenu::WindowKind::Viewer => self
                .viewer
                .as_ref()
                .map(|viewer| viewer.hscroll())
                .unwrap_or(0),
            tn_core::winmenu::WindowKind::Editor => self
                .editor
                .as_ref()
                .map(|editor| editor.effective_hscroll())
                .unwrap_or(0),
        }
    }

    /// Запрос поиска окна: у каждого свой, но поле в `state` одно.
    fn text_query(&self, kind: tn_core::winmenu::WindowKind) -> String {
        match kind {
            tn_core::winmenu::WindowKind::Viewer => self
                .viewer
                .as_ref()
                .map(|viewer| viewer.query().to_string())
                .unwrap_or_default(),
            tn_core::winmenu::WindowKind::Editor => self
                .editor
                .as_ref()
                .map(|editor| editor.query().to_string())
                .unwrap_or_default(),
        }
    }

    /// Блок `viewer` контракта `state`: общий набор полей плюс своё у просмотра.
    fn viewer_state_json(&self) -> Value {
        let Some(mut common) = self.text_common_json(tn_core::winmenu::WindowKind::Viewer) else {
            return Value::Null;
        };
        let Some(viewer) = self.viewer.as_ref() else {
            return Value::Null;
        };
        let Some(map) = common.as_object_mut() else {
            return common;
        };
        // Дальше — только то, что есть у просмотра: цвета лога, разметка, дочитывание
        // хвоста, статистика документа и оглавление.
        map.insert("ansi".to_string(), json!(viewer.ansi()));
        map.insert("has_ansi".to_string(), json!(viewer.has_ansi()));
        // Дочитывание хвоста — режим модели, а не окна (I16).
        map.insert("follow".to_string(), json!(self.viewer_follow));
        map.insert(
            "stats".to_string(),
            json!({
                "lines": viewer.stats().lines,
                "words": viewer.stats().words,
                "chars": viewer.stats().chars,
                "label": viewer.stats().label(),
            }),
        );
        map.insert("headings".to_string(), json!(viewer.headings().len()));
        // Оглавление колонкой флаг живёт в модели, строки — те же заголовки,
        // что у списка `Ctrl+J`. Ширину колонки считает окно по сетке, здесь её нет.
        map.insert(
            "outline_column".to_string(),
            json!(self.viewer_outline_column),
        );
        map.insert(
            "outline".to_string(),
            json!(
                self.viewer_outline_rows()
                    .into_iter()
                    .map(|(line, level, text)| json!({"line": line, "level": level, "title": text}))
                    .collect::<Vec<_>>()
            ),
        );
        // По чему искали: `shown` — по показанному тексту (разметка маркеров не показывает),
        // `source` — по исходнику (`F3-23`). Без этого поля `no-match` выглядит ошибкой модели.
        map.insert("search_in".to_string(), json!(viewer.search_in()));
        common
    }

    /// Блок `editor` контракта `state`: общий набор полей плюс своё у правки.
    fn editor_state_json(&self) -> Value {
        let Some(mut common) = self.text_common_json(tn_core::winmenu::WindowKind::Editor) else {
            return Value::Null;
        };
        let Some(editor) = self.editor.as_ref() else {
            return Value::Null;
        };
        let check = match editor.check() {
            tn_core::check::CheckStatus::Unsupported => Value::Null,
            tn_core::check::CheckStatus::Valid(kind) => {
                json!({"kind": kind.id(), "status": "valid"})
            }
            // «Проверяю…» и «файл велик» — это не «ошибок нет»: агент
            // должен видеть разницу, иначе он поверит молчанию футера.
            tn_core::check::CheckStatus::Checking(kind) => {
                json!({"kind": kind.id(), "status": "checking"})
            }
            tn_core::check::CheckStatus::TooLarge(kind) => json!({
                "kind": kind.id(),
                "status": "too-large",
                "limit": CHECK_LIMIT,
            }),
            tn_core::check::CheckStatus::Invalid { kind, error } => json!({
                "kind": kind.id(),
                "status": "invalid",
                "line": error.line,
                "column": error.column,
                "message": error.message,
            }),
        };
        // Палитра — те же данные, что видит окно: цвет и число вхождений.
        let colors: Vec<Value> = editor
            .colors
            .iter()
            .map(|color| json!({"hex": color.hex, "count": color.count()}))
            .collect();
        let toolbar: Vec<Value> = self
            .editor_toolbar()
            .into_iter()
            .map(|item| {
                json!({
                    "id": item.id,
                    "group": item.group,
                    "title": item.title,
                    "enabled": item.enabled,
                    "checked": item.checked,
                    "stub": item.stub,
                    "tooltip": item.tooltip,
                })
            })
            .collect();
        if let Some(map) = common.as_object_mut() {
            map.insert("check".to_string(), check);
            map.insert("colors".to_string(), json!(colors));
            map.insert("toolbar".to_string(), json!(toolbar));
            // Режим окна замены: `on` — первое поле окна это выражение.
            // Живёт рядом с прочим, что видит окно, и переживает вызовы, как и оно.
            map.insert(
                "replace_regex".to_string(),
                json!(self.editor_replace_regex_text()),
            );
        }
        common
    }

    /// Блок `search` контракта `state`.
    fn search_state_json(&self) -> Value {
        // Сохранённые запросы: сколько и как зовут — чтобы агент не угадывал имена
        // по файлу, а видел то же, что человек в списке.
        let saved = json!({
            "count": self.saved_queries.len(),
            "names": self.saved_queries.iter().map(|query| query.name.clone()).collect::<Vec<_>>(),
            "path": self.queries_path.display().to_string(),
            "note": self.queries_note,
        });
        // Строка о том, что случилось: ошибка файла запросов главнее события списка — её человек
        // ещё не видел.
        let note = self
            .queries_note
            .clone()
            .or_else(|| self.search.note.clone());
        match &self.search.report {
            Some(report) => json!({
                "running": self.search.job.is_some(),
                "root": self.search.root.display().to_string(),
                "mask": self.search.mask,
                "content": self.search.content,
                "regex": self.search.regex,
                "subdirs": self.search.subdirs,
                "hits": report.hits.len(),
                "scanned": report.scanned,
                "truncated": report.truncated,
                "budget_exhausted": report.budget_exhausted,
                "directories_omitted": report.directories_omitted,
                "cancelled": report.cancelled,
                "failed": report.failed_count(),
                "failed_details_omitted": report.failed_omitted,
                // Битое выражение: поиск не выполнялся, и пустой список — не «ничего нет».
                "pattern_error": report.pattern_error,
                "saved": saved,
                "note": note,
            }),
            None => json!({
                "running": self.search.job.is_some(),
                "root": self.search.root.display().to_string(),
                "mask": self.search.mask,
                "content": self.search.content,
                "regex": self.search.regex,
                "subdirs": self.search.subdirs,
                "hits": 0,
                "scanned": 0,
                "truncated": false,
                "cancelled": false,
                "failed": 0,
                "saved": saved,
                "note": note,
            }),
        }
    }
}

/// Блок одной панели контракта `state`.
fn pane_json(
    pane: &Pane,
    tabs: &TabbedPane,
    active: bool,
    branch: bool,
    branch_failed: &[(PathBuf, String)],
    scan_failed: Option<&str>,
    free: Option<u64>,
    virtual_panel: Option<&SearchPanel>,
) -> Value {
    let stats = pane.stats();
    json!({
        "path": pane.location().display().to_string(),
        "cursor": pane.cursor(),
        "scroll": pane.scroll(),
        "rows": pane.rows().len(),
        // «Показано N из M» для плашки фильтра `shown` — строки без `..`,
        // `total` — сколько записей в каталоге всего. Разница и есть работа фильтра.
        "shown": stats.shown,
        "total": stats.total,
        "filter": pane.filter(),
        "sort": pane.sort().key.id(),
        "ascending": pane.sort().ascending,
        "hidden": pane.show_hidden(),
        "branch": branch,
        // Каталоги, которые не прочитались при обходе ветки. `0` — ветка
        // прочитана целиком; список — в подсказке, здесь только счёт.
        "branch_failed": branch_failed.len(),
        // Почему список этой панели неполон: чтение упало после первой партии.
        // `null` — каталог прочитан до конца. Строка — та же, что в подсказке.
        "scan_partial": scan_failed,
        "view": pane.view().id(),
        "tree_mode": pane.tree_mode(),
        "tree": {
            "enabled": pane.tree_mode(),
            "root": pane.directory_tree().root().display().to_string(),
            "current": pane.directory_tree().current().display().to_string(),
            "selected": pane.directory_tree().selected().display().to_string(),
            "rows": pane.directory_tree().visible_rows().iter().map(|row| json!({
                "path": row.path.display().to_string(),
                "depth": row.depth,
                "expanded": row.expanded,
                "expandable": row.expandable,
                "current": row.current,
                "selected": row.selected,
            })).collect::<Vec<_>>(),
        },
        "marked_only": pane.marked_only(),
        "summary": stats.summary,
        // Свободное место тома панели, в байтах; `null` — «не знаю»
        // (нет прав, нет утилиты, том не определён). Ноль сюда не
        // попадает: его читают как «места нет».
        "free": free,
        "tabs": {
            "count": tabs.count(),
            "active": tabs.active_index(),
            "locked": tabs.active_lock() == 1,
            "partial": tabs.active_lock() == 2,
        },
        // Панель показывает список поиска: `null` — обычный каталог. В блоке лежат
        // пути строк, а не только подписи: по подписи `sub/a.txt` агент не нашёл бы файл.
        "virtual": match virtual_panel {
            Some(panel) => json!({
                "kind": "search",
                "root": panel.query.root.display().to_string(),
                "mask": panel.query.mask,
                "content": panel.query.content,
                "subdirs": panel.query.subdirs,
                "hits": panel.report.hits.len(),
                "truncated": panel.report.truncated,
                "budget_exhausted": panel.report.budget_exhausted,
                "directories_omitted": panel.report.directories_omitted,
                "cancelled": panel.report.cancelled,
                "failed": panel.report.failed_count(),
                "failed_details_omitted": panel.report.failed_omitted,
                // Список сейчас пересчитывается: строки ещё старые, но это не «обновилось».
                "updating": panel.job.is_some(),
                "rows": pane.rows().iter().map(|entry| json!({
                    "path": entry.path().display().to_string(),
                    "display": entry.display(),
                })).collect::<Vec<_>>(),
            }),
            None => Value::Null,
        },
        "history": {"length": pane.history().len(), "index": pane.history_index()},
        "marks": {"count": stats.marked_count, "bytes": stats.marked_bytes},
        "active": active,
    })
}

/// Запрошенный путь: строкой или `null` — один вид в двух блоках.
fn requested_path_json(requested: &Option<std::path::PathBuf>) -> Value {
    match requested {
        Some(path) => Value::String(path.display().to_string()),
        None => Value::Null,
    }
}

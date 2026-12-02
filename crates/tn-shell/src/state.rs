//! Состояние машиной: одна строка JSON — контракт протокола (`docs/HEADLESS.md` §3).
//! Порядок ключей — часть контракта: `smoke.sh` и агенты ищут подстроки вида `"viewer":{"path":`,
//! поэтому каждый блок собирается своей функцией, а склейка идёт в исходном порядке.

use serde_json::{Value, json};

use super::*;

impl Shell {
    /// Состояние целиком — контракт протокола (`docs/HEADLESS.md` §3).
    /// Собирается `serde_json`, а не `format!`: поле названо рядом со значением, строки экранирует
    /// библиотека, и перестановка двух чисел не проходит молча (раньше был `format!` на сто
    /// позиционных аргументов, и ошибка в порядке была невидима компилятору).
    pub fn state_json(&self) -> String {
        use serde_json::json;

        // Системный буфер отдельным блоком: `clipboard` — это файловые операции,
        // и смешивать их в одном JSON значило бы обещать не то.

        // Очередь задач: агент видит и «сколько открыто», и «где сейчас» —
        // одно число `jobs` в статусе недостаточно, чтобы отменить нужное.

        // Журнал отмены: агент видит, сколько шагов помнит сессия и что вернёт
        // следующий `undo` — иначе `Ctrl+Z` был бы игрой в угадайку.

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
                self.free_space(Side::Left),
            ),
            "right": pane_json(
                self.right.active(),
                &self.right,
                self.active == Side::Right,
                self.branch[1],
                &self.branch_failed[1],
                self.free_space(Side::Right),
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
            "undo": self.undo_json(),
            "jobs": self.jobs_json(),
            "viewer": self.viewer_state_json(),
            "editor": self.editor_state_json(),
            "search": self.search_state_json(),
            // Пределы чтения и проверки — числами: на вопрос «почему не открылось/не
            // проверилось» агент отвечает данными, а не догадкой (`FM-46`). Текст —
            // одно число на показ и правку (`tn_fs::TEXT_LIMIT`).
            "limits": json!({
                "text": VIEW_LIMIT,
                "check": CHECK_LIMIT,
                "check_now": CHECK_NOW_LIMIT,
                "search": tn_fs::search::LIMIT,
                "search_content": tn_fs::search::CONTENT_LIMIT,
            }),
            "keys_config": self.keys_path.display().to_string(),
            "keys_note": self.keys_note,
            "layout": {
                "stacked": self.layout.stacked,
                "hide_inactive": self.layout.hide_inactive,
                "equal": self.layout.equal,
            },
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
        match &self.dialog {
            Some(dialog) => json!({
                "kind": dialog_kind_id(dialog.kind),
                "title": dialog.title,
                "prompt": dialog.prompt,
                "text": dialog.text,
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
                // Сколько объектов в окне: галочка «разное» имеет смысл только
                // когда их больше одного (`UI.md` §5).
                "objects": self.properties_targets.len(),
                "context": dialog.context,
            }),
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
                .thumbs_labels()
                .iter()
                .take(8)
                .map(|(path, label)| json!({"path": path, "label": label}))
                .collect::<Vec<_>>(),
            "errors": self
                .thumbs_failures()
                .iter()
                .take(8)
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
            }),
            None => Value::Null,
        }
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

    /// Блок `undo` контракта `state`.
    fn undo_json(&self) -> Value {
        json!({
            "steps": self.undo_log.len(),
            "next": match self.undo_next() {
                Some((kind, count, complete)) => json!({
                    "kind": kind,
                    "items": count,
                    "complete": complete,
                }),
                None => Value::Null,
            },
            "gap": self.undo_gap,
        })
    }

    /// Блок `viewer` контракта `state`.
    fn viewer_state_json(&self) -> Value {
        match &self.viewer {
            Some(viewer) => json!({
                // У справки пути нет: в `path` — её название, в `builtin` — кто это.
                "path": viewer.label(),
                "builtin": viewer.builtin().map(|sheet| sheet.id()),
                "lines": viewer.line_count(),
                "scroll": viewer.scroll(),
                // Каретка (`F6`) и выделение — из модели, одним форматом с правкой:
                // `{start, end, chars, lines, words}` или `null`.
                "cursor": viewer.cursor().map(|(row, col)| json!({"row": row, "col": col})),
                "selection": self
                    .text_selection(tn_core::winmenu::WindowKind::Viewer)
                    .map(selection_json),
                "bytes": viewer.bytes(),
                "binary": viewer.binary(),
                "truncated": viewer.truncated(),
                "encoding": viewer.encoding().label(),
                // Кодировку выбрал человек (`view encoding`, меню «Кодировка»), а не автоопределитель.
                "encoding_auto": self.viewer_encoding.is_none(),
                // Вид показа: `auto` (текст, hex или картинка — как определила модель) или `text`,
                // `binary`, `hex`, `image`, `html` («Вид → 1…5», `view mode`).
                "mode": viewer.mode().id(),
                "line_ending": viewer.line_ending().label(),
                "query": viewer.query(),
                "matches": viewer.matches(),
                "current": viewer.current_match(),
                "hit": viewer.hit(),
                "ansi": viewer.ansi(),
                "has_ansi": viewer.has_ansi(),
                "markup": viewer.has_markup(),
                "raw": viewer.raw(),
                "external_change": viewer.external_change,
                "image": viewer.image_info().map(|info| info.label()),
                "zoom": self.text_zoom,
                "wrap": self.text_wrap,
                // Дочитывание хвоста — режим модели, а не окна (I16).
                "follow": self.viewer_follow,
                // Статистика документа и оглавление: считаются при открытии.
                "stats": {
                    "lines": viewer.stats().lines,
                    "words": viewer.stats().words,
                    "chars": viewer.stats().chars,
                    "label": viewer.stats().label(),
                },
                "headings": viewer.headings().len(),
            }),
            None => Value::Null,
        }
    }

    /// Блок `editor` контракта `state`.
    fn editor_state_json(&self) -> Value {
        match &self.editor {
            Some(editor) => {
                let (row, col) = editor.cursor();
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
                json!({
                    "path": editor.path().display().to_string(),
                    "lines": editor.buffer().line_count(),
                    "scroll": editor.scroll(),
                    "row": row,
                    "col": col,
                    "dirty": editor.is_dirty(),
                    "encoding": editor.encoding().label(),
                    // `true` — кодировку выбрал определитель, а не человек: одно поле
                    // с `state.viewer.encoding_auto`, чтобы агент не гадал по метке.
                    "encoding_auto": editor.encoding_auto(),
                    "line_ending": editor.line_ending().label(),
                    "truncated": editor.truncated(),
                    "check": check,
                    "external_change": editor.external_change,
                    "read_only": editor.readonly,
                    // Выделение: две точки и числа знаков, строк и слов — тот же
                    // формат, что у просмотра. `null` — не выделено ничего; именно
                    // по нему `Ctrl+C` отвечает `nothing-selected`.
                    "selection": self
                        .text_selection(tn_core::winmenu::WindowKind::Editor)
                        .map(selection_json),
                    "colors": colors,
                    "zoom": self.text_zoom,
                    "wrap": self.text_wrap,
                    "query": editor.query(),
                    // Поиск правки: совпадения — вхождения (`F4-13`), как у замены.
                    // `0` и `null` — «искали, не нашлось» или «не искали».
                    "matches": editor.matches(),
                    "current": editor.current_match(),
                    "hit": editor.hit(),
                })
            }
            None => Value::Null,
        }
    }

    /// Блок `search` контракта `state`.
    fn search_state_json(&self) -> Value {
        match &self.search.report {
            Some(report) => json!({
                "running": self.search.job.is_some(),
                "root": self.search.root.display().to_string(),
                "mask": self.search.mask,
                "content": self.search.content,
                "subdirs": self.search.subdirs,
                "hits": report.hits.len(),
                "scanned": report.scanned,
                "truncated": report.truncated,
                "cancelled": report.cancelled,
                "failed": report.failed.len(),
            }),
            None => json!({
                "running": self.search.job.is_some(),
                "root": self.search.root.display().to_string(),
                "mask": self.search.mask,
                "content": self.search.content,
                "subdirs": self.search.subdirs,
                "hits": 0,
                "scanned": 0,
                "truncated": false,
                "cancelled": false,
                "failed": 0,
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
    free: Option<u64>,
) -> Value {
    json!({
        "path": pane.location().display().to_string(),
        "cursor": pane.cursor(),
        "scroll": pane.scroll(),
        "rows": pane.rows().len(),
        "filter": pane.filter(),
        "sort": pane.sort().key.id(),
        "ascending": pane.sort().ascending,
        "hidden": pane.show_hidden(),
        "branch": branch,
        // Каталоги, которые не прочитались при обходе ветки. `0` — ветка
        // прочитана целиком; список — в подсказке, здесь только счёт.
        "branch_failed": branch_failed.len(),
        "view": pane.view().id(),
        "marked_only": pane.marked_only(),
        "summary": pane.summary(),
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
        "history": {"length": pane.history().len(), "index": pane.history_index()},
        "marks": {"count": pane.marked_count(), "bytes": pane.marked_bytes()},
        "active": active,
    })
}

/// Запрошенный путь: строкой или `null` — один вид в двух блоках.
/// Выделение окна текста для `state`: один формат у просмотра и правки.
fn selection_json(selection: tn_core::textwin::TextSelection) -> Value {
    json!({
        "start": [selection.start.0, selection.start.1],
        "end": [selection.end.0, selection.end.1],
        "chars": selection.chars,
        "lines": selection.lines,
        "words": selection.words,
    })
}

fn requested_path_json(requested: &Option<std::path::PathBuf>) -> Value {
    match requested {
        Some(path) => Value::String(path.display().to_string()),
        None => Value::Null,
    }
}

//! Операции, очередь, поиск — семья дверей протокола (`docs/HEADLESS.md` §3).
//!
//! `copy`, `move`, `delete`, `mkdir`, `touch`, `rename`, `paste`, `clipboard`,
//! `parts`, `clean-parts`, `recovery`, `search`, `terminal`, `job`, `pause`, `resume`, `wait`.
//! Поведение здесь не живёт — только разбор строки и вызов двери модели.

use super::*;

/// Двери семьи «Операции, очередь, поиск».
pub(super) fn handle(
    shell: &mut Shell,
    mut out: &mut impl Write,
    command: &str,
    rest: &str,
) -> Option<Control> {
    match command {
        "copy" | "move" => {
            let policy = match conflict_policy(rest) {
                Ok(policy) => policy,
                Err(message) => {
                    let _ = writeln!(out, "error: {message}");
                    let _ = out.flush();
                    return Some(Control::Continue);
                }
            };
            let outcome = if command == "copy" {
                shell.copy_selection(policy)
            } else {
                shell.move_selection(policy)
            };
            report(&mut out, outcome);
        }
        "delete" => {
            let mode = match rest {
                "" | "trash" => DeleteMode::Trash,
                "permanent" => DeleteMode::Permanent,
                other => {
                    let _ = writeln!(out, "error: unknown-delete-mode: {other}");
                    let _ = out.flush();
                    return Some(Control::Continue);
                }
            };
            report(&mut out, shell.delete_selection(mode));
        }
        // Внутренний буфер файловых операций (`copy`/`cut`/`clear`) и
        // системный буфер (`Инструменты`, десять пунктов TC) — разные двери.
        "clipboard" => match rest {
            "copy" => report(&mut out, shell.clipboard_set(false)),
            "cut" => report(&mut out, shell.clipboard_set(true)),
            "clear" => report(&mut out, shell.clipboard_clear()),
            "names" => report(&mut out, shell.dispatch(Command::ClipboardNames)),
            "names-paths" => report(&mut out, shell.dispatch(Command::ClipboardNamesPaths)),
            "names-unc" => report(&mut out, shell.dispatch(Command::ClipboardNamesUnc)),
            "source-path" => report(&mut out, shell.dispatch(Command::ClipboardSourcePath)),
            "target-path" => report(&mut out, shell.dispatch(Command::ClipboardTargetPath)),
            _ => {
                let _ = writeln!(
                    out,
                    "error: usage: clipboard copy|cut|clear|names|names-paths|names-unc|source-path|target-path"
                );
            }
        },
        // «Все колонки»: имя (или путь), размер, дата через табуляцию.
        "terminal" => report(&mut out, shell.open_terminal_here()),
        // Быстрый просмотр `Ctrl+Q`: включить, выключить, дождаться, показать.
        "paste" => {
            let policy = match conflict_policy(rest) {
                Ok(policy) => policy,
                Err(message) => {
                    let _ = writeln!(out, "error: {message}");
                    let _ = out.flush();
                    return Some(Control::Continue);
                }
            };
            report(&mut out, shell.paste(policy));
        }
        // Поиск файлов `Alt+F7`: форма, запуск по маске, отмена и закрытие.
        // `state` показывает `search{hits,scanned,truncated,cancelled,running,saved,note}`.
        // Сюда же две двери карточек: попадания панелью (`FM-69`) и сохранённые условия
        // (`FM-65`) — у них один вход `SearchQuery`, значит и одна семья дверей.
        "search" => {
            let (sub, arg) = match rest.split_once(' ') {
                Some((sub, arg)) => (sub, arg.trim()),
                None => (rest, ""),
            };
            let outcome = match sub {
                // Без аргумента — форма: маска, содержимое, «с подкаталогами».
                "" => shell.search_open(),
                "cancel" => shell.search_cancel(),
                "close" => shell.search_close(),
                "content" => shell.search_start("", arg, true),
                // `search content-regex <шаблон>` — то же, но выражением (`FM-67`).
                "content-regex" => shell.search_content_regex(arg),
                // `search regex [on|off|toggle]` — режим шаблона; без аргумента печатает текущий.
                "regex" => {
                    if arg.is_empty() {
                        let _ = writeln!(out, "regex: {}", shell.search_regex_text());
                        let _ = out.flush();
                        return Some(Control::Continue);
                    }
                    shell.search_regex(arg)
                }
                "shallow" => shell.search_start(arg, "", false),
                // `search panel` — попадания панелью; `search panel off` — снять список.
                "panel" => match arg {
                    "" | "on" => shell.search_to_panel(),
                    "off" => shell.search_panel_off_now(),
                    other => {
                        // Точку печатает цикл: один ответ — одна строка `.`.
                        let _ = writeln!(out, "error: search-panel-unknown: {other}");
                        let _ = out.flush();
                        return Some(Control::Continue);
                    }
                },
                // `search save <имя>` — сохранить условия текущего поиска; дубль имени спросит.
                "save" => shell.search_save_query_named(arg),
                // `search saved` — список: строки и выбор уходят в `state.dialog`.
                "saved" => shell.search_queries(),
                // `search run <имя>` — тот же путь, что `Alt+F7`.
                "run" => shell.saved_query_run_name(arg),
                // `search drop <имя>` — удалить запрос (не файлы).
                "drop" => shell.saved_query_delete_name(arg),
                // `search rename <старое> -> <новое>`.
                "rename" => match arg.split_once("->") {
                    Some((old, new)) => shell.saved_query_rename_name(old.trim(), new.trim()),
                    None => {
                        let _ = writeln!(
                            out,
                            "error: rename-needs-arrow: search rename <старое> -> <новое>"
                        );
                        let _ = out.flush();
                        return Some(Control::Continue);
                    }
                },
                // `search <маска>`: обход от текущего каталога активной панели.
                _ => shell.search_start(rest, "", true),
            };
            report(&mut out, outcome);
        }
        "mkdir" => report(&mut out, shell.create_dir_here(rest)),
        "touch" => report(&mut out, shell.create_file_here(rest)),
        "rename" => report(&mut out, shell.rename_cursor(rest)),
        // Опция «проверить копию после записи» (`FM-60`): `off` (по умолчанию), `size`, `crc32`,
        // `sha256`. Она в `state.transfer.verify` и относится к задачам, поставленным после неё.
        "verify" => {
            if rest.is_empty() {
                let _ = writeln!(out, "verify: {}", shell.verify_mode().id());
            } else {
                report(&mut out, shell.set_verify(rest));
            }
        }
        "parts" => {
            let mut any = false;
            for (side, label) in [(tn_shell::Side::Left, "left"), (tn_shell::Side::Right, "right")] {
                for path in shell.leftover_parts(side) {
                    any = true;
                    let _ = writeln!(out, "{label}\t{}", path.display());
                }
            }
            if !any {
                let _ = writeln!(out, "parts: none");
            }
        }
        "clean-parts" => report(&mut out, shell.clean_parts()),
        // Корзина (`FM-77`): список доступен, возврат временно отказывает с причиной.
        "trash-list" => match shell.trash_items() {
            Ok(items) if items.is_empty() => {
                let _ = writeln!(out, "trash: none");
            }
            Ok(items) => {
                for item in items {
                    // Пустое поле вместо нуля: «размер неизвестен» — не «ноль байт».
                    let size = item
                        .size
                        .map(|size| size.to_string())
                        .or_else(|| item.entries.map(|entries| format!("{entries} записей")))
                        .unwrap_or_default();
                    let _ = writeln!(
                        out,
                        "trash\t{}\t{}\t{size}",
                        item.original.display(),
                        item.deleted_at
                    );
                }
            }
            Err(error) => {
                let _ = writeln!(out, "error: {}", error.wire());
            }
        },
        "trash-restore" => {
            let targets: Vec<std::path::PathBuf> = rest
                .split_whitespace()
                .map(std::path::PathBuf::from)
                .collect();
            if targets.is_empty() {
                let _ = writeln!(out, "error: nothing-selected");
            } else {
                match shell.trash_restore(&targets) {
                    Ok(report) => {
                        for path in &report.restored {
                            let _ = writeln!(out, "restored\t{}", path.display());
                        }
                        for failed in &report.failed {
                            let _ = writeln!(
                                out,
                                "failed\t{}\t{}\t{}",
                                failed.path.display(),
                                failed.problem.id(),
                                failed.problem.text()
                            );
                        }
                        for path in &report.left {
                            let _ = writeln!(out, "left\t{}", path.display());
                        }
                        let _ = writeln!(out, "state: {}", tn_shell::props::state_word(report.state()));
                    }
                    Err(error) => {
                        let _ = writeln!(out, "error: {}", error.wire());
                    }
                }
            }
        },
        // Снимок каталога (`FM-71`): снять, сравнить, посмотреть. Съёмка и сравнение —
        // задачи очереди (обход дерева не в потоке окна), список и удаление — сразу.
        "snapshot" => {
            let (sub, arg) = match rest.split_once(' ') {
                Some((sub, arg)) => (sub, arg.trim()),
                None => (rest, ""),
            };
            match sub {
                "" | "list" => {
                    let _ = writeln!(out, "{}", shell.dirsnapshot_list());
                    let _ = writeln!(out, "каталог: {}", shell.dirsnapshot_dir_text());
                }
                // `snapshot take [имя]` — снять каталог активной панели.
                "take" => report(&mut out, shell.dirsnapshot_take(arg)),
                // `snapshot overwrite <имя>` — перезаписать названный (явное действие).
                "overwrite" => report(&mut out, shell.dirsnapshot_overwrite(arg)),
                // `snapshot compare [имя] [content]` — сравнить с сохранённым.
                "compare" => {
                    let mut words = arg.split_whitespace();
                    let name = words.next().unwrap_or("").to_string();
                    let verify = words.any(|word| word == "content" || word == "содержимое");
                    // Пустое имя — «последний снимок этого каталога», если он один.
                    report(&mut out, shell.dirsnapshot_compare(&name, verify))
                }
                // `snapshot at <каталог> <имя>` — снять названный каталог (для агента).
                "at" => match arg.split_once(' ') {
                    Some((root, name)) => report(
                        &mut out,
                        shell.dirsnapshot_take_at(std::path::Path::new(root), name),
                    ),
                    None => {
                        let _ = writeln!(out, "error: usage: snapshot at <каталог> <имя>");
                    }
                },
                // `snapshot compare-at <каталог> <имя>` — сравнить названный каталог.
                "compare-at" => match arg.split_once(' ') {
                    Some((root, name)) => report(
                        &mut out,
                        shell.dirsnapshot_compare_at(std::path::Path::new(root), name, false),
                    ),
                    None => {
                        let _ = writeln!(out, "error: usage: snapshot compare-at <каталог> <имя>");
                    }
                },
                // `snapshot show` — текст последнего отчёта сравнения.
                "show" => match shell.dirsnapshot_report() {
                    Some((name, diff)) => {
                        let _ = writeln!(out, "снимок: {name}");
                        for line in diff.lines() {
                            let _ = writeln!(out, "{line}");
                        }
                    }
                    None => {
                        let _ = writeln!(out, "snapshot: none");
                    }
                },
                "close" => report(&mut out, shell.dirsnapshot_report_close()),
                // `snapshot delete <имя>` — файл снимка, не данные человека.
                "delete" | "drop" => report(&mut out, shell.dirsnapshot_delete(arg)),
                other => {
                    let _ = writeln!(out, "error: unknown-snapshot: {other}");
                }
            }
        }
        // Одинаковые файлы (`FM-61`): поиск — задача в очереди, отчёт — в `state.dupes`.
        "dupes" => match rest.split_whitespace().next().unwrap_or("") {
            "" | "start" => report(
                &mut out,
                shell.find_duplicates(tn_shell::dupes::Confirm::Hash),
            ),
            "bytes" => report(&mut out, shell.find_duplicates(tn_shell::dupes::Confirm::Bytes)),
            // Текст отчёта строками: его читают глазами, как `recovery` и `history-list`.
            "show" => match shell.duplicate_report() {
                Some(report) => {
                    for line in report.lines() {
                        let _ = writeln!(out, "{line}");
                    }
                }
                None => {
                    let _ = writeln!(out, "dupes: none");
                }
            },
            other => {
                let _ = writeln!(out, "error: unknown-dupes: {other}");
            }
        },
        // Удаление из отчёта — только в корзину и только по названным путям: «удалить все дубли»
        // одной командой здесь нет намеренно (`FM-61`).
        "dupes-remove" => {
            let targets: Vec<std::path::PathBuf> = rest
                .split_whitespace()
                .map(std::path::PathBuf::from)
                .collect();
            report(&mut out, shell.remove_duplicates(&targets));
        }
        // История операций (`FM-82`): чтение журнала, ни одной команды, меняющей диск.
        "history-list" => {
            for line in shell.history_text().lines() {
                let _ = writeln!(out, "{line}");
            }
        }
        // Восстановление после аварии (`FM-62`): отчёт и явные действия. Отчёт печатается
        // строками, как `parts`: он читается глазами, а не разбирается как итог операции.
        "recovery" => match rest {
            "" | "check" => {
                for line in shell.recovery_text().lines() {
                    let _ = writeln!(out, "{line}");
                }
            }
            "clean" => report(&mut out, shell.recovery_clean()),
            "restore" => report(&mut out, shell.recovery_restore()),
            other if other == "dismiss" || other.starts_with("dismiss ") => {
                let mut args = other.split_whitespace().skip(1);
                let id = args.next().and_then(|s| s.parse::<u64>().ok());
                let pid = args.next().and_then(|s| s.parse::<u32>().ok());
                let at = args.next().and_then(|s| s.parse::<u64>().ok());
                if let (Some(id), Some(pid), Some(at), None) = (id, pid, at, args.next()) {
                    report(&mut out, shell.recovery_dismiss(id, pid, at));
                } else {
                    let _ = writeln!(out, "error: recovery-dismiss-usage: recovery dismiss <id> <pid> <at>");
                }
            }
            other => {
                let _ = writeln!(out, "error: unknown-recovery: {other}");
            }
        },
        "wait" => {
            // Ждём очередь задач: последняя завершённая работа и есть ответ.
            report(&mut out, shell.wait_jobs(std::time::Duration::from_secs(30)));
        }
        "job" => {
            let mut parts = rest.split_whitespace();
            let action = parts.next().unwrap_or("");
            if action != "cancel" {
                let _ = writeln!(out, "error: usage: job cancel <номер>");
            } else {
                match parts.next().and_then(|id| id.parse::<u64>().ok()) {
                    Some(id) => report(&mut out, shell.cancel_job(id)),
                    None => {
                        let _ = writeln!(out, "error: usage: job cancel <номер>");
                    }
                }
            }
        }
        "pause" => report(&mut out, shell.pause_jobs()),
        "resume" => report(&mut out, shell.resume_jobs()),
        // Заявленные в HEADLESS.md, но ещё не реализованные команды отвечают
        // адресно: агент различает «пока нет» и «опечатка».
        _ => return None,
    }
    Some(Control::Continue)
}

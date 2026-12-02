//! Операции, очередь, поиск — семья дверей протокола (`docs/HEADLESS.md` §3).
//!
//! `copy`, `move`, `delete`, `mkdir`, `touch`, `rename`, `undo`, `paste`, `clipboard`,
//! `parts`, `clean-parts`, `search`, `terminal`, `job`, `pause`, `resume`, `wait`.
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
                    let _ = writeln!(out, ".");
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
                    let _ = writeln!(out, ".");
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
        "undo" => report(&mut out, shell.undo()),
        "paste" => {
            let policy = match conflict_policy(rest) {
                Ok(policy) => policy,
                Err(message) => {
                    let _ = writeln!(out, "error: {message}");
                    let _ = writeln!(out, ".");
                    let _ = out.flush();
                    return Some(Control::Continue);
                }
            };
            report(&mut out, shell.paste(policy));
        }
        // Поиск файлов `Alt+F7`: форма, запуск по маске, отмена и закрытие.
        // `state` показывает `search{hits,scanned,truncated,cancelled,running}`.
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
                "shallow" => shell.search_start(arg, "", false),
                // `search <маска>`: обход от текущего каталога активной панели.
                _ => shell.search_start(rest, "", true),
            };
            report(&mut out, outcome);
        }
        "mkdir" => report(&mut out, shell.create_dir_here(rest)),
        "touch" => report(&mut out, shell.create_file_here(rest)),
        "rename" => report(&mut out, shell.rename_cursor(rest)),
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

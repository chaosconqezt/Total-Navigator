//! Панели, навигация и вид — семья дверей протокола (`docs/HEADLESS.md` §3).
//!
//! `cd`, `panel`, `cursor`, отметки, сортировка, фильтр, вкладки, диски, история,
//! колонки: то, что меняет панель, а не открывает окно. Поведение здесь не живёт —
//! только разбор строки и вызов двери модели.

use super::*;

/// Двери семьи «Панели, навигация и вид».
pub(super) fn handle(
    shell: &mut Shell,
    mut out: &mut impl Write,
    command: &str,
    rest: &str,
) -> Option<Control> {
    match command {
        "cd" => {
            let mut parts = rest.split_whitespace();
            let path = parts.next().unwrap_or("");
            let side = match parts.next() {
                Some(id) => Side::from_id(id),
                None => None,
            };
            let side = side.unwrap_or_else(|| shell.active());
            if path.is_empty() {
                let _ = writeln!(out, "error: usage: cd <path> [left|right]");
            } else {
                report(&mut out, shell.navigate(side, &PathBuf::from(path)));
            }
        }
        "panel" => match Side::from_id(rest) {
            Some(side) => report(&mut out, shell.dispatch_switch(side)),
            None => {
                let _ = writeln!(out, "error: usage: panel left|right");
            }
        },
        "sort" => {
            let mut parts = rest.split_whitespace();
            let name = parts.next().unwrap_or("");
            let key = match name {
                "name" => Some(SortKey::Name),
                "ext" => Some(SortKey::Extension),
                "size" => Some(SortKey::Size),
                "mtime" => Some(SortKey::Modified),
                "ctime" => Some(SortKey::Created),
                "none" => Some(SortKey::Unsorted),
                _ => None,
            };
            match key {
                Some(key) => {
                    let ascending = match parts.next() {
                        None | Some("asc") => true,
                        Some("desc") => false,
                        Some(other) => {
                            let _ = writeln!(out, "error: unknown-direction: {other}");
                            let _ = writeln!(out, ".");
                            let _ = out.flush();
                            return Some(Control::Continue);
                        }
                    };
                    report(&mut out, shell.set_sort(key, ascending));
                }
                None => {
                    let _ = writeln!(
                        out,
                        "error: usage: sort name|ext|type|size|mtime|ctime|none [asc|desc]"
                    );
                }
            }
        }
        "filter" => report(&mut out, shell.set_filter(rest)),
        "unfilter" => report(&mut out, shell.set_filter("")),
        "hidden" => match rest {
            "on" => report(&mut out, shell.set_hidden(true)),
            "off" => report(&mut out, shell.set_hidden(false)),
            _ => {
                let _ = writeln!(out, "error: usage: hidden on|off");
            }
        },
        "refresh" => report(&mut out, shell.dispatch(Command::Refresh)),
        "columns" => match rest {
            "save" => report(&mut out, shell.dispatch(Command::ColumnsSave)),
            "save-ansi" => report(&mut out, shell.dispatch(Command::ColumnsSaveAnsi)),
            "copy" => report(&mut out, shell.dispatch(Command::ColumnsCopy)),
            "copy-paths" => report(&mut out, shell.dispatch(Command::ColumnsCopyPaths)),
            "copy-unc" => report(&mut out, shell.dispatch(Command::ColumnsCopyUnc)),
            _ => {
                let _ = writeln!(
                    out,
                    "error: usage: columns save|save-ansi|copy|copy-paths|copy-unc"
                );
            }
        },
        // Терминал открывает система: pty не делаем.
        "cursor" => match rest.parse::<usize>() {
            Ok(row) => report(&mut out, shell.set_cursor_row(row)),
            Err(_) => {
                let _ = writeln!(out, "error: usage: cursor <row>");
            }
        },
        "tab" => match rest {
            "new" => report(&mut out, shell.dispatch(Command::NewTab)),
            "close" => report(&mut out, shell.dispatch(Command::CloseTab)),
            "reopen" => report(&mut out, shell.dispatch(Command::ReopenTab)),
            "next" => report(&mut out, shell.dispatch(Command::NextTab)),
            "prev" => report(&mut out, shell.dispatch(Command::PrevTab)),
            _ => {
                let _ = writeln!(out, "error: usage: tab new|close|reopen|next|prev");
            }
        },
        // Диски: список для перехода (`Alt+F1`/`Alt+F2` — та же дверь).
        "drives" => match rest {
            "" => {
                // Пути и подписи — те же, что в меню `Alt+F1`: считает `tn-shell`.
                for (index, label) in shell.drive_labels().iter().enumerate() {
                    let _ = writeln!(out, "{}\t{label}", index + 1);
                }
            }
            "left" => report(&mut out, shell.dispatch(Command::DrivesLeft)),
            "right" => report(&mut out, shell.dispatch(Command::DrivesRight)),
            _ => {
                let _ = writeln!(out, "error: usage: drives [left|right]");
            }
        },
        "history" => match rest {
            "back" => report(&mut out, shell.dispatch(Command::HistoryBack)),
            "forward" => report(&mut out, shell.dispatch(Command::HistoryForward)),
            // Список меню `Alt+↓`: строки от свежего к старому, с номерами
            // для цифрового выбора; `* ` — каталог, в котором стоим.
            "" | "all" => {
                let all = rest == "all";
                for (index, item) in shell.history_items(all).iter().enumerate() {
                    let _ = writeln!(out, "{}\t{item}", index + 1);
                }
            }
            _ => {
                let _ = writeln!(out, "error: usage: history [all|back|forward]");
            }
        },
        "mark" | "unmark" => {
            let marked = command == "mark";
            match rest {
                "" => {
                    let _ = writeln!(out, "error: usage: {command} <row|mask|all>");
                }
                "all" | "none" => report(
                    &mut out,
                    if command == "mark" {
                        shell.dispatch(Command::MarkAll)
                    } else {
                        shell.dispatch(Command::ClearMarks)
                    },
                ),
                text => {
                    // число — строка на экране, остальное — маска имени
                    match text.parse::<usize>() {
                        Ok(row) => report(&mut out, shell.mark_row(row, marked)),
                        Err(_) => report(
                            &mut out,
                            if marked {
                                shell.mark_mask(text)
                            } else {
                                shell.unmark_mask(text)
                            },
                        ),
                    }
                }
            }
        }
        "invert" => report(&mut out, shell.dispatch(Command::InvertMarks)),
        // HEX-палитра редактора: список цветов и замена всех вхождений.
        _ => return None,
    }
    Some(Control::Continue)
}

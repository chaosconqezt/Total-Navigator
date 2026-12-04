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
                "type" => Some(SortKey::Type),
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
        // Вкладки: слова через пробел, потому что у перестановки два числа (`FM-51`, п. 8).
        "tab" => {
            let mut parts = rest.split_whitespace();
            let action = parts.next().unwrap_or("");
            match action {
                "new" => report(&mut out, shell.dispatch(Command::NewTab)),
                "close" => report(&mut out, shell.dispatch(Command::CloseTab)),
                "reopen" => report(&mut out, shell.dispatch(Command::ReopenTab)),
                "next" => report(&mut out, shell.dispatch(Command::NextTab)),
                "prev" => report(&mut out, shell.dispatch(Command::PrevTab)),
                // Клик по вкладке: номер с нуля, как у `cursor`.
                "select" => match parts.next().map(|text| text.parse::<usize>()) {
                    Some(Ok(index)) => report(&mut out, shell.tab_select(shell.active(), index)),
                    _ => {
                        let _ = writeln!(out, "error: usage: tab select <n>");
                    }
                },
                // Перетаскивание вкладки: `from` на место `to`, оба с нуля.
                "move" => {
                    let from = parts.next().and_then(|text| text.parse::<usize>().ok());
                    let to = parts.next().and_then(|text| text.parse::<usize>().ok());
                    match (from, to) {
                        (Some(from), Some(to)) => {
                            report(&mut out, shell.tab_move(shell.active(), from, to))
                        }
                        _ => {
                            let _ = writeln!(out, "error: usage: tab move <from> <to>");
                        }
                    }
                }
                _ => {
                    let _ = writeln!(
                        out,
                        "error: usage: tab new|close|reopen|next|prev|select <n>|move <from> <to>"
                    );
                }
            }
        }
        // Заголовок колонки в шапке панели: клик сортирует, повторный переворачивает
        // (`FM-51`, п. 1). Отличие от `sort`: тот ставит направление явно, этот — как мышь.
        "sort-column" => {
            let mut parts = rest.split_whitespace();
            let key = match parts.next() {
                Some("name") => Some(SortKey::Name),
                Some("ext") => Some(SortKey::Extension),
                Some("type") => Some(SortKey::Type),
                Some("size") => Some(SortKey::Size),
                Some("mtime") => Some(SortKey::Modified),
                Some("ctime") => Some(SortKey::Created),
                _ => None,
            };
            let side = match parts.next() {
                Some(id) => Side::from_id(id),
                None => Some(shell.active()),
            };
            match (key, side) {
                (Some(key), Some(side)) => report(&mut out, shell.sort_column(side, key)),
                _ => {
                    let _ = writeln!(
                        out,
                        "error: usage: sort-column name|ext|type|size|mtime|ctime [left|right]"
                    );
                }
            }
        }
        // Раскладка панелей: граница, «поровну», друг под друга (`FM-51`, п. 3).
        "panels" => {
            let mut parts = rest.split_whitespace();
            match parts.next() {
                Some("split") => match parts.next().map(|text| text.parse::<f64>()) {
                    Some(Ok(fraction)) => report(&mut out, shell.set_panel_split(fraction)),
                    _ => {
                        let _ = writeln!(out, "error: usage: panels split <0.2..0.8>");
                    }
                },
                Some("equal") => report(&mut out, shell.dispatch(Command::PanelsEqualSize)),
                Some("stacked") => report(&mut out, shell.dispatch(Command::PanelsStacked)),
                _ => {
                    let _ = writeln!(out, "error: usage: panels split <доля>|equal|stacked");
                }
            }
        }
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
        // Дерево каталогов (`FM-35`). Окно раскрывает узел мышью, двигает выделение
        // стрелками и заходит в каталог — протокол не умел ни одного из этих действий,
        // хотя модель умела все пять. `toggle` без аргумента — включить или выключить
        // дерево в активной панели; с путём — раскрыть или свернуть названный узел.
        "tree" => {
            let mut parts = rest.split_whitespace();
            let verb = parts.next().unwrap_or("");
            let side = parts
                .next()
                .and_then(Side::from_id)
                .unwrap_or_else(|| shell.active());
            let outcome = match verb {
                "" | "toggle" => match parts.next() {
                    // `tree toggle <путь>` — раскрыть или свернуть названный узел.
                    Some(path) => shell.tree_toggle_node(side, &PathBuf::from(path)),
                    None => shell.toggle_directory_tree(side),
                },
                "on" | "off" => {
                    let already = shell.pane(side).tree_mode();
                    let want = verb == "on";
                    if already == want {
                        Outcome::Done
                    } else {
                        shell.toggle_directory_tree(side)
                    }
                }
                "down" => shell.tree_move(side, 1),
                "up" => shell.tree_move(side, -1),
                "right" => shell.tree_horizontal(side, true),
                "left" => shell.tree_horizontal(side, false),
                "enter" => shell.tree_activate(side),
                "select" => match parts.next() {
                    Some(path) => shell.tree_select(side, &PathBuf::from(path)),
                    None => Outcome::Error("usage: tree select <путь>".to_string()),
                },
                other => Outcome::Error(format!("bad-tree-verb: {other}")),
            };
            report(&mut out, outcome);
        }
        // HEX-палитра редактора: список цветов и замена всех вхождений.
        _ => return None,
    }
    Some(Control::Continue)
}

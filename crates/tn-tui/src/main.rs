//! `tn-tui` — headless-протокол Total Navigator (docs/HEADLESS.md).
//!
//! Построчный stdin → ответ → строка `.`. Никакого терминала, никакого GPUI:
//! так поведение проверяется скриптом и агентом.

// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use tn_core::command::Command;
use tn_core::sort::SortKey;
use tn_shell::{ConflictPolicy, DeleteMode, Outcome, Shell, Side};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut left = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut right = left.clone();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--left" if index + 1 < args.len() => {
                left = PathBuf::from(&args[index + 1]);
                index += 2;
            }
            "--right" if index + 1 < args.len() => {
                right = PathBuf::from(&args[index + 1]);
                index += 2;
            }
            other => {
                eprintln!("tn-tui: неизвестный аргумент {other}");
                std::process::exit(2);
            }
        }
    }

    // Буфер обмена в протоколе. По умолчанию — `NullClipboard`: у `tn-tui` нет
    // окна и нет повода лезть в буфер системы, поэтому «Копировать имена
    // в буфер» отвечает `error: no-clipboard` — как на машине без сессии.
    // `TN_CLIPBOARD=memory` подставляет буфер в памяти: так агент проверяет,
    // **что** легло в буфер, не трогая чужой системный.
    let mut shell = match Shell::new_at(&left, &right) {
        Ok(shell) => {
            if std::env::var("TN_CLIPBOARD").is_ok_and(|value| value == "memory") {
                shell.with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()))
            } else {
                shell
            }
        }
        Err(error) => {
            eprintln!("tn-tui: {}: {error}", error.code());
            std::process::exit(1);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (command, rest) = match line.split_once(' ') {
            Some((command, rest)) => (command, rest.trim()),
            None => (line, ""),
        };
        // Очередь двигается перед любой командой: `state`, `screen` и `status`
        // обязаны показывать прогресс на сейчас, а не на прошлую команду.
        shell.tick();
        match command {
            "screen" => {
                // Экран — это то, что человек увидит сейчас, а не на прошлом
                // тике: перечитывание после операции асинхронное (I24), и без
                // ожидания `screen` показывал бы каталог до операции.
                shell.settle_scans();
                let _ = write!(out, "{}", shell.render_opts(rest == "--sizes"));
            }
            "state" => {
                // Дожидаемся чтения каталогов: агент спрашивает состояние, а не
                // «что успело прийти». Файловые вызовы при этом делает поток чтения.
                shell.settle_scans();
                let _ = writeln!(out, "{}", shell.state_json());
            }
            "status" => {
                shell.settle_scans();
                let _ = writeln!(out, "{}", shell.render().lines().last().unwrap_or(""));
            }
            "stats" => {
                let stats = shell.stats();
                let _ = writeln!(
                    out,
                    "scans={} navigations={} entries={} errors={} stale={} batches={}",
                    stats.scans,
                    stats.navigations,
                    stats.entries_seen,
                    stats.errors,
                    stats.stale,
                    stats.batches
                );
            }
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
            "key" => {
                let mut parts = rest.split_whitespace();
                let code = parts.next().unwrap_or("");
                let repeat: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                if code.is_empty() {
                    let _ = writeln!(out, "error: usage: key <chord> [repeat]");
                } else {
                    for _ in 0..repeat {
                        report(&mut out, shell.press(code));
                        if shell.has_quit() {
                            break;
                        }
                    }
                }
            }
            "cmd" => match Command::from_id(rest) {
                Some(command) => report(&mut out, shell.dispatch(command)),
                None => {
                    let _ = writeln!(out, "error: unknown-command: {rest}");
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
                                continue;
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
            "copy" | "move" => {
                let policy = match conflict_policy(rest) {
                    Ok(policy) => policy,
                    Err(message) => {
                        let _ = writeln!(out, "error: {message}");
                        let _ = writeln!(out, ".");
                        let _ = out.flush();
                        continue;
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
                        continue;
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
            "terminal" => report(&mut out, shell.open_terminal_here()),
            // Быстрый просмотр `Ctrl+Q`: включить, выключить, дождаться, показать.
            "quick" => match rest {
                "" => match shell.quick_view() {
                    Some(view) => {
                        let _ = writeln!(out, "kind: {}", view.kind);
                        let _ = writeln!(out, "path: {}", view.path.display());
                        let _ = writeln!(out, "note: {}", view.note);
                        for (index, line) in view.lines.iter().enumerate() {
                            let _ = writeln!(out, "{:>2}\t{line}", index + 1);
                        }
                    }
                    None => {
                        let _ = writeln!(out, "none");
                    }
                },
                "on" => report(&mut out, shell.quick_set(true)),
                "off" => report(&mut out, shell.quick_set(false)),
                "toggle" => report(&mut out, shell.quick_toggle()),
                // Дождаться чтения: содержимое готовит очередь задач.
                "wait" => {
                    shell.settle_scans();
                    report(
                        &mut out,
                        shell.wait_jobs(std::time::Duration::from_secs(30)),
                    );
                    match shell.quick_view() {
                        Some(view) => {
                            let _ = writeln!(out, "kind: {}", view.kind);
                            let _ = writeln!(out, "note: {}", view.note);
                            for line in view.lines.iter().take(4) {
                                let _ = writeln!(out, "{line}");
                            }
                        }
                        None => {
                            let _ = writeln!(out, "none");
                        }
                    }
                }
                _ => {
                    let _ = writeln!(out, "error: usage: quick [on|off|toggle|wait]");
                }
            },
            // Эскизы: режим вида панели и то, что уже посчитано.
            "thumbs" => match rest {
                "" => {
                    let labels = shell.thumbs_labels();
                    if labels.is_empty() {
                        let _ = writeln!(out, "none");
                    }
                    for (path, label) in labels {
                        let _ = writeln!(out, "{path}\t{label}");
                    }
                    for (path, why) in shell.thumbs_failures() {
                        let _ = writeln!(out, "error\t{path}\t{why}");
                    }
                }
                "refresh" => report(&mut out, shell.dispatch(Command::ThumbsRefresh)),
                "wait" => {
                    // Миниатюры считает очередь задач: ждём её, потом показываем.
                    report(&mut out, shell.wait_jobs(std::time::Duration::from_secs(30)));
                    for (path, label) in shell.thumbs_labels() {
                        let _ = writeln!(out, "{path}\t{label}");
                    }
                }
                _ => {
                    let _ = writeln!(out, "error: usage: thumbs [refresh|wait]");
                }
            },
            "undo" => report(&mut out, shell.undo()),
            "paste" => {
                let policy = match conflict_policy(rest) {
                    Ok(policy) => policy,
                    Err(message) => {
                        let _ = writeln!(out, "error: {message}");
                        let _ = writeln!(out, ".");
                        let _ = out.flush();
                        continue;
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
            "menu" => match rest {
                "open" => report(&mut out, shell.menu_open()),
                "context" => report(&mut out, shell.menu_open_context()),
                other if other.starts_with("at ") => {
                    // `menu at <номер>` — клик по меню-бару: открыть меню на разделе.
                    match other[3..].trim().parse::<usize>() {
                        Ok(section) => report(&mut out, shell.menu_open_at(section)),
                        Err(_) => {
                            let _ = writeln!(out, "error: usage: menu at <section>");
                        }
                    }
                }
                "close" => report(&mut out, shell.menu_close()),
                "next-section" => report(&mut out, shell.menu_section(1)),
                "prev-section" => report(&mut out, shell.menu_section(-1)),
                "next" => report(&mut out, shell.menu_move(1)),
                "prev" => report(&mut out, shell.menu_move(-1)),
                "run" => report(&mut out, shell.menu_run()),
                "" => {
                    for line in shell.menu_lines() {
                        let _ = writeln!(out, "{line}");
                    }
                }
                // `menu <id>` — Alt-мнемоника по имени раздела (`files`, `mark`, …):
                // так проверяется то, что делает `Alt+Ф` в окне. Имена без пробелов
                // и дефисов, поэтому известные действия выше не перехватываются.
                other if !other.contains(' ') && !other.contains('-') => {
                    report(&mut out, shell.menu_open_section(other))
                }
                other => {
                    let _ = writeln!(out, "error: unknown-menu-action: {other}");
                }
            },
            "keys" => match rest {
                "" => {
                    let screen = shell.keys_screen();
                    let selected = screen.map(|screen| screen.selected).unwrap_or(0);
                    if let Some(screen) = screen
                        && screen.capturing
                    {
                        let _ = writeln!(out, "capturing");
                    }
                    for (index, row) in shell.keys_rows().iter().enumerate() {
                        let _ = writeln!(
                            out,
                            "{}{}\t{}\t{}\t{}",
                            if index == selected { "> " } else { "  " },
                            row.command.id(),
                            row.chord.map(|chord| chord.label()).unwrap_or_default(),
                            row.title,
                            if row.is_default { "default" } else { "changed" }
                        );
                    }
                    if let Some(message) = screen.and_then(|screen| screen.message.clone()) {
                        let _ = writeln!(out, "message: {message}");
                    }
                }
                "open" => report(&mut out, shell.keys_open()),
                "close" => report(&mut out, shell.keys_close()),
                "next" => report(&mut out, shell.keys_move(1)),
                "prev" => report(&mut out, shell.keys_move(-1)),
                "capture" => report(&mut out, shell.keys_capture()),
                "cancel" => report(&mut out, shell.keys_cancel_capture()),
                "reset" => report(&mut out, shell.keys_reset()),
                "backspace" => report(&mut out, shell.keys_backspace()),
                other => match other.strip_prefix("bind ") {
                    Some(combo) => report(&mut out, shell.keys_bind(combo.trim())),
                    None => match other.strip_prefix("filter ") {
                        Some(query) => report(&mut out, shell.keys_set_filter(query)),
                        None => {
                            let _ = writeln!(out, "error: unknown-keys-action: {other}");
                        }
                    },
                },
            },
            "palette" => {
                if rest == "run" {
                    report(&mut out, shell.palette_run());
                } else {
                    shell.palette_set(rest);
                    for item in shell.palette_matches() {
                        let _ = writeln!(
                            out,
                            "{}\t{}\t{}",
                            item.command.id(),
                            item.key.unwrap_or_else(|| "-".to_string()),
                            item.title
                        );
                    }
                }
            }
            "dialog" => match shell.dialog() {
                Some(dialog) => {
                    let _ = writeln!(out, "kind: {}", dialog_title_id(dialog));
                    let _ = writeln!(out, "title: {}", dialog.title);
                    let _ = writeln!(out, "prompt: {}", dialog.prompt);
                    if dialog.has_input() {
                        let _ = writeln!(out, "text: {}", dialog.text);
                    }
                    // Форма: правило целиком, а не только активное поле.
                    if dialog.is_form() {
                        let fields = dialog.fields();
                        for (index, (label, value)) in dialog
                            .field_labels()
                            .iter()
                            .zip(fields.iter())
                            .enumerate()
                        {
                            let mark = if index == dialog.active_field() { ">" } else { " " };
                            let _ = writeln!(out, "{mark}{label}: {value}");
                        }
                    }
                    // Список выбора: пункты — строки списка, курсор помечен `>`.
                    // Без этого найденное по `Alt+F7` не увидеть в протоколе.
                    if dialog.kind == tn_core::dialog::DialogKind::Pick {
                        for (index, item) in dialog.pick_items().iter().enumerate() {
                            let mark = if index == dialog.pick_index() { ">" } else { " " };
                            // Номер виден для первых девяти: по нему выбирают цифрой.
                            if index < 9 {
                                let _ = writeln!(out, "{mark}{}. {item}", index + 1);
                            } else {
                                let _ = writeln!(out, "{mark}   {item}");
                            }
                        }
                    }
                    let choices: Vec<String> = dialog
                        .choices
                        .iter()
                        .map(|choice| {
                            if Some(*choice) == dialog.selected_choice() {
                                format!("[{}]", choice.id())
                            } else {
                                choice.id().to_string()
                            }
                        })
                        .collect();
                    let _ = writeln!(out, "choices: {}", choices.join(" "));
                }
                None => {
                    let _ = writeln!(out, "none");
                }
            },
            // Поле формы по номеру: мышь и протокол ходят одной дверью.
            "field" => {
                let index = rest.trim().parse::<usize>();
                match index {
                    Ok(index) => report(&mut out, shell.dialog_focus_field(index)),
                    Err(_) => {
                        let _ = writeln!(out, "error: usage: field <номер с нуля>");
                    }
                }
            }
            "answer" => match tn_core::dialog::Choice::from_id(rest) {
                Some(choice) => report(&mut out, shell.dialog_choose(choice)),
                None => {
                    let _ = writeln!(out, "error: unknown-choice: {rest}");
                }
            },
            "bottombar" => {
                let _ = writeln!(out, "{}", shell.bottom_bar().join(" · "));
            }
            "type" => {
                if shell.editor().is_some() {
                    report(&mut out, shell.editor_type(rest));
                } else if shell.dialog().is_some() {
                    report(&mut out, shell.dialog_type(rest));
                } else if shell.keys_screen().is_some() {
                    report(&mut out, shell.keys_set_filter(rest));
                } else if shell.palette().is_some() {
                    report(&mut out, shell.palette_type(rest));
                } else {
                    let _ = writeln!(out, "error: no-input-field");
                }
            }
            // Редактор: те же двери, что у окна F4 — по одной на возможность.
            "editor" => {
                let (sub, arg) = match rest.split_once(' ') {
                    Some((sub, arg)) => (sub, arg.trim()),
                    None => (rest, ""),
                };
                let outcome = match sub {
                    "reload" => shell.editor_reload(),
                    "reload-force" => shell.editor_reload_force(),
                    "save" => shell.editor_save(),
                    "overwrite" => shell.editor_overwrite(),
                    "goto" => match arg.parse::<usize>() {
                        Ok(line) => shell.editor_goto_line(line),
                        Err(_) => Outcome::Error(format!("bad-line: {arg}")),
                    },
                    "encoding" => shell.editor_set_encoding(arg),
                    // Следующая кодировка по списку: то, что делает клик в шапке.
                    "encoding-next" => shell.editor_cycle_encoding(),
                    "eol" => shell.editor_set_line_ending(arg),
                    "toggle-eol" => shell.editor_toggle_line_ending(),
                    // Колесо в окне правки: окно едет, каретка стоит. Число
                    // строк — как у `wheel`: по умолчанию три.
                    "scroll" => {
                        let mut parts = arg.split_whitespace();
                        let direction = parts.next().unwrap_or("");
                        let count = parts
                            .next()
                            .and_then(|count| count.parse::<isize>().ok())
                            .map_or(3, |count| count.abs().max(1));
                        match direction {
                            "up" => shell.editor_scroll(-count),
                            "down" => shell.editor_scroll(count),
                            other => Outcome::Error(format!("bad-scroll: {other}")),
                        }
                    }
                    "readonly" => match arg {
                        "on" => shell.editor_set_read_only(true),
                        "off" => shell.editor_set_read_only(false),
                        "toggle" | "" => shell.editor_toggle_read_only(),
                        other => Outcome::Error(format!("bad-readonly: {other}")),
                    },
                    "ignore-change" => shell.editor_ignore_external_change(),
                    // Явный опрос отпечатка: тест и агент не ждут `WATCH_EVERY`.
                    "watch" => {
                        shell.watch_editor_now();
                        Outcome::Done
                    }
                    // Отказ — той же формы, что у `view`: агент видит, что можно.
                    _ => Outcome::Error(
                        "usage: editor [reload|reload-force|save|overwrite|goto <строка>|scroll up|down [строк]|encoding <метка>|encoding-next|eol <метка>|toggle-eol|readonly on|off|toggle|ignore-change|watch]"
                            .to_string(),
                    ),
                };
                report(&mut out, outcome);
            }
            "mkdir" => report(&mut out, shell.create_dir_here(rest)),
            "touch" => report(&mut out, shell.create_file_here(rest)),
            "rename" => report(&mut out, shell.rename_cursor(rest)),
            "wheel" => {
                let mut parts = rest.split_whitespace();
                let direction = parts.next().unwrap_or("").to_string();
                let count: isize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(3);
                let delta = match direction.as_str() {
                    "up" => -count,
                    "down" => count,
                    _ => {
                        let _ = writeln!(out, "error: usage: wheel up|down [строк]");
                        let _ = writeln!(out, ".");
                        let _ = out.flush();
                        continue;
                    }
                };
                report(&mut out, shell.scroll(delta));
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
            "click" => match rest.split_once(' ') {
                Some((side, row)) => {
                    let side = tn_shell::Side::from_id(side.trim());
                    match (side, row.trim().parse::<usize>()) {
                        (Some(side), Ok(row)) => report(&mut out, shell.click_at(side, row)),
                        _ => {
                            let _ = writeln!(out, "error: usage: click left|right <row>");
                        }
                    }
                }
                None => {
                    let _ = writeln!(out, "error: usage: click left|right <row>");
                }
            },
            "cursor" => match rest.parse::<usize>() {
                Ok(row) => report(&mut out, shell.set_cursor_row(row)),
                Err(_) => {
                    let _ = writeln!(out, "error: usage: cursor <row>");
                }
            },
            "cmdline" => {
                // Командная строка: без аргумента — показать, `set` — задать,
                // `run` — выполнить (вывод уходит в окно отчёта).
                let mut parts = rest.splitn(2, ' ');
                match parts.next().unwrap_or("") {
                    "" => {
                        // Точку-разделитель ставит общий цикл: здесь только текст,
                        // иначе ответ приезжает двумя кусками.
                        let _ = writeln!(out, "{}", shell.command_line());
                    }
                    "set" => {
                        let text = parts.next().unwrap_or("");
                        report(&mut out, shell.command_line_set(text));
                    }
                    "run" => report(&mut out, shell.command_line_exec()),
                    other => {
                        let _ = writeln!(out, "error: usage: cmdline [set <текст>|run] (было {other})");
                    }
                }
            }
            "poll" => {
                // Опрос слежения за каталогами: без него `watching` — только флаг.
                let changed = shell.poll_dirs();
                let _ = writeln!(out, "{}", if changed { "changed" } else { "same" });
            }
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
            "colors" => {
                let colors = shell.editor_colors();
                if colors.is_empty() {
                    let _ = writeln!(out, "none");
                }
                for color in colors {
                    let _ = writeln!(out, "{} ×{}", color.hex, color.count());
                }
            }
            "recolor" => {
                let mut parts = rest.split_whitespace();
                let index = parts.next().and_then(|n| n.parse::<usize>().ok());
                let hex = parts.next().unwrap_or("");
                match index.and_then(|index| {
                    shell
                        .editor_colors()
                        .get(index)
                        .map(|color| (color.hex.clone(), hex))
                }) {
                    Some((old_hex, hex)) => {
                        report(&mut out, shell.editor_replace_color(&old_hex, hex))
                    }
                    None => {
                        let _ = writeln!(out, "error: usage: recolor <номер цвета> <#RRGGBB>");
                    }
                }
            }
            // Правка (`F4`): экран, открытие, сохранение, закрытие.
            "edit" => match rest {
                "" => {
                    let _ = write!(out, "{}", shell.render_editor());
                }
                "save" => report(&mut out, shell.editor_save()),
                "close" => report(&mut out, shell.editor_close()),
                other => match other.strip_prefix("open ") {
                    Some(path) => report(&mut out, shell.open_edit_path(Path::new(path.trim()))),
                    None => match other.strip_prefix("type ") {
                        Some(text) => report(&mut out, shell.editor_type(text)),
                        None => {
                            let _ = writeln!(
                                out,
                                "error: usage: edit [open <путь>|type <текст>|save|close]"
                            );
                        }
                    },
                },
            },
            // Просмотр (`F3`): экран печатается отдельной командой, потому что
            // панели под ним остаются на месте — как в окне, где просмотр — слой.
            "view" => {
                let (sub, arg) = match rest.split_once(' ') {
                    Some((sub, arg)) => (sub, arg.trim()),
                    None => (rest, ""),
                };
                match sub {
                    "" => {
                        let _ = write!(out, "{}", shell.render_viewer());
                    }
                    "close" => report(&mut out, shell.viewer_close()),
                    "next" => report(&mut out, shell.viewer_next_match(1)),
                    "prev" => report(&mut out, shell.viewer_next_match(-1)),
                    "problem" => report(&mut out, shell.viewer_next_problem(1)),
                    "problem-prev" => report(&mut out, shell.viewer_next_problem(-1)),
                    // Возможности окна `F3` из первой версии.
                    "reload" => report(&mut out, shell.viewer_reload()),
                    // Явный опрос отпечатка: тест и агент не ждут `WATCH_EVERY`.
                    "watch" => {
                        shell.watch_viewer_now();
                        report(&mut out, Outcome::Done);
                    }
                    "goto" => match arg.parse::<usize>() {
                        Ok(line) => report(&mut out, shell.viewer_goto_line(line)),
                        Err(_) => {
                            let _ = writeln!(out, "error: bad-line: {arg}");
                        }
                    },
                    "ansi" => match arg {
                        "on" => report(&mut out, shell.viewer_set_ansi(true)),
                        "off" => report(&mut out, shell.viewer_set_ansi(false)),
                        "toggle" | "" => report(&mut out, shell.viewer_toggle_ansi()),
                        other => {
                            let _ = writeln!(out, "error: bad-ansi: {other}");
                        }
                    },
                    // Разметка Markdown ↔ исходник; у обычного текста переключать нечего.
                    "raw" => match arg {
                        "on" => report(&mut out, shell.viewer_set_raw(true)),
                        "off" => report(&mut out, shell.viewer_set_raw(false)),
                        "toggle" | "" => report(&mut out, shell.viewer_toggle_raw()),
                        other => {
                            let _ = writeln!(out, "error: bad-raw: {other}");
                        }
                    },
                    // Путь и запрос берутся из `arg`: в них бывают пробелы.
                    "open" if !arg.is_empty() => {
                        report(&mut out, shell.open_view_path(Path::new(arg)))
                    }
                    "search" if !arg.is_empty() => report(&mut out, shell.viewer_search(arg)),
                    _ => report(
                        &mut out,
                        Outcome::Error(
                            "usage: view [open <путь>|search <текст>|goto <строка>|ansi on|off|toggle|raw on|off|toggle|reload|watch|close]"
                                .to_string(),
                        ),
                    ),
                }
            }

            "quit" => {
                let _ = writeln!(out, "bye");
                let _ = writeln!(out, ".");
                break;
            }
            other => {
                let _ = writeln!(out, "error: unknown-command: {other}");
            }
        }
        let _ = writeln!(out, ".");
        let _ = out.flush();
        if shell.has_quit() {
            break;
        }
    }
}

/// Политика конфликта из аргумента: `ask` по умолчанию — «спросить», а не «затереть».
fn dialog_title_id(dialog: &tn_core::dialog::Dialog) -> &'static str {
    use tn_core::dialog::{ConfirmAction, DialogKind, MaskAction, NameAction};
    match dialog.kind {
        DialogKind::Name(NameAction::CreateDir) => "create-dir",
        DialogKind::Name(NameAction::CreateFile) => "create-file",
        DialogKind::Name(NameAction::Rename) => "rename",
        DialogKind::Mask(MaskAction::Mark) => "mark-mask",
        DialogKind::Mask(MaskAction::Unmark) => "unmark-mask",
        DialogKind::Confirm(ConfirmAction::TrashDelete) => "confirm-delete",
        DialogKind::Confirm(ConfirmAction::PermanentDelete) => "confirm-delete-permanent",
        DialogKind::Conflict => "conflict",
        DialogKind::Filter => "filter",
        DialogKind::Properties => "properties",
        DialogKind::MassRename => "mass-rename",
        DialogKind::ColorReplace => "color-replace",
        DialogKind::Report => "report",
        DialogKind::Split => "split",
        DialogKind::Pick => "pick",
        DialogKind::Path => "path",
        DialogKind::Attributes => "attributes",
        DialogKind::Search => "search",
    }
}

fn conflict_policy(text: &str) -> Result<ConflictPolicy, String> {
    match text {
        "" | "ask" => Ok(ConflictPolicy::Ask),
        "overwrite" => Ok(ConflictPolicy::Overwrite),
        "skip" => Ok(ConflictPolicy::Skip),
        "keep-both" => Ok(ConflictPolicy::KeepBoth),
        "merge" => Ok(ConflictPolicy::Merge),
        other => Err(format!("unknown-conflict-policy: {other}")),
    }
}

fn report(out: &mut impl Write, outcome: Outcome) {
    match outcome {
        Outcome::Done => {
            let _ = writeln!(out, "ok");
        }
        Outcome::Quit => {
            let _ = writeln!(out, "ok");
        }
        // Работа не выполнена, а принята: агент обязан увидеть номер задачи,
        // чтобы дождаться её (`wait`) или отменить (`job cancel`).
        Outcome::Queued(id) => {
            let _ = writeln!(out, "queued: {id}");
        }
        Outcome::Question(title) => {
            // Не «ок»: работа ждёт ответа, и агент обязан это увидеть.
            let _ = writeln!(out, "question: {title}");
        }
        Outcome::NotImplemented(command) => {
            let _ = writeln!(out, "error: not-implemented: {}", command.id());
        }
        Outcome::Error(message) => {
            let _ = writeln!(out, "error: {message}");
        }
    }
}

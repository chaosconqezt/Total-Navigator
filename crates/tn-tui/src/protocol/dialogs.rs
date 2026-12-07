//! Диалоги, меню, палитра, клавиши — семья дверей протокола (`docs/HEADLESS.md` §3).
//!
//! `dialog`, `field`, `toggle`, `date`, `answer`, `colors`, `recolor`, `menu`,
//! `palette`, `keys`: слои над панелями и их кнопки. Поведение здесь не живёт — только
//! разбор строки и вызов двери модели.

use super::*;

/// Двери семьи «Диалоги, меню, палитра, клавиши».
pub(super) fn handle(
    shell: &mut Shell,
    mut out: &mut impl Write,
    command: &str,
    rest: &str,
) -> Option<Control> {
    match command {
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
        "dialog" if rest.trim() == "count" => {
            let _ = writeln!(out, "{}", shell.dialog_count());
        }
        "dialog" if rest.trim().starts_with("focus ") => {
            match rest.trim()[6..].trim().parse::<u64>() {
                Ok(id) => report(&mut out, shell.dialog_focus_slot(id)),
                Err(_) => {
                    let _ = writeln!(out, "error: usage: dialog focus <id>");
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
                    for (index, (label, value)) in
                        dialog.field_labels().iter().zip(fields.iter()).enumerate()
                    {
                        let mark = if index == dialog.active_field() {
                            ">"
                        } else {
                            " "
                        };
                        let _ = writeln!(out, "{mark}{label}: {value}");
                    }
                }
                // Список выбора: пункты — строки списка, курсор помечен `>`.
                // Без этого найденное по `Alt+F7` не увидеть в протоколе.
                if matches!(
                    dialog.kind,
                    tn_core::dialog::DialogKind::Pick | tn_core::dialog::DialogKind::Outline
                ) {
                    for (index, item) in dialog.pick_items().iter().enumerate() {
                        let mark = if index == dialog.pick_index() {
                            ">"
                        } else {
                            " "
                        };
                        // Номер виден для первых девяти: по нему выбирают цифрой.
                        if index < 9 {
                            let _ = writeln!(out, "{mark}{}. {item}", index + 1);
                        } else {
                            let _ = writeln!(out, "{mark}   {item}");
                        }
                    }
                }
                // Список сравнения (FM-107): строки с отметками и курсором строк.
                if matches!(dialog.kind, tn_core::dialog::DialogKind::CompareTransfer) {
                    for (index, line) in dialog.compare_lines().iter().enumerate() {
                        let mark = if index == dialog.row_cursor() {
                            ">"
                        } else {
                            " "
                        };
                        let glyph = if !line.selectable {
                            "    "
                        } else if line.checked {
                            "[x] "
                        } else {
                            "[ ] "
                        };
                        let _ = writeln!(out, "{mark}{glyph}{}", line.text);
                    }
                }
                // Карточка свойств: таблица `свойство / значение` с группами,
                // курсором строк и признаком «есть что применить». Без этого
                // правка атрибутов из протокола была бы слепой.
                if dialog.has_rows() {
                    let _ = writeln!(out, "dirty: {}", dialog.dirty());
                    let mut group = None;
                    for (index, row) in dialog.rows().iter().enumerate() {
                        if group != Some(row.group) {
                            group = Some(row.group);
                            let _ = writeln!(out, "[{}]", row.group.title());
                        }
                        let mark = if index == dialog.row_cursor() {
                            ">"
                        } else {
                            " "
                        };
                        match &row.value {
                            tn_core::dialog::RowValue::Check { value, .. } => {
                                let _ = writeln!(
                                    out,
                                    "{mark}{} {}{}",
                                    value.glyph(),
                                    row.label_with_letter(),
                                    if row.touched() { "  (изм.)" } else { "" }
                                );
                            }
                            // Дата правится набором: помечаем тронутую так же,
                            // как галочку, и печатаем её значение как есть.
                            tn_core::dialog::RowValue::Date { text, .. } => {
                                let _ = writeln!(
                                    out,
                                    "{mark}   {}: {text}{}",
                                    row.label,
                                    if row.touched() { "  (изм.)" } else { "" }
                                );
                            }
                            tn_core::dialog::RowValue::Text(value) => {
                                let _ = writeln!(out, "{mark}   {}: {value}", row.label);
                            }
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
        // Галочка карточки свойств: та же дверь, что `Space` в окне.
        "toggle" => report(&mut out, shell.dialog_toggle_row()),
        // Дата карточки свойств: `dialog date <id> <ГГГГ-ММ-ДД ЧЧ:ММ|now>`.
        // Имя строки — из вывода `dialog` (`modified`), значение в UTC.
        "date" => {
            let (id, value) = match rest.split_once(' ') {
                Some((id, value)) => (id.trim(), value.trim()),
                None => (rest.trim(), ""),
            };
            if id.is_empty() || value.is_empty() {
                let _ = writeln!(out, "error: usage: dialog date <id> <значение|now>");
            } else {
                report(&mut out, shell.dialog_set_date(id, value));
            }
        }
        "answer" => match tn_core::dialog::Choice::from_id(rest) {
            Some(choice) => {
                let outcome = shell.dialog_choose(choice);
                match outcome {
                    Outcome::Queued(id) if shell.is_pending_editor_open_job(id) => report(
                        &mut out,
                        shell.wait_editor_open_job(id, std::time::Duration::from_secs(30)),
                    ),
                    other => report(&mut out, other),
                }
            }
            None => {
                let _ = writeln!(out, "error: unknown-choice: {rest}");
            }
        },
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
                Some((old_hex, hex)) => report(&mut out, shell.editor_replace_color(&old_hex, hex)),
                None => {
                    let _ = writeln!(out, "error: usage: recolor <номер цвета> <#RRGGBB>");
                }
            }
        }
        // Правка (`F4`): экран, открытие, сохранение, закрытие.
        _ => return None,
    }
    Some(Control::Continue)
}

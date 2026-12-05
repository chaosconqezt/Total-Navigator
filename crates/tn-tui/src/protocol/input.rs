//! Ввод — семья дверей протокола (`docs/HEADLESS.md` §3).
//!
//! `key`, `cmd`, `type`, `click`, `wheel`, `cmdline`: клавиша, команда, набор, мышь и
//! колесо. Поведение здесь не живёт — только разбор строки и вызов двери модели.

use super::*;

/// Двери семьи «Ввод».
pub(super) fn handle(
    shell: &mut Shell,
    mut out: &mut impl Write,
    command: &str,
    rest: &str,
) -> Option<Control> {
    match command {
        "key" => {
            // `key @viewer down` — клавиша названному окну (`FM-48`): при двух открытых
            // окнах порядок «правка, потом просмотр» иначе решает за человека.
            let (window, rest) = match rest.strip_prefix('@') {
                Some(tail) => {
                    let mut parts = tail.splitn(2, char::is_whitespace);
                    let name = parts.next().unwrap_or("");
                    (Some(name), parts.next().unwrap_or("").trim_start())
                }
                None => (None, rest),
            };
            let mut parts = rest.split_whitespace();
            let code = parts.next().unwrap_or("");
            // Повтор — до тысячи: `key down 100000000` крутил цикл до конца
            // времен, а человеку больше тысячи нажатий за команду не нужно.
            let repeat = parts
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 1000);
            let kind = match window {
                None => None,
                Some("viewer") => Some(tn_core::winmenu::WindowKind::Viewer),
                Some("editor") => Some(tn_core::winmenu::WindowKind::Editor),
                Some(other) => {
                    let _ = writeln!(out, "error: unknown-window: {other}");
                    return Some(Control::Continue);
                }
            };
            if code.is_empty() {
                let _ = writeln!(out, "error: usage: key [@viewer|@editor] <chord> [repeat]");
            } else {
                for _ in 0..repeat {
                    let outcome = match kind {
                        Some(kind) => shell.press_in(kind, code),
                        None => shell.press(code),
                    };
                    let outcome = match outcome {
                        Outcome::Queued(id) if shell.is_pending_editor_open_job(id) => {
                            shell.wait_editor_open_job(id, std::time::Duration::from_secs(30))
                        }
                        other => other,
                    };
                    report(&mut out, outcome);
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
        "type" => {
            if shell.dialog().is_some() {
                report(&mut out, shell.dialog_type(rest));
            } else if shell.editor().is_some() {
                report(&mut out, shell.editor_type(rest));
            } else if shell.keys_screen().is_some() {
                report(&mut out, shell.keys_set_filter(rest));
            } else if shell.palette().is_some() {
                report(&mut out, shell.palette_type(rest));
            } else {
                let _ = writeln!(out, "error: no-input-field");
            }
        }
        // Редактор: те же двери, что у окна F4 — по одной на возможность.
        "wheel" => {
            let mut parts = rest.split_whitespace();
            let direction = parts.next().unwrap_or("").to_string();
            // Знак задаёт слово (`up`/`down`), число — только сколько строк;
            // предел тот же, что у повтора клавиши.
            let count = parts
                .next()
                .and_then(|n| n.parse::<isize>().ok())
                .unwrap_or(3)
                .unsigned_abs()
                .clamp(1, 1000) as isize;
            let delta = match direction.as_str() {
                "up" => -count,
                "down" => count,
                _ => {
                    let _ = writeln!(out, "error: usage: wheel up|down [строк]");
                    let _ = out.flush();
                    return Some(Control::Continue);
                }
            };
            report(&mut out, shell.scroll(delta));
        }
        // Ползунок полосы панели: доля хода 0…1 (`scroll 0.5`, `scroll 1 right`). Та же
        // дверь модели, что у мыши в окне, поэтому полоса на экране и протокол двигают окно
        // одинаково. Не число — отказ, а не «прокрутить в начало».
        "scroll" => {
            let mut parts = rest.split_whitespace();
            let value = parts.next().unwrap_or("");
            let side = parts
                .next()
                .map(tn_shell::Side::from_id)
                .unwrap_or(Some(shell.active()));
            match (value.parse::<f64>(), side) {
                (Ok(fraction), Some(side)) => {
                    report(&mut out, shell.panel_scroll_fraction(side, fraction));
                }
                _ => {
                    let _ = writeln!(out, "error: usage: scroll <доля 0..1> [left|right]");
                }
            }
        }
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
                    let _ = writeln!(
                        out,
                        "error: usage: cmdline [set <текст>|run] (было {other})"
                    );
                }
            }
        }
        _ => return None,
    }
    Some(Control::Continue)
}

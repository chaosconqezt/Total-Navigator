//! Окна текста — семья дверей протокола (`docs/HEADLESS.md` §3).
//!
//! `edit` (правка `F4`), `editor` (её двери), `view` (просмотр `F3`), `quick` (быстрый
//! просмотр), `thumbs` (эскизы): слои, которые забирают клавиши себе. Поведение здесь
//! не живёт — только разбор строки и вызов двери модели.

use super::*;

/// Двери семьи «Окна текста».
pub(super) fn handle(
    shell: &mut Shell,
    mut out: &mut impl Write,
    command: &str,
    rest: &str,
) -> Option<Control> {
    match command {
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
        // Бумага окон `F3`/`F4` (`FM-59`): одна дверь без приставки окна — без слова
        // по кругу, со словом явно. Раньше её знал только `view paper`, и паритетный
        // сценарий на правку шёл через чужое имя.
        "paper" => {
            let outcome = match rest {
                "" | "toggle" => shell.cycle_text_paper(),
                name => match tn_core::textwin::TextPaper::parse(name) {
                    Some(paper) => shell.set_text_paper(paper),
                    None => Outcome::Error(format!("usage: paper [system|dark|light] (не {name})")),
                },
            };
            report(&mut out, outcome);
        }
        // Высота окна числом (`FM-59`): окно сообщает модели, сколько строк видно, —
        // что в окне делает `set_viewer_rows`/`set_window_rows`, то здесь делает `rows`.
        // Без числа — сколько строк сейчас видит модель. Панели — `panel`;
        // окно текста — `viewer`/`editor`.
        "rows" => {
            let mut parts = rest.split_whitespace();
            let kind = parts.next().unwrap_or("");
            let count = parts.next().and_then(|count| count.parse::<usize>().ok());
            match (kind, count) {
                ("panel", Some(rows)) if (1..=500).contains(&rows) => {
                    shell.set_window_rows(rows);
                    report(&mut out, Outcome::Done);
                }
                ("viewer", Some(rows)) if (1..=500).contains(&rows) => {
                    shell.set_viewer_rows(Some(rows));
                    report(&mut out, Outcome::Done);
                }
                ("editor", Some(rows)) if (1..=500).contains(&rows) => {
                    shell.set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(rows));
                    report(&mut out, Outcome::Done);
                }
                ("panel", None) => {
                    let _ = writeln!(out, "{}", shell.window_rows());
                    report(&mut out, Outcome::Done);
                }
                ("viewer", None) => {
                    let _ = writeln!(out, "{}", shell.viewer_capacity());
                    report(&mut out, Outcome::Done);
                }
                ("editor", None) => {
                    let _ = writeln!(
                        out,
                        "{}",
                        shell.text_capacity(tn_core::winmenu::WindowKind::Editor)
                    );
                    report(&mut out, Outcome::Done);
                }
                _ => {
                    let _ = writeln!(out, "error: usage: rows panel|viewer|editor [строк 1..500]");
                }
            }
        }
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
                report(
                    &mut out,
                    shell.wait_jobs(std::time::Duration::from_secs(30)),
                );
                for (path, label) in shell.thumbs_labels() {
                    let _ = writeln!(out, "{path}\t{label}");
                }
            }
            _ => {
                let _ = writeln!(out, "error: usage: thumbs [refresh|wait]");
            }
        },
        "editor" => {
            let (sub, arg) = match rest.split_once(' ') {
                Some((sub, arg)) => (sub, arg.trim()),
                None => (rest, ""),
            };
            let outcome = match sub {
                "reload" => shell.editor_reload(),
                "reload-force" => shell.editor_reload_force(),
                "save" => shell.editor_save(),
                // «Сохранить как…»: без пути — диалог, с путём — запись сразу. Путь берётся
                // из `arg` целиком: в нём бывают пробелы.
                "save-as" if !arg.is_empty() => shell.editor_save_as(Path::new(arg)),
                "overwrite" => shell.editor_overwrite(),
                // Один переход к строке на два окна (`FM-48`): `0x…` в правке — честный
                // отказ `not-hex-view`, у просмотра — смещение в hex-виде.
                "goto" if !arg.is_empty() => {
                    shell.goto_text(tn_core::winmenu::WindowKind::Editor, arg)
                }
                "goto" => Outcome::Error("bad-line: empty".to_string()),
                // Ширина окна правки и сдвиг по горизонтали (`FM-45`): то же, что `cols` у
                // просмотра. Без числа `left`/`right` шагают на 4 знака — как `Alt+←`/`Alt+→`.
                "cols" => match arg.parse::<usize>() {
                    Ok(cols) => {
                        shell.set_text_cols(tn_core::winmenu::WindowKind::Editor, Some(cols));
                        Outcome::Done
                    }
                    Err(_) => Outcome::Error(format!("bad-cols: {arg}")),
                },
                "left" | "right" => {
                    let step = arg
                        .parse::<isize>()
                        .map(|step| step.abs().max(1))
                        .unwrap_or(4);
                    let delta = if rest.starts_with("left") {
                        -step
                    } else {
                        step
                    };
                    shell.editor_shift_horizontal(delta)
                }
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
                        // Доля хода полосы, 0…1: мышью окно ставит верхнюю строку так же,
                        // и `state.text.editor.top` обязан меняться одинаково.
                        share => match share.parse::<f64>() {
                            Ok(fraction) if (0.0..=1.0).contains(&fraction) => {
                                shell.editor_scroll_fraction(fraction)
                            }
                            _ => Outcome::Error(format!("bad-scroll: {share}")),
                        },
                    }
                }
                // Буфер обмена в правке: текст, а не файлы. `copy` без
                // выделения отвечает `nothing-selected` — так решено.
                "copy" => shell.editor_copy(),
                "cut" => shell.editor_cut(),
                "paste" => shell.editor_paste(),
                "select" => match arg {
                    "all" | "" => shell.editor_select_all(),
                    "clear" => shell.editor_clear_selection(),
                    other => Outcome::Error(format!("bad-select: {other}")),
                },
                "readonly" => match arg {
                    "on" => shell.editor_set_read_only(true),
                    "off" => shell.editor_set_read_only(false),
                    "toggle" | "" => shell.editor_toggle_read_only(),
                    other => Outcome::Error(format!("bad-readonly: {other}")),
                },
                // Показ невидимых символов: одно состояние на оба окна (`F4-19`).
                "specials" => match arg {
                    "on" => shell.specials_set(true),
                    "off" => shell.specials_set(false),
                    "toggle" | "" => shell.specials_toggle(),
                    other => Outcome::Error(format!("bad-specials: {other}")),
                },
                "ignore-change" => shell.editor_ignore_external_change(),
                // Преобразования текста и разметка Markdown — те же двери, что
                // у пунктов меню окна.
                "transform" => match tn_core::transform::Transform::parse(arg) {
                    Some(kind) => shell.editor_transform(kind),
                    None => Outcome::Error(format!("bad-transform: {arg}")),
                },
                "md" => match tn_core::markdown::MdMark::parse(arg) {
                    Some(mark) => shell.editor_md(mark),
                    None => Outcome::Error(format!("bad-mark: {arg}")),
                },
                "menu" => {
                    let mut parts = arg.split_whitespace();
                    let section = parts.next().unwrap_or("");
                    let index = parts.next().and_then(|index| index.parse::<usize>().ok());
                    match (section, index) {
                        // Без аргументов — всё меню текстом: разделы, пункты, `✗`.
                        ("", _) => {
                            let _ = write!(
                                out,
                                "{}",
                                shell.window_menu_text(tn_core::winmenu::WindowKind::Editor)
                            );
                            Outcome::Done
                        }
                        // `menu open <номер>` — открыть раздел, как клик по названию.
                        ("open", Some(number)) => shell
                            .window_menu_open_section(
                                tn_core::winmenu::WindowKind::Editor,
                                number,
                            ),
                        ("open", None) => {
                            Outcome::Error("usage: editor menu open <номер>".to_string())
                        }
                        // Свернуть раскрывашку окна: то же, что `Esc` или `F10` в окне правки.
                        ("close", _) => shell.window_menu_close(tn_core::winmenu::WindowKind::Editor),
                        (section, Some(index)) => shell.window_menu_choose(
                            tn_core::winmenu::WindowKind::Editor,
                            section,
                            index,
                        ),
                        _ => Outcome::Error(
                            "usage: editor menu [open <номер>|close|«раздел» <номер>]".to_string(),
                        ),
                    }
                }
                // Явный опрос отпечатка: тест и агент не ждут `WATCH_EVERY`.
                "watch" => {
                    shell.watch_editor_now();
                    Outcome::Done
                }
                "new" => shell.editor_new(),
                "step-file" => match arg {
                    "next" => shell.editor_step_file(1),
                    "prev" => shell.editor_step_file(-1),
                    _ => Outcome::Error("usage: editor step-file <next|prev>".to_string()),
                },
                "toolbar" => {
                    if arg.is_empty() {
                        let _ = write!(out, "{}", shell.render_editor_toolbar());
                        return Some(Control::Continue);
                    }
                    if let Some(id) = arg.strip_prefix("press ") {
                        shell.editor_toolbar_press(id.trim())
                    } else {
                        Outcome::Error("usage: editor toolbar [press <id>]".to_string())
                    }
                }
                // Видимые строки правки с номером строки файла (`FM-59`): по ним агент
                // адресует мышь и проверяет, что окно и протокол считают строку одинаково.
                // Продолжение перенесённой строки печатается без номера — `-`.
                "rows" => {
                    let rows = shell.editor_row_list();
                    for (index, (line, text)) in rows.iter().enumerate() {
                        match line {
                            Some(line) => {
                                let _ = writeln!(out, "{:>2}\t{line}\t{text}", index + 1);
                            }
                            None => {
                                let _ = writeln!(out, "{:>2}\t-\t{text}", index + 1);
                            }
                        }
                    }
                    Outcome::Done
                }
                // Мышь в тексте правки — та же дверь, что у окна (`FM-49`, `FM-59`):
                // `1` клик — каретка, `2` — слово, `3` — строка; номер строки окна
                // один к одному с `editor rows`.
                "click" => {
                    let mut parts = arg.split_whitespace();
                    // Строка — с единицы, как у `click left|right <строка>` панелей
                    // и у номеров в `view rows`/`editor rows`; модель ждёт с нуля.
                    let row = parts.next().and_then(|row| row.parse::<usize>().ok());
                    let col = parts
                        .next()
                        .and_then(|col| col.parse::<usize>().ok())
                        .unwrap_or(0);
                    let clicks = parts
                        .next()
                        .and_then(|clicks| clicks.parse::<usize>().ok())
                        .unwrap_or(1);
                    match row {
                        Some(row) if row >= 1 => {
                            shell.editor_pointer_click(row - 1, col, clicks)
                        }
                        _ => Outcome::Error(
                            "usage: editor click <строка с 1> [колонка] [кликов]".to_string(),
                        ),
                    }
                }
                // Протяжка мышью: каретка за точкой, якорь на месте нажатия.
                "drag" => {
                    let mut parts = arg.split_whitespace();
                    let row = parts.next().and_then(|row| row.parse::<usize>().ok());
                    let col = parts
                        .next()
                        .and_then(|col| col.parse::<usize>().ok())
                        .unwrap_or(0);
                    match row {
                        Some(row) if row >= 1 => shell.editor_pointer_drag(row - 1, col),
                        _ => Outcome::Error(
                            "usage: editor drag <строка с 1> [колонка]".to_string(),
                        ),
                    }
                }
                // Отпустили кнопку: протяжка кончилась у того окна, где она шла (`FM-49`, п. 3).
                "drag-end" => {
                    let was = shell.text_drag_end();
                    if was {
                        Outcome::Done
                    } else {
                        Outcome::Error("not-dragging".to_string())
                    }
                }
                // Протяжка ушла за край окна: прокрутить на строку и дотянуть выделение.
                "auto-scroll" => match arg {
                    "up" => shell.editor_auto_scroll(-1),
                    "down" => shell.editor_auto_scroll(1),
                    other => Outcome::Error(format!("usage: editor auto-scroll up|down (не {other})")),
                },
                // Пара скобок под кареткой: строки и колонки обеих — то, что красит окно
                // (`FM-49`, п. 5). `none` — пары нет, это не ошибка.
                "pair" => {
                    match shell.editor_bracket_pair() {
                        Some(((row1, col1), (row2, col2))) => {
                            let _ = writeln!(out, "{row1} {col1} {row2} {col2}");
                        }
                        None => {
                            let _ = writeln!(out, "none");
                        }
                    }
                    Outcome::Done
                }
                // Уровни вложенности видимых строк — направляющие отступов в поле текста.
                "indent" => {
                    let levels = shell.editor_indent_levels();
                    let text = levels
                        .iter()
                        .map(|level| level.to_string())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let _ = writeln!(out, "{text}");
                    Outcome::Done
                }
                // Цвет палитры по номеру: открыть диалог замены всех вхождений — то же,
                // что клик по строке палитры HEX в окне.
                "pick" => match arg.parse::<usize>() {
                    Ok(index) => shell.editor_pick_color(index),
                    Err(_) => Outcome::Error(format!("bad-color-index: {arg}")),
                },
                // Отказ — той же формы, что у `view`: агент видит, что можно.
                _ => Outcome::Error(
                    "usage: editor [reload|reload-force|save|save-as <путь>|overwrite|goto <строка>|cols <знаков>|left|right [знаков]|specials on|off|toggle|scroll up|down [строк]|<доля 0…1>|encoding <метка>|encoding-next|eol <метка>|toggle-eol|copy|cut|paste|select all|clear|readonly on|off|toggle|ignore-change|watch|rows|click <строка> [колонка] [кликов]|drag <строка> [колонка]|drag-end|auto-scroll up|down|pair|indent|pick <номер цвета>|toolbar [press <id>]|menu [open <номер>|close|раздел <номер>]|new|step-file <next|prev>]"
                        .to_string(),
                ),
            };
            report(&mut out, outcome);
        }
        "edit" => match rest {
            "" => {
                let _ = write!(out, "{}", shell.render_editor());
            }
            // Режим окна замены (`FM-67`): без аргумента печатает, с аргументом переключает —
            // как `verify` у копии. Глагол один, чтобы агент не держал в голове два имени.
            "replace-regex" => {
                let _ = writeln!(out, "replace-regex: {}", shell.editor_replace_regex_text());
            }
            "save" => report(&mut out, shell.editor_save()),
            "close" => report(&mut out, shell.editor_close()),
            // Буфер обмена правки: те же двери, что `Ctrl+C`/`Ctrl+X`/`Ctrl+V`
            // и `Ctrl+A` в окне. Без выделения — `error: nothing-selected`.
            "copy" => report(&mut out, shell.editor_copy()),
            "cut" => report(&mut out, shell.editor_cut()),
            "paste" => report(&mut out, shell.editor_paste()),
            "select all" => report(&mut out, shell.editor_select_all()),
            "select clear" => report(&mut out, shell.editor_clear_selection()),
            // Поиск и замена — те же двери, что у `Ctrl+F`/`F3`/`Ctrl+Shift+F`.
            "next" => report(&mut out, shell.editor_next_match(1)),
            "prev" => report(&mut out, shell.editor_next_match(-1)),
            other => {
                if let Some(arg) = other.strip_prefix("replace-regex ") {
                    let arg = arg.trim();
                    if matches!(arg, "toggle" | "on" | "off" | "да" | "нет") {
                        report(&mut out, shell.editor_replace_regex_mode(arg));
                    } else if let Some((pattern, template)) = arg.split_once(' ') {
                        // Образец отделён первым пробелом; оставшаяся строка может содержать пробелы.
                        report(
                            &mut out,
                            shell.editor_replace_regex(pattern.trim(), template, false),
                        );
                    } else {
                        let _ = writeln!(
                            out,
                            "error: usage: edit replace-regex <выражение> <образец>"
                        );
                    }
                } else if let Some(pattern) = other.strip_prefix("regex-count ") {
                    // Сколько замен сделает выражение — без правки (`FM-67`). Битое выражение —
                    // ошибка словами, а не `matches: 0`.
                    match shell.editor_regex_count(pattern.trim()) {
                        Some(count) => {
                            let _ = writeln!(out, "matches: {count}");
                        }
                        None => {
                            let _ = writeln!(out, "error: bad-regex");
                        }
                    }
                } else if let Some(path) = other.strip_prefix("open ") {
                    let outcome = shell.open_edit_path_background(Path::new(path.trim()));
                    match outcome {
                        Outcome::Queued(id) if shell.is_pending_editor_open_job(id) => report(
                            &mut out,
                            shell.wait_editor_open_job(id, std::time::Duration::from_secs(30)),
                        ),
                        other => report(&mut out, other),
                    }
                } else if let Some(text) = other.strip_prefix("type ") {
                    report(&mut out, shell.editor_type(text));
                } else if let Some(query) = other.strip_prefix("search ") {
                    report(&mut out, shell.editor_search(query.trim()));
                } else if let Some(rest) = other.strip_prefix("replace ") {
                    match rest.split_once(' ') {
                        Some((find, replace)) => {
                            report(&mut out, shell.editor_replace(find.trim(), replace.trim()));
                        }
                        None => {
                            let _ = writeln!(out, "error: usage: edit replace <найти> <на что>");
                        }
                    }
                } else {
                    let _ = writeln!(
                        out,
                        "error: usage: edit [open <путь>|type <текст>|search <текст>|next|prev|regex-count <выражение>|replace-regex <выражение> <образец>|replace <найти> <на что>|save|close|copy|cut|paste|select all|select clear]"
                    );
                }
            }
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
                // Ширина окна просмотра: от неё зависит перенос (`FM-45`).
                "cols" => {
                    let outcome = match arg.parse::<usize>() {
                        Ok(cols) => {
                            shell.set_text_cols(tn_core::winmenu::WindowKind::Viewer, Some(cols));
                            Outcome::Done
                        }
                        Err(_) => Outcome::Error(format!("bad-cols: {arg}")),
                    };
                    report(&mut out, outcome);
                }
                // Сдвиг по горизонтали: то же, что `Alt+←`/`Alt+→` в окне. При переносе — отказ
                // `wrap-on`: строка уже сломана по краю.
                "left" | "right" => {
                    let step = arg
                        .parse::<isize>()
                        .map(|step| step.abs().max(1))
                        .unwrap_or(4);
                    let delta = if sub == "left" { -step } else { step };
                    report(&mut out, shell.viewer_shift_horizontal(delta));
                }
                "reload" => report(&mut out, shell.viewer_reload()),
                // Явный опрос отпечатка: тест и агент не ждут `WATCH_EVERY`.
                "watch" => {
                    shell.watch_viewer_now();
                    report(&mut out, Outcome::Done);
                }
                // Строка или смещение: в hex-виде поле принимает `0x1A40`.
                // Разбор тот же, что у `Ctrl+G` и у правки (`FM-48`).
                "goto" => report(
                    &mut out,
                    shell.goto_text(tn_core::winmenu::WindowKind::Viewer, arg),
                ),
                // «Игнорировать» в баннере внешней правки — без окна (`FM-48`):
                // метка на диске становится точкой отсчёта, баннер гаснет.
                "ignore-change" => report(&mut out, shell.viewer_ignore_external_change()),
                // К заголовку разметки: номер из `view outline` или часть
                // названия. Оглавление без аргумента печатается выше.
                "heading" => report(&mut out, shell.viewer_goto_heading(arg)),
                // Оглавление и статистика: то же, что `Ctrl+J` и подпись
                // «Вид → Статистика» в окне.
                "outline" => {
                    let _ = write!(out, "{}", shell.viewer_outline_text());
                    report(&mut out, Outcome::Done);
                }
                // Оглавление колонкой (`FM-49`, п. 9): то же состояние, что у кнопки в шапке
                // окна. Без слова — переключить, со словом — поставить явно.
                "outline-column" => {
                    let outcome = match arg {
                        "" | "toggle" => shell.toggle_outline_column(),
                        "on" => shell.viewer_outline_column_set(true),
                        "off" => shell.viewer_outline_column_set(false),
                        _ => Outcome::Error(
                            "usage: view outline-column [on|off|toggle]".to_string(),
                        ),
                    };
                    report(&mut out, outcome);
                }
                "stats" => {
                    let _ = writeln!(out, "{}", shell.viewer_stats_text());
                    report(&mut out, Outcome::Done);
                }
                // Справка окна: шпаргалка по Markdown или клавиши окон.
                // Открывается в этом же окне, `Esc` возвращает файл.
                "help" => {
                    let id = if arg.is_empty() { "markdown" } else { arg };
                    match tn_core::help::Sheet::parse(id) {
                        Some(sheet) => report(&mut out, shell.open_sheet(sheet)),
                        None => {
                            report(&mut out, Outcome::Error(format!("unknown-sheet: {id}")))
                        }
                    }
                }
                // Соседи по каталогу: `Ctrl+N`/`Ctrl+P` в окне.
                "next-file" => report(&mut out, shell.viewer_step_file(1)),
                "prev-file" => report(&mut out, shell.viewer_step_file(-1)),
                // `tail -f`: дочитывать хвост растущего файла. `tick` — один
                // шаг без ожидания кадра, чтобы это проверялось тестом.
                "follow" => match arg {
                    "on" => report(&mut out, shell.viewer_set_follow(true)),
                    "off" => report(&mut out, shell.viewer_set_follow(false)),
                    "toggle" | "" => report(&mut out, shell.viewer_toggle_follow()),
                    "tick" => report(
                        &mut out,
                        if shell.viewer_follow_tick() {
                            Outcome::Done
                        } else {
                            Outcome::Error("nothing-new".to_string())
                        },
                    ),
                    other => {
                        let _ = writeln!(out, "error: bad-follow: {other}");
                    }
                },
                // Пункт меню окна: раздел по имени и номер пункта в разделе.
                "menu" => {
                    let mut parts = arg.split_whitespace();
                    let section = parts.next().unwrap_or("");
                    let index = parts.next().and_then(|index| index.parse::<usize>().ok());
                    let outcome = match (section, index) {
                        ("", _) => {
                            let _ = write!(
                                out,
                                "{}",
                                shell.window_menu_text(tn_core::winmenu::WindowKind::Viewer)
                            );
                            Outcome::Done
                        }
                        ("open", Some(number)) => shell
                            .window_menu_open_section(
                                tn_core::winmenu::WindowKind::Viewer,
                                number,
                            ),
                        ("open", None) => {
                            Outcome::Error("usage: view menu open <номер>".to_string())
                        }
                        // Свернуть раскрывашку окна: то же, что `Esc` или `F10` в окне просмотра.
                        ("close", _) => shell.window_menu_close(tn_core::winmenu::WindowKind::Viewer),
                        (section, Some(index)) => shell.window_menu_choose(
                            tn_core::winmenu::WindowKind::Viewer,
                            section,
                            index,
                        ),
                        _ => Outcome::Error(
                            "usage: view menu [open <номер>|close|«раздел» <номер>]".to_string(),
                        ),
                    };
                    report(&mut out, outcome);
                }
                "ansi" => match arg {
                    "on" => report(&mut out, shell.viewer_set_ansi(true)),
                    "off" => report(&mut out, shell.viewer_set_ansi(false)),
                    "toggle" | "" => report(&mut out, shell.viewer_toggle_ansi()),
                    other => {
                        let _ = writeln!(out, "error: bad-ansi: {other}");
                    }
                },
                // Кодировка просмотра по выбору (`auto` — автоопределение; иначе подпись `tn_fs`,
                // например `Windows-1251`). Без аргумента — какая сейчас и кто её выбрал.
                "encoding" => {
                    if arg.is_empty() {
                        let current = shell
                            .viewer()
                            .map(|viewer| viewer.encoding().label().to_string())
                            .unwrap_or_else(|| "-".to_string());
                        let chosen = shell
                            .viewer_chosen_encoding()
                            .map(|encoding| encoding.label().to_string())
                            .unwrap_or_else(|| "auto".to_string());
                        let _ = writeln!(out, "encoding: {current} · выбрано: {chosen}");
                        report(&mut out, Outcome::Done);
                    } else if arg == "list" {
                        // «Другая кодировка» — список всех декодеров (диалог выбора).
                        report(&mut out, shell.open_encoding_list());
                    } else {
                        report(&mut out, shell.viewer_set_encoding(arg));
                    }
                }
                // Вид показа — режимы Lister «Вид → 1…5»: `text`, `binary`, `hex`, `image`, `html`;
                // `auto` — как определила модель. Без аргумента — какой сейчас.
                "mode" => {
                    if arg.is_empty() {
                        let current = shell.viewer_mode();
                        let _ = writeln!(
                            out,
                            "mode: {} · {}",
                            current.id(),
                            current.label()
                        );
                        report(&mut out, Outcome::Done);
                    } else {
                        report(&mut out, shell.viewer_set_mode(arg));
                    }
                }
                // «Копировать как текст»: выделение, а без него — показанный текст
                // (без сессии — `no-clipboard`).
                "copy" => report(&mut out, shell.viewer_copy_text()),
                // Каретка просмотра (`F6`, как в Lister): без неё выделять нечего.
                // Бумага окон `F3`/`F4` (`FM-50`): без слова — по кругу, как клавиша.
                "paper" => {
                    let outcome = match arg {
                        "" => shell.cycle_text_paper(),
                        name => match tn_core::textwin::TextPaper::parse(name) {
                            Some(paper) => shell.set_text_paper(paper),
                            None => Outcome::Error(format!(
                                "usage: view paper [system|dark|light] (не {name})"
                            )),
                        },
                    };
                    report(&mut out, outcome);
                }
                // Режим чтения: узкая колонка и воздух (`F11` в окне).
                "reading" => match arg {
                    "on" => report(&mut out, shell.set_reading_mode(true)),
                    "off" => report(&mut out, shell.set_reading_mode(false)),
                    "" | "toggle" => report(&mut out, shell.toggle_reading_mode()),
                    other => {
                        let _ = writeln!(out, "error: usage: view reading on|off|toggle (не {other})");
                    }
                },
                "cursor" => match arg {
                    "on" => report(&mut out, shell.viewer_set_cursor(true)),
                    "off" => report(&mut out, shell.viewer_set_cursor(false)),
                    "toggle" | "" => report(&mut out, shell.viewer_toggle_cursor()),
                    other => {
                        let _ = writeln!(out, "error: bad-cursor: {other}");
                    }
                },
                // Выделение: `all` — весь текст (`Ctrl+A`), `clear` — снять (`Esc`).
                "select" => match arg {
                    "all" | "" => report(&mut out, shell.viewer_select_all()),
                    "clear" => report(&mut out, shell.viewer_clear_selection()),
                    other => {
                        let _ = writeln!(out, "error: bad-select: {other}");
                    }
                },
                // «Переключить файл»: список просмотренных (открытый диалог — `dialog pick N`, `dialog ok`).
                "switch-file" => report(&mut out, shell.viewer_switch_file()),
                // «Сохранить как…»: без аргумента — диалог пути, с путём — запись сразу.
                "save" if arg.is_empty() => report(&mut out, shell.open_save_view_as()),
                // Путь берётся из `arg` целиком: в нём бывают пробелы.
                "save-as" if !arg.is_empty() => {
                    report(&mut out, shell.viewer_save_as(Path::new(arg)))
                }
                // Разметка Markdown ↔ исходник; у обычного текста переключать нечего.
                "raw" => match arg {
                    "on" => report(&mut out, shell.viewer_set_raw(true)),
                    "off" => report(&mut out, shell.viewer_set_raw(false)),
                    "toggle" | "" => report(&mut out, shell.viewer_toggle_raw()),
                    other => {
                        let _ = writeln!(out, "error: bad-raw: {other}");
                    }
                },
                // Показ невидимых символов — то же состояние модели, что у правки (`F4-19`).
                "specials" => match arg {
                    "on" => report(&mut out, shell.specials_set(true)),
                    "off" => report(&mut out, shell.specials_set(false)),
                    "toggle" | "" => report(&mut out, shell.specials_toggle()),
                    other => {
                        let _ = writeln!(out, "error: bad-specials: {other}");
                    }
                },
                // Видимые строки просмотра с номером строки файла (`FM-59`): у hex —
                // смещение. Продолжение перенесённой строки и служебные строки — `-`.
                "rows" => {
                    let rows = shell.viewer_row_list();
                    for (index, (line, text)) in rows.iter().enumerate() {
                        match line {
                            Some(line) => {
                                let _ = writeln!(out, "{:>2}\t{line}\t{text}", index + 1);
                            }
                            None => {
                                let _ = writeln!(out, "{:>2}\t-\t{text}", index + 1);
                            }
                        }
                    }
                }
                // Мышь в тексте просмотра — одна дверь с окном (`FM-49`, `FM-59`):
                // `1` клик — каретка, `2` — слово (его вхождения видны в `state.viewer.word`),
                // `3` — логическая строка. При включённом переносе отказ `wrap-on`, как у окна.
                "click" => {
                    let mut parts = arg.split_whitespace();
                    // Строка — с единицы, как у `click left|right <строка>` и `view rows`.
                    let row = parts.next().and_then(|row| row.parse::<usize>().ok());
                    let col = parts
                        .next()
                        .and_then(|col| col.parse::<usize>().ok())
                        .unwrap_or(0);
                    let clicks = parts
                        .next()
                        .and_then(|clicks| clicks.parse::<usize>().ok())
                        .unwrap_or(1);
                    report(
                        &mut out,
                        match row {
                            Some(row) if row >= 1 => {
                                shell.viewer_pointer_click(row - 1, col, clicks)
                            }
                            _ => Outcome::Error(
                                "usage: view click <строка с 1> [колонка] [кликов]".to_string(),
                            ),
                        },
                    );
                }
                "drag" => {
                    let mut parts = arg.split_whitespace();
                    let row = parts.next().and_then(|row| row.parse::<usize>().ok());
                    let col = parts
                        .next()
                        .and_then(|col| col.parse::<usize>().ok())
                        .unwrap_or(0);
                    report(
                        &mut out,
                        match row {
                            Some(row) if row >= 1 => shell.viewer_pointer_drag(row - 1, col),
                            _ => Outcome::Error(
                                "usage: view drag <строка с 1> [колонка]".to_string(),
                            ),
                        },
                    );
                }
                "drag-end" => {
                    let was = shell.text_drag_end();
                    report(
                        &mut out,
                        if was {
                            Outcome::Done
                        } else {
                            Outcome::Error("not-dragging".to_string())
                        },
                    );
                }
                // Листание просмотра: у окна это колесо и полоса. Строки — как у правки,
                // доля 0…1 — как у полосы; без этого мышью и `key` достигалось,
                // а текстом проверить было нельзя.
                "scroll" => {
                    let mut parts = arg.split_whitespace();
                    let direction = parts.next().unwrap_or("");
                    let count = parts
                        .next()
                        .and_then(|count| count.parse::<isize>().ok())
                        .map_or(3, |count| count.abs().max(1));
                    report(
                        &mut out,
                        match direction {
                            "up" => shell.viewer_scroll(-count),
                            "down" => shell.viewer_scroll(count),
                            share => match share.parse::<f64>() {
                                Ok(fraction) if (0.0..=1.0).contains(&fraction) => {
                                    shell.viewer_scroll_fraction(fraction)
                                }
                                _ => Outcome::Error(format!("bad-scroll: {share}")),
                            },
                        },
                    );
                }
                "auto-scroll" => report(
                    &mut out,
                    match arg {
                        "up" => shell.viewer_auto_scroll(-1),
                        "down" => shell.viewer_auto_scroll(1),
                        other => Outcome::Error(format!("usage: view auto-scroll up|down (не {other})")),
                    },
                ),
                // Путь и запрос берутся из `arg`: в них бывают пробелы.
                "open" if !arg.is_empty() => {
                    report(&mut out, shell.open_view_path(Path::new(arg)))
                }
                "search" if !arg.is_empty() => report(&mut out, shell.viewer_search(arg)),
                _ => report(
                    &mut out,
                    Outcome::Error(
                        "usage: view [open <путь>|close|next|prev|problem|next-file|prev-file|goto <строка>|heading <номер|текст>|outline|outline-column [on|off|toggle]|paper [system|dark|light]|reading on|off|toggle|stats|search <текст>|help [markdown|keys]|encoding [имя|auto]|mode [auto|text|binary|hex|image|html]|specials on|off|toggle|copy|switch-file|save|save-as <путь>|ansi on|off|toggle|raw on|off|toggle|reload|follow on|off|toggle|watch|rows|click <строка> [колонка] [кликов]|drag <строка> [колонка]|drag-end|scroll up|down [строк]|<доля>|auto-scroll up|down|menu [open <номер>|раздел <номер>]]"
                            .to_string(),
                    ),
                ),
            }
        }

        _ => return None,
    }
    Some(Control::Continue)
}

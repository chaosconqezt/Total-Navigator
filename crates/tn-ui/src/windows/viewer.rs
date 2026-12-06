use super::*;
use crate::gui::wheel_rows_accumulated;
use crate::titlebar::title_bar;

/// Раздел меню окна, из которого собирается меню правой кнопки.
/// Подписи и клавиши берутся из модели — окно своих строк не пишет.
const VIEWER_CONTEXT_SECTION: &str = "edit";

pub struct ViewerWindow {
    pub(super) root: gpui_kit::Entity<NavigatorRoot>,
    focus: FocusHandle,
    focus_initialized: bool,
    scroll_pointer: ScrollPointer,
    wheel_remainder: f32,
    /// Границы видимого поля текста: по ним решается, вышла ли протяжка за край
    /// Своих чисел окно не выдумывает — только измеряет.
    pub(super) body: ScrollPointer,
    /// Смена модели (поиск, прокрутка из другого окна, вотчер) обязана дойти до
    /// этого окна: чтение `Entity` в `render` само подписки не создаёт.
    _root_changes: gpui_kit::Subscription,
    /// Строка поиска в окне: `Ctrl+F` открывает, `Esc` закрывает, `Enter` ищет.
    /// `Some` — полоса видна и забирает буквы себе, иначе они уходили бы в
    /// привязки (`n` листало бы совпадения вместо того, чтобы печататься).
    pub(super) search: Option<String>,
    /// Меню по правой кнопке строки — из «Правки» меню окна.
    context_menu: Option<TextMenu>,
    /// Где отрисованы названия разделов меню (`x` в координатах окна): по ним раскрывашка
    /// встаёт под своим названием — так же, как меню панелей (`NavigatorRoot::section_x`).
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
    title: String,
    /// Активность окна: полоса заголовка различает фокус, а кадр при его смене
    /// сам не приходит.
    _activation: gpui_kit::Subscription,
}

impl ViewerWindow {
    pub(super) fn new(
        root: gpui_kit::Entity<NavigatorRoot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let root_changes = cx.observe(&root, |_, _, cx| cx.notify());
        let activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        // Крестик окна — это тоже «закрыть просмотр», а не оставить модель
        // смотреть в пустоту. `Esc` проходит тот же путь, что и клавиша.
        let closing = root.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            // Модель закрываем отложенно: обработчик платформы не должен
            // обновлять `NavigatorRoot` в момент, когда тот уже обновляется.
            let closing = closing.clone();
            cx.defer(move |cx| {
                closing.update(cx, |root, cx| {
                    root.close_viewer();
                    cx.notify();
                });
            });
            true
        });
        Self {
            root,
            focus,
            focus_initialized: false,
            scroll_pointer: ScrollPointer::default(),
            wheel_remainder: 0.0,
            body: ScrollPointer::default(),
            _root_changes: root_changes,
            search: None,
            context_menu: None,
            section_x: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            title: String::new(),
            _activation: activation,
        }
    }

    /// Искать набранное: пустая строка — не ошибка, а «ещё ничего не ввели».
    fn search_now(&mut self, cx: &mut Context<Self>) {
        let query = self.search.clone().unwrap_or_default();
        if query.is_empty() {
            self.root.update(cx, |root, cx| {
                root.viewer_search("");
                cx.notify();
            });
            cx.notify();
            return;
        }
        self.root.update(cx, |root, cx| {
            root.viewer_search(&query);
            cx.notify();
        });
        cx.notify();
    }

    /// `F3`/`Shift+F3` из строки поиска: следующее и предыдущее совпадение.
    fn search_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.viewer_next_match(delta);
            cx.notify();
        });
        cx.notify();
    }

    /// Зум текста: шаг считает модель (`tn-shell`), окно только просит. Так `Ctrl+колесо`, `Ctrl+=` и
    /// `zoom_in` из протокола — одно число: раньше окно двигало кегль у себя, а `state` о нём не знал.
    fn zoom_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.zoom_by(delta);
            cx.notify();
        });
        cx.notify();
    }

    /// Перенос длинных строк: `Alt+Z`, кнопка «перенос» и протокол — одно действие.
    fn wrap_toggle(&mut self, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.wrap_toggle();
            cx.notify();
        });
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let kind = tn_core::winmenu::WindowKind::Viewer;
        // Попап по правой кнопке — верхний слой окна: пока он открыт, `Esc` и стрелки ведут
        // его, а не текст (`I20`, как у меню окна).
        if self.context_menu.is_some() {
            let (lines, chords) = text_menu_lines(kind, VIEWER_CONTEXT_SECTION, 0);
            let key = event.keystroke.key.to_lowercase();
            let handled = text_menu_key(&mut self.context_menu, &key, lines.len());
            // `Enter` — выбранный пункт: та же дверь, что у клавиши пункта.
            if key == "enter" {
                if let Some(menu) = self.context_menu.take() {
                    if let Some(chord) = chords.get(menu.selected).copied() {
                        self.root.update(cx, |root, cx| {
                            root.send_key_in(kind, chord);
                            cx.notify();
                        });
                    }
                    cx.notify();
                    return;
                }
            }
            if handled {
                cx.notify();
                return;
            }
            // Остальные клавиши попап забирает себе: `n` и прочие не должны
            // действовать за открытым меню.
            cx.notify();
            return;
        }
        let (overlay_open, text_entry) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            let own_dialog = shell.dialog().is_some()
                && shell.dialog_owner() == tn_shell::DialogOwner::Window(kind);
            let text_entry = own_dialog;
            let overlay_open = text_entry || shell.window_menu_is_open(kind);
            (overlay_open, text_entry)
        };
        if overlay_open && window.has_focused_input(cx) {
            // GPUI Kit Input owns normal editing. The window routes only Escape so the
            // modal shell can close without duplicating text/caret commands.
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                self.root.update(cx, |root, cx| {
                    root.send_key_in(kind, "escape");
                    cx.notify();
                });
            }
            return;
        }
        if overlay_open {
            let chord = chord_text(Press::new(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
            ));
            let menu_runs_search = chord.as_deref() == Some("enter") && {
                let root = self.root.read(cx);
                let shell = root.shell();
                shell.window_menu_is_open(kind)
                    && shell.window_menu_item(kind).is_some_and(|item| {
                        matches!(
                            tn_core::winmenu::menus(kind)[shell.window_menu_section(kind)]
                                .entries
                                .get(item),
                            Some(tn_core::winmenu::WindowEntry::Key { label: "Поиск…" | "Найти…", .. })
                        )
                    })
            };
            if menu_runs_search {
                self.root.update(cx, |root, cx| {
                    root.window_menu_close(kind);
                    cx.notify();
                });
                self.root.update(cx, |root, cx| {
                    root.viewer_search("");
                    cx.notify();
                });
                self.search = Some(String::new());
                cx.notify();
                return;
            }
            let text = crate::input::layered_key_text(
                Press::new(
                    &event.keystroke.key,
                    modifiers.control,
                    modifiers.alt,
                    modifiers.shift,
                ),
                modifiers.platform,
                event.keystroke.key_char.as_deref(),
                text_entry,
            );
            if let Some(text) = text {
                self.root.update(cx, |root, cx| {
                    root.send_key_in(kind, &text);
                    cx.notify();
                });
            }
            return;
        }
        let text = chord_text(Press::new(
            &event.keystroke.key,
            modifiers.control,
            modifiers.alt,
            modifiers.shift,
        ));
        // Всё — модели, включая кегль и перенос: там же, где протокол, живут
        // стрелки, страницы, поиск, `F8` по ошибкам, `Ctrl+=` и `Alt+Z`. Окно
        // ничего не решает само — иначе клавиша и протокол расходились бы.
        // Открытая строка поиска забирает клавиши себе. Пунктуация может не иметь имени
        // привязки, но всё равно является вводом: не отбрасываем её до этой ветки.
        if self.search.is_some() {
            let find_shortcut = text.as_deref().is_some_and(|text| {
                self.root.read(cx).shell().shortcut_matches(Command::FindText, text)
            });
            match text.as_deref() {
                Some("escape") => {
                    self.search = None;
                    cx.notify();
                }
                _ if find_shortcut => {
                    self.search = None;
                    cx.notify();
                }
                Some("enter") => self.search_now(cx),
                Some("f3") => self.search_step(1, cx),
                Some("shift-f3") => self.search_step(-1, cx),
                Some("space") => {
                    if let Some(query) = self.search.as_mut() {
                        query.push(' ');
                    }
                    self.search_now(cx);
                }
                Some("backspace") => {
                    if let Some(query) = self.search.as_mut() {
                        query.pop();
                    }
                    self.search_now(cx);
                }
                _ => {
                    // Команды самого окна остаются доступны при открытой полосе поиска.
                    if matches!(text.as_deref(), Some("f5" | "f8" | "f10" | "f11" | "alt-z")) {
                        if let Some(chord) = text.as_deref() {
                            self.root.update(cx, |root, cx| {
                                root.send_key_in(tn_core::winmenu::WindowKind::Viewer, chord);
                                cx.notify();
                            });
                        }
                        cx.notify();
                        return;
                    }
                    // Остальные `Ctrl`/`Alt` сочетания не являются набором в поле.
                    if modifiers.control || modifiers.alt || modifiers.platform {
                        return;
                    }
                    if let Some(ch) = layout_char(
                        &event.keystroke.key,
                        event.keystroke.key_char.as_deref(),
                        modifiers.shift,
                    ) {
                        if let Some(query) = self.search.as_mut() {
                            query.push(ch);
                        }
                        self.search_now(cx);
                    }
                }
            }
            return;
        }
        let Some(text) = text else { return };
        let find_shortcut = self
            .root
            .read(cx)
            .shell()
            .shortcut_matches(Command::FindText, &text);
        if find_shortcut {
            self.root.update(cx, |root, cx| {
                root.viewer_search("");
                cx.notify();
            });
            self.search = Some(String::new());
            cx.notify();
            return;
        }
        let closed = self.root.update(cx, |root, cx| {
            // Клавиша идёт в это окно: `press` увёл бы её в правку под ним.
            root.send_key_in(tn_core::winmenu::WindowKind::Viewer, &text);
            // Главное окно тоже должно узнать: иначе оно прорисует
            // панели со старым состоянием и не уберёт нашу ручку.
            cx.notify();
            root.shell().viewer().is_none()
        });
        if closed {
            window.remove_window();
        } else {
            cx.notify();
        }
    }
}

impl ScrollHost for ViewerWindow {
    fn scroll_pointer(&self) -> &ScrollPointer {
        &self.scroll_pointer
    }

    fn scroll_fraction(&mut self, fraction: f64, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.viewer_scroll_fraction(fraction);
            cx.notify();
        });
        cx.notify();
    }
}

impl Render for ViewerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modal_open = {
            let root = self.root.read(cx);
            let shell = root.shell();
            shell.dialog().is_some()
                && shell.dialog_owner()
                    == tn_shell::DialogOwner::Window(tn_core::winmenu::WindowKind::Viewer)
        };
        if crate::input::should_focus_root(self.focus.is_focused(window), self.focus_initialized, modal_open) {
            window.focus(&self.focus, cx);
        }
        self.focus_initialized |= self.focus.is_focused(window);
        // Бумага и режим чтения — из модели: окно не держит своего фона, иначе
        // `Ctrl+Shift+D` перекрашивал бы его в обход `state`.
        let (paper, reading) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            (shell.text_paper(), shell.reading_mode())
        };
        let palette = window_palette(paper, cx);
        // Моноширинный шрифт сохраняет выравнивание имён строк и текста, как в первой
        // версии. Размер шапки не наследуется от текста.
        let (mono, base) = mono_font(cx);
        // Баннер внешней правки — третья полоса: без её вычета последняя
        // строка файла пряталась бы под баннером.
        let external = self.root.read(cx).shell().viewer_external_change();
        // Кегль и перенос — состояние модели (`tn-shell`): окно их читает, а не
        // держит у себя, иначе протокол и кнопка шапки жили бы в разных числах.
        let (zoom, wrap) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            (Zoom::new(shell.zoom_percent()), shell.wrap_enabled())
        };
        let text_size = px(base * zoom.scale());
        let row_height = px(line_height(zoom, reading));
        let rows_visible = text_rows(window, zoom, external, false, reading);
        // `render` не обновляет модель: высоту окна отдаём отложенным эффектом.
        // Иначе `set_viewer_rows` входит в `NavigatorRoot` прямо из кадра.
        if self.root.read(cx).shell().viewer_capacity() != rows_visible {
            let root = self.root.clone();
            cx.defer(move |cx| {
                root.update(cx, |root, cx| {
                    if root.shell().viewer().is_some() {
                        root.set_viewer_rows(rows_visible);
                        cx.notify();
                    }
                });
            });
        }
        // Меню под заголовком — до чтения модели: у его пунктов свои слушатели,
        // а `root.read` ниже занимает `cx` до конца кадра. Полоса разделов и раскрывашка —
        // общий компонент меню (`dropdown`): подписи, клавиши и `✗` считает модель.
        let radius_control = cx.theme().radius;
        let (active_dialog, dialog_gen, own_dialog) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            (
                shell.dialog().cloned(),
                root.dialog_gen(),
                shell.dialog_owner()
                    == tn_shell::DialogOwner::Window(tn_core::winmenu::WindowKind::Viewer),
            )
        };
        let dialog_open = if own_dialog {
            active_dialog.as_ref().map(|dialog| {
                dialog_layer(dialog, dialog_gen, palette, window, cx, |this: &mut Self, action, cx| {
                    this.root.update(cx, |root, cx| {
                        root.apply_dialog_action(action);
                        cx.notify();
                    });
                    cx.notify();
                })
            })
        } else {
            None
        };
        // Заголовок окна — **имя файла**, а не путь со сведениями: путь целиком живёт в
        // шапке окна, а в заголовке он занимал всю правую часть и выдавливал кнопки окна
        // за край (человек увидел это первым кадром на живой машине).
        let window_name = {
            let root = self.root.read(cx);
            root.shell()
                .text_window_title(tn_core::winmenu::WindowKind::Viewer)
                .unwrap_or_else(|| "просмотр".to_string())
        };
        let menu_bar_visible = !reading
            || self
                .root
                .read(cx)
                .shell()
                .window_menu_is_open(tn_core::winmenu::WindowKind::Viewer);
        let (menu_bar, menu_open) = {
            let state = WindowMenuState::read(
                tn_core::winmenu::WindowKind::Viewer,
                self.root.read(cx).shell(),
            );
            window_menu(
                &state,
                palette,
                window,
                menu_bar_visible,
                std::rc::Rc::clone(&self.section_x),
                cx,
            )
        };
        // Меню по правой кнопке — тем же компонентом, что меню
        // окна и панелей, поэтому сетка строк и рамка у них одна.
        let context_layer: Option<gpui_kit::Div> = self.context_menu.map(|menu| {
            let (lines, chords) = text_menu_lines(
                tn_core::winmenu::WindowKind::Viewer,
                VIEWER_CONTEXT_SECTION,
                menu.selected,
            );
            text_menu_layer(
                lines,
                menu.at,
                palette,
                if menu_bar_visible {
                    f32::from(TITLE_BAR_HEIGHT)
                } else {
                    0.0
                },
                window,
                cx,
                |this: &mut Self, item, cx| {
                    if let Some(menu) = this.context_menu.as_mut() {
                        menu.selected = item;
                    }
                    cx.notify();
                },
                move |this: &mut Self, item, _window, cx| {
                    this.context_menu = None;
                    if let Some(chord) = chords.get(item).copied() {
                        this.root.update(cx, |root, cx| {
                            root.send_key_in(tn_core::winmenu::WindowKind::Viewer, chord);
                            cx.notify();
                        });
                    }
                    cx.notify();
                },
                |this: &mut Self, cx| {
                    this.context_menu = None;
                    cx.notify();
                },
            )
        });
        let closing = self.root.clone();
        // Меню окна — в полосе заголовка темы, как у главного окна; в режиме чтения его
        // нет, остаётся только имя.
        let titlebar = title_bar(
            palette,
            window,
            window_name,
            menu_bar_visible.then(|| menu_bar.into_any_element()),
        )
        .on_close_window(move |_, _, cx| {
            // Тот же путь, что `on_window_should_close`: модель закрывает
            // просмотр, а окно убирает `apply_windows`.
            let closing = closing.clone();
            cx.defer(move |cx| {
                closing.update(cx, |root, cx| {
                    root.close_viewer();
                    cx.notify();
                });
            });
        });
        let root = self.root.read(cx);
        let shell = root.shell();
        // Числа поиска считаем сразу, а не внутри `.children(...)`: замыкание утащило бы в себя
        // `shell` (а через него — `cx` на весь кадр), и следующая же цепочка с `cx.listener`
        // получала конфликт заимствования (`gpui-kit` 0.12). Значения копируемые — их и берём.
        let search_counts = shell
            .viewer()
            .map(|viewer| (viewer.matches(), viewer.current_match()))
            .unwrap_or((0, None));
        // Шапка — только имя: строки, размер, кодировка и концы строк живут в футере, иначе одно и то же
        // висело бы в двух местах и полосы окон `F3`/`F4` разошлись бы. У справки (`F1`) пути нет: в шапке
        // её название, иначе «просмотр».
        let file_name = match shell.viewer() {
            Some(viewer) if viewer.builtin().is_some() => viewer.label(),
            Some(viewer) => viewer
                .path()
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "просмотр".to_string()),
            None => "просмотр".to_string(),
        };
        let title = file_name.clone();
        let os_title = format!("{file_name} — Total Navigator — просмотр");
        if os_title != self.title {
            window.set_window_title(&os_title);
            self.title = os_title;
        }
        // Картинка: та же модель сообщает формат и размеры, а окно рисует файл
        // элементами `img` — так `F3` показывает изображение, а не hex-дамп.
        // Строки при этом пустые: содержимое уже показано картинкой.
        let image = shell
            .viewer_image()
            .map(|(path, info)| (path.to_path_buf(), info.clone()));
        let has_markup = shell.viewer_has_markup();
        let raw = shell.viewer_raw_enabled();
        // Колонка оглавления: флаг и заголовки — модели. Заголовки тот же
        // разбор, что у списка `Ctrl+J`: второго кода оглавления нет.
        let outline_column = shell.viewer_outline_column();
        // Заголовки спрашиваем всегда: кнопка в шапке нужна и тогда, когда колонка свёрнута.
        let all_outline_rows = shell.viewer_outline_rows();
        let has_outline = !all_outline_rows.is_empty();
        let outline_rows: Vec<(usize, u8, String)> = if outline_column {
            all_outline_rows
        } else {
            Vec::new()
        };
        // Разметка рисуется **тем же** окном строк, что исходник и текст: строки уже
        // приходят из модели с раскрытыми маркерами и кусками (`markdown::render`), поэтому
        // окну остаётся их нарисовать. Пока разметку отдавали компоненту `TextView`,
        // она жила по своим правилам: заголовки крупнее тела и выделение мышью не работает.
        let markdown_mode = has_markup && !raw;
        let rows = if image.is_some() {
            Vec::new()
        } else {
            shell.viewer_rows()
        };
        // Сдвиг окна по горизонтали (`Alt+←`/`Alt+→`): модель помнит число, окно
        // срезает его с начала строки. При переносе сдвига нет.
        let width_shift = shell
            .viewer()
            .map(|viewer| viewer.hscroll())
            .unwrap_or(0);
        let (position, mode, line_count, scroll) = match shell.viewer() {
            Some(viewer) => (
                (viewer.scroll() + 1).min(viewer.line_count().max(1)),
                if viewer.is_image() {
                    "картинка"
                } else if viewer.binary() {
                    "hex"
                } else if markdown_mode {
                    "разметка"
                } else if viewer.has_markup() {
                    "исходник"
                } else {
                    "текст"
                },
                viewer.line_count(),
                viewer.scroll(),
            ),
            None => (0, "—", 0, 0),
        };
        let hit = shell.viewer().and_then(|viewer| viewer.hit());
        // Каретка (`F6`) и выделение — из модели: те же границы, что у `state.viewer`
        // и у `Ctrl+C`, окно ничего не считает само.
        let selection = shell.viewer_selection();
        let cursor = shell.viewer_cursor();
        // Двойной клик дал слово — модель посчитала его вхождения по всему файлу
        // (`match_positions`), окно красит те, что попадают в строку. Считается не в
        // кадре: слово пересчитывается только при смене слова.
        let word = shell.viewer_word();
        let word_shown = word
            .as_ref()
            .map(|(text, _)| text.chars().count())
            .unwrap_or(0);
        let word_hits: Vec<(usize, usize)> = word.map(|(_, hits)| hits).unwrap_or_default();
        // Риски на треке: строки совпадений без повторов — их считает модель.
        let track_marks: Vec<(usize, Hsla)> = shell
            .viewer_track_lines()
            .into_iter()
            .map(|line| (line, palette.accent))
            .collect();
        // ANSI первой версии: кнопка есть только там, где в файле есть цвета.
        let ansi = shell.viewer_ansi_enabled();
        let has_ansi = shell.viewer_has_ansi();
        // Ширина глифа берётся из текущего моноширинного шрифта и кегля: оценка
        // `0.6 × font_size` расходилась для разных платформ и масштабов.
        let mono_font_id = cx.text_system().resolve_font(&gpui_kit::font(mono.clone()));
        let char_width = window
            .text_system()
            .layout_width(mono_font_id, text_size, 'M')
            .as_f32();
        // Режим уже стоит бейджем в шапке — в футере он не повторяется.
        let position_text = if markdown_mode {
            format!("{line_count} строк")
        } else {
            format!("строка {position} из {line_count}")
        };
        // Футер — сведения о файле: размер, кодировка, концы строк, режим.
        // У картинки вместо строк — формат и разрешение (`ImageInfo::label`).
        let (file_size, encoding_label, eol_label, cut_short) = match shell.viewer() {
            Some(viewer) => (
                tn_core::units::size_text(viewer.bytes()),
                viewer.encoding().label(),
                viewer.line_ending().label(),
                viewer.truncated(),
            ),
            None => (String::new(), "", "", false),
        };
        // Порции футера: каждая живёт своей шириной и может обрезаться, не утаскивая за
        // собой соседние. Порядок один на `F3` и `F4`: место → размер → кодировка → концы
        // строк → режимы.
        // Слово из двойного клика — сюда же, в сведения: «слово foo: 3». Считает модель
        // (`word_label` с обрезкой длинного слова), окно только ставит порцией футера.
        let word_fact = shell.viewer().and_then(|viewer| viewer.word_label());
        let fact_parts: Vec<String> = if let Some((_, info)) = image.as_ref() {
            vec![info.label(), file_size]
        } else if shell.viewer().is_some_and(|viewer| viewer.binary()) {
            vec!["hex".to_string(), position_text.clone(), file_size]
        } else {
            let mut parts = vec![position_text.clone(), file_size, encoding_label.to_string(), eol_label.to_string()];
            if cut_short {
                parts.push("показано начало".to_string());
            }
            if has_ansi && ansi {
                parts.push("ANSI".to_string());
            }
            parts
        };
        // Режим чтения: футер ужимается до одной строки — «строка N из M · 125 %».
        // Части файла (размер, кодировка, концы строк) в этом режиме не нужны: их видно
        // кнопками шапки, а чтению они не помогают.
        let fact_parts: Vec<String> = if reading {
            vec![format!("строка {position} из {line_count} · {} %", zoom.percent())]
        } else {
            // `position_text` уже уехал в части (hex-ветка), поэтому копия: `clone` здесь
            // дешевле, чем держать вторую переменную ради одной строки.
            fact_parts
        };
        // Подпись клавиши — из модели, а не строкой: переназначение `Ctrl+Shift+M`
        // обязано дойти до этой подсказки, а у окна своя карта (`F5` здесь —
        // Перечитывание, а не копия, как в общей карте;.
        let refresh_key = shell.text_window_key(Command::ReloadViewer, "f5");

        let window_border = cx.theme().window_border;
        div()
            .id("viewer-window-body")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .border_1()
            .border_color(window_border)
            .text_color(palette.text)
            .text_body()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            // Правая кнопка в окне — меню у мыши: то же содержимое, что у раздела
            // «Правка» в меню окна, только открывается там, где щёлкнули.
            .on_mouse_down(
                gpui_kit::MouseButton::Right,
                cx.listener(
                    |this, event: &gpui_kit::MouseDownEvent, _window, cx| {
                        this.context_menu = Some(TextMenu::at(
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                        ));
                        cx.notify();
                    },
                ),
            )
            .on_mouse_move(cx.listener(move |this, event: &gpui_kit::MouseMoveEvent, _window, cx| {
                scroll_pointer_move(this, event, line_count, rows_visible, scroll, cx);
            }))
            .on_mouse_up(gpui_kit::MouseButton::Left, cx.listener(|this, _, _window, cx| {
                this.scroll_pointer.grab.set(None);
                // Кнопка отпущена — протяжка кончилась: иначе модель ждала бы движения
                // и прокручивала бы окно мышью без кнопки.
                this.root.update(cx, |root, cx| {
                    root.text_drag_end();
                    cx.notify();
                });
            }))
            // Колесо листает файл так же, как `wheel down 3` в протоколе: строки считает модель, окно только
            // пересылает. С `Ctrl` колесо делает то же, что `Ctrl+±`: кегль текста, а не прокрутка.
            // Разметка листается так же, как текст: строки у обоих режимов одни и те же.
            .on_scroll(
                cx.listener(move |this, event: &gpui_kit::ScrollEvent, _window, cx| {
                    if let Some(delta) = wheel_zoom(event) {
                        this.wheel_remainder = 0.0;
                        this.zoom_by(delta, cx);
                        return;
                    }
                    let rows = wheel_rows_accumulated(
                        event,
                        f32::from(row_height),
                        &mut this.wheel_remainder,
                    );
                    if rows == 0 {
                        return;
                    }
                    this.root.update(cx, |root, cx| {
                        root.scroll_viewer(rows);
                        cx.notify();
                    });
                    cx.notify();
                }),
            )
            // Заголовок темы: меню слева в самой полосе (как в главном окне и TC),
            // имя — из модели. В режиме чтения меню скрывается и открывается `F10`
            // Поверх окна.
            .child(titlebar)
            // Панель действий окна просмотра: переключатели → действия (без дублирования имени и `×` в обычном режиме).
            .child(
                chrome_bar(palette)
                    .children(reading.then(|| chrome_title(palette, title, false)))
                    .child(
                        theme_toggle_button(
                            "viewer-reading",
                            if reading { "Выйти (F11)" } else { "Читать (F11)" },
                        )
                        .ghost()
                        .selected(reading)
                        .tooltip(tn_core::menu::tooltip("Режим чтения", Some("F11")))
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.root.update(cx, |root, cx| {
                                root.toggle_reading_mode();
                                cx.notify();
                            });
                            cx.notify();
                        })),
                    )
                    // Бумага: подпись — тот же текст, что у пункта меню и `state.text.paper`.
                    .child(
                        theme_toggle_button("viewer-paper", format!("Бумага: {}", paper.label()))
                            .ghost()
                            .tooltip(tn_core::menu::tooltip(
                                tn_core::menu::title(Command::CycleTextPaper),
                                shell
                                    .text_window_key(Command::CycleTextPaper, "ctrl-shift-d")
                                    .as_deref(),
                            ))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.cycle_text_paper();
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .when(!reading, |this| {
                        this.child(div().w(px(1.)).h(px(16.)).mx_1().bg(palette.border))
                            .child(
                                chrome_actions()
                                    .children((image.is_none()).then(|| {
                                        theme_icon_button("viewer-search", IconName::Search)
                                            .ghost()
                                            .tooltip(tn_core::menu::tooltip(
                                                "Найти",
                                                shell.shortcut_label(Command::FindText).as_deref(),
                                            ))
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.viewer_search("");
                                        cx.notify();
                                    });
                                    this.search = Some(String::new());
                                    cx.notify();
                                }))
                            }))
                            // Колонка оглавления: своя кнопка (знак книги), видна только там,
                            // где заголовки вообще есть. Флаг ставит модель — та же дверь, что
                            // у протокола `view outline-column`.
                            .children(has_outline.then(|| {
                                theme_icon_button("viewer-outline", IconName::BookOpen)
                                    .ghost()
                                    .selected(outline_column)
                                    .tooltip(tn_core::menu::tooltip(
                                        if outline_column {
                                            "Оглавление колонкой включено"
                                        } else {
                                            "Оглавление колонкой"
                                        },
                                        None,
                                    ))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.root.update(cx, |root, cx| {
                                            root.viewer_outline_toggle();
                                            cx.notify();
                                        });
                                        cx.notify();
                                    }))
                            }))
                            .children(has_markup.then(|| {
                                theme_toggle_button(
                                    "viewer-raw",
                                    tn_core::menu::bottom_title(Command::ToggleViewerRaw),
                                )
                                .ghost()
                                .selected(raw)
                                .tooltip(tn_core::menu::tooltip(
                                    "Исходник",
                                    shell
                                        .shortcut_label(Command::ToggleViewerRaw)
                                        .as_deref(),
                                ))
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.viewer_toggle_raw();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }))
                            }))
                            .child(
                                theme_toggle_button("viewer-wrap", "Перенос")
                                    .ghost()
                                    .selected(wrap)
                                    .tooltip(tn_core::menu::tooltip(
                                        "Перенос строк",
                                        shell.shortcut_label(Command::ToggleWrap).as_deref(),
                                    ))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.wrap_toggle(cx);
                                    })),
                            )
                            .children(has_ansi.then(|| {
                                theme_toggle_button("viewer-ansi", "ANSI")
                                    .ghost()
                                    .selected(ansi)
                                    .tooltip(tn_core::menu::tooltip(
                                        if ansi {
                                            "Цвета файла включены"
                                        } else {
                                            "Цвета файла выключены"
                                        },
                                        None,
                                    ))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.root.update(cx, |root, cx| {
                                            root.viewer_toggle_ansi();
                                            cx.notify();
                                        });
                                        cx.notify();
                                    }))
                            })),
                    )
                    })
                    .when(!reading, |this| {
                        this.child(div().flex_1())
                            .child(chrome_muted(palette, mode))
                    })
                    .children(reading.then(|| {
                        theme_icon_button("viewer-close-reading", IconName::Close)
                            .ghost()
                            .tooltip(tn_core::menu::tooltip("Закрыть", Some(tn_core::menu::CLOSE_KEY)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let closed = this.root.update(cx, |root, cx| {
                                    root.close_viewer();
                                    cx.notify();
                                    root.shell().viewer().is_none()
                                });
                                if closed {
                                    window.remove_window();
                                }
                            }))
                    })),
            )
            // Файл изменили снаружи: показываем это до `F5`, а не после.
            .children(external.then(|| {
                external_banner(palette).child(
                    theme_button("viewer-reload", "Перечитать")
                        .outline()
                        .tooltip(tn_core::menu::tooltip(
                            "Перечитать с диска",
                            refresh_key.as_deref(),
                        ))
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.root.update(cx, |root, cx| {
                                root.viewer_reload();
                                cx.notify();
                            });
                            cx.notify();
                        })),
                )
            }))
            // Тело окна: строки модели с номером, полосой прокрутки, мышью и выделением.
            // Разметка, исходник и обычный текст идут одним путём — поэтому кегль один,
            // а двойной клик в разметке выделяет слово так же, как в тексте.
            // У картинки текстового тела нет: она занимает окно целиком.
            .children(image.is_none().then(|| {
                {
                    let mut text_column = div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .cursor(CursorStyle::IBeam)
                        .font_family(mono)
                        .text_size(text_size)
                        .line_height(row_height);
                    // Режим чтения: колонка ~80 знаков по центру и воздух по краям.
                    if reading {
                        text_column = text_column
                            .w_full()
                            .max_w(px(READING_WIDTH))
                            .mx_auto()
                            .px_6()
                            .py_4();
                    } else {
                        text_column = text_column.pt_1().px_1().pr_2();
                    }
                    // Границы поля текста: по ним понимаем, что протяжка вышла за край и где начинается строка.
                    let body_measured = std::rc::Rc::clone(&self.body.bounds);
                    let body_origin_x = std::rc::Rc::clone(&self.body.origin_x);
                    text_column = text_column.on_children_prepainted(move |bounds, _window, _cx| {
                        body_measured.set(bounds.first().zip(bounds.last()).map(|(first, last)| {
                            let top = f32::from(first.origin.y);
                            let bottom = f32::from(last.origin.y) + f32::from(last.size.height);
                            (top, (bottom - top).max(0.0))
                        }));
                        body_origin_x.set(bounds.first().map(|bounds| f32::from(bounds.origin.x)));
                    });
                    // Строки собираем сразу: `cx.listener` ниже берёт `cx` на время вызова,
                    // и ленивый итератор утащил бы ссылку в замыкание, а футер снова берёт `cx`.
                    let mut last_row_abs = scroll;
                    text_column = text_column.children(rows.iter().enumerate().map(|(index, row)| {
                        let matched = hit.is_some_and(|line| row.number.trim() == line.to_string());
                        let color = class_color(palette, row.class).unwrap_or(palette.text);
                        // Номер строки в файле: при переносе продолжение строки имеет пустой
                        // номер — наследуем последний разобранный логический номер.
                        let row_abs = if let Ok(n) = row.number.trim().parse::<usize>() {
                            let abs = n.saturating_sub(1);
                            last_row_abs = abs;
                            abs
                        } else if wrap {
                            last_row_abs
                        } else {
                            let abs = scroll + index;
                            last_row_abs = abs;
                            abs
                        };
                        let mut line = div().flex().flex_row().w_full().px_2();
                        if wrap {
                            // Перенос: высота строки свободная, иначе вторая
                            // половина логической строки обрезалась бы.
                            line = line.items_start();
                            // В чтении дополнительный межстрочный воздух уже в `line_height × 1.25`
                            // и наружных отступах колонки; не прибавляем ещё 8 px к каждой строке.
                            if !reading {
                                line = line.py_1();
                            }
                        } else {
                            line = line.h(row_height).items_center();
                        }
                        if matched {
                            line = line.bg(fade(palette.accent, 0.7));
                        }
                        // Клик ставит каретку (1), берёт слово (2) или строку (3): число
                        // кликов приходит из события окна, а разряд выбирает модель.
                        // Протяжка с нажатой левой тянет выделение от якоря до точки.
                        line = line
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(
                                    move |this,
                                          event: &gpui_kit::MouseDownEvent,
                                          _window,
                                          cx| {
                                        this.scroll_pointer.grab.set(None);
                                        this.click_text(
                                            row_abs,
                                            f32::from(event.position.x),
                                            width_shift,
                                            char_width,
                                            event.click_count,
                                            cx,
                                        );
                                    },
                                ),
                            )
                            // Правая кнопка по строке — каретка туда, где щёлкнули (как
                            // выделение строки в панелях), и меню у мыши. Разряд — знак:
                            // щелчок правой не бывает двойным.
                            .on_mouse_down(
                                gpui_kit::MouseButton::Right,
                                cx.listener(
                                    move |this,
                                          event: &gpui_kit::MouseDownEvent,
                                          _window,
                                          cx| {
                                        this.click_text(
                                            row_abs,
                                            f32::from(event.position.x),
                                            width_shift,
                                            char_width,
                                            1,
                                            cx,
                                        );
                                        this.context_menu = Some(TextMenu::at(
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                        ));
                                        cx.notify();
                                    },
                                ),
                            )
                            .on_mouse_move(cx.listener(
                                move |this,
                                      event: &gpui_kit::MouseMoveEvent,
                                      _window,
                                      cx| {
                                    if this.scroll_pointer.grab.get().is_none()
                                        && event.pressed_button == Some(gpui_kit::MouseButton::Left)
                                    {
                                        this.drag_text(
                                            row_abs,
                                            f32::from(event.position.x),
                                            width_shift,
                                            char_width,
                                            cx,
                                        );
                                        // За верхом или низом поля — окно едет на строку,
                                        // выделение тянется дальше: строку выбирает модель.
                                        if let Some((top, height)) = this.body.bounds.get() {
                                            let y = f32::from(event.position.y);
                                            if y < top {
                                                this.root.update(cx, |root, cx| {
                                                    root.viewer_auto_scroll(-1);
                                                    cx.notify();
                                                });
                                            } else if y > top + height {
                                                this.root.update(cx, |root, cx| {
                                                    root.viewer_auto_scroll(1);
                                                    cx.notify();
                                                });
                                            }
                                        }
                                    }
                                },
                            ));
                        // Сдвиг по горизонтали: окно показывает строку с
                        // Модель уже сдвинула строку на `width_shift`; повторно срезать
                        // здесь нельзя — это уводит текст относительно каретки и мыши.
                        let raw_text = row.text.clone();
                        // ANSI-коды не занимают экранные колонки: модельный курсор и выделение
                        // используют stripped text, а не байты управляющих последовательностей.
                        let visible_text = if ansi && has_ansi {
                            tn_core::highlight::strip_ansi(&raw_text)
                        } else {
                            raw_text.clone()
                        };
                        let visible_len = visible_text.chars().count();
                        let caret = cursor.and_then(|(row, col)| {
                            (row == row_abs && col >= width_shift)
                                .then_some((col - width_shift).min(visible_len))
                        });
                        let selected = selection.and_then(|selection| {
                            if row_abs < selection.start.0 || row_abs > selection.end.0 {
                                return None;
                            }
                            let start = if row_abs == selection.start.0 {
                                selection.start.1
                            } else {
                                0
                            };
                            let end = if row_abs == selection.end.0 {
                                selection.end.1
                            } else {
                                row.text.chars().count()
                            };
                            let start = start.saturating_sub(width_shift).min(visible_len);
                            let end = end.saturating_sub(width_shift).min(visible_len);
                            (start < end).then_some((start, end))
                        });
                        // Вхождения слова в этой строке — те же колонки, что у модели,
                        // срезанные на горизонтальный сдвиг: при `Alt+→` подсветка
                        // обязана ехать вместе с текстом.
                        let marks: Vec<LineMark> = word_hits
                            .iter()
                            .filter(|(line, _)| *line == row_abs)
                            .filter_map(|(_, col)| {
                                let start = col.saturating_sub(width_shift);
                                let end = (col + word_shown)
                                    .saturating_sub(width_shift)
                                    .min(visible_len);
                                (start < end && start < visible_len).then_some(LineMark {
                                    start,
                                    end,
                                    color: fade(palette.accent, WORD_ALPHA),
                                })
                            })
                            .collect();
                        let body = div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .when(wrap, |this| this.whitespace_normal())
                            .when(!wrap, |this| this.whitespace_nowrap())
                            .text_color(color)
                            // Цвета файла: модель отдаёт строку как есть, а куски
                            // и оттенки раскладывает окно. Без этого
                            // `Ctrl+Shift+A` показывал бы сырые `\x1b[31m`.
                            // Каретка и выделение перебивают цвета файла: их видно всегда.
                            // Но они — в координатах **исходной** строки, а `runs`
                            // уже без маркеров (таблица — с паддингом и `│`): в разметке они
                            // встали бы не на те знаки. Поэтому строка с кареткой/выделением
                            // рисуется сырым текстом, как до `dea6f32`.
                            .child(if caret.is_some() || selected.is_some() || !marks.is_empty() {
                                let md_runs: &[tn_core::markdown::Run] =
                                    if markdown_mode && !row.runs.is_empty() && width_shift == 0 {
                                        &row.runs
                                    } else {
                                        &[]
                                    };
                                text_line(
                                    palette,
                                    &visible_text,
                                    caret,
                                    selected,
                                    &marks,
                                    md_runs,
                                    char_width,
                                    wrap,
                                )
                            } else if markdown_mode && !row.runs.is_empty() && width_shift == 0 {
                                markdown_line(palette, &row.runs, char_width, wrap)
                            } else {
                                ansi_line(palette, &raw_text, wrap)
                            });
                        // В режиме чтения и в разметке поле номеров скрыто (`0.0`).
                        let gutter_w = viewer_gutter(reading, markdown_mode, zoom);
                        line.when(gutter_w > 0.0, |this| {
                            this.child(
                                div()
                                    .w(px(gutter_w))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_end()
                                    .pr_2()
                                    .text_color(palette.text_muted)
                                    .child(row.number.clone()),
                            )
                        })
                        .child(body)
                    }).collect::<Vec<_>>());
                    // Колонка оглавления слева от текста: заголовки, отступ по уровню,
                    // клик ведёт окно на строку той же дверью, что `view goto`.
                    let active_outline = outline_rows
                        .iter()
                        .rposition(|(line, _, _)| *line <= position);
                    let outline = (!outline_rows.is_empty()).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .w(px(OUTLINE_WIDTH))
                            .self_stretch()
                            .overflow_y_scrollbar()
                            .bg(palette.panel)
                            .border_r_1()
                            .border_color(palette.border)
                            .children(outline_rows.iter().enumerate().map(
                                |(index, (line, level, title))| {
                                    let current = active_outline == Some(index);
                                    let line_no = *line;
                                    div()
                                        .id(format!("viewer-outline-{index}"))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .flex_none()
                                        .h(ROW_HEIGHT)
                                        .pl(px(8.0 + f32::from(level.saturating_sub(1)) * 12.0))
                                        .pr_1()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_color(if current {
                                            palette.text
                                        } else {
                                            palette.text_muted
                                        })
                                        .when(current, |this| this.bg(fade(palette.accent, 0.18)))
                                        .hover(|this| this.bg(fade(palette.accent, 0.12)))
                                        .child(title.clone())
                                        .on_mouse_down(
                                            gpui_kit::MouseButton::Left,
                                            cx.listener(move |this, _, _window, cx| {
                                                this.root.update(cx, |root, cx| {
                                                    root.viewer_goto_line(line_no);
                                                    cx.notify();
                                                });
                                                cx.notify();
                                            }),
                                        )
                                },
                            ))
                    });
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .children(outline)
                        .child(text_column)
                        .child(scroll_bar(
                            "viewer-scrollbar",
                            palette,
                            line_count,
                            rows_visible,
                            scroll,
                            // Совпадения `Ctrl+F` — акцентом; ошибки проверки у просмотра нет.
                            &track_marks,
                            self.scroll_pointer.clone(),
                            cx,
                        ))
                        .into_any_element()
                }
            }))
            // Картинка: файл целиком, вписанный в окно. Формат и разрешение —
            // в футере (`PNG 1920×1080 · 2,4 Мб`), подписи под картинкой нет.
            .children(image.map(|(path, info)| {
                let caption = info.label();
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        img(path.as_path())
                            .id(SharedString::from(format!("viewer-image-{caption}")))
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::ScaleDown)
                            .with_fallback(move || {
                                div()
                                    .text_color(palette.text_muted)
                                    .child("картинку не удалось показать")
                                    .into_any_element()
                            }),
                    )
            }))
            // Строка поиска — над футером, как в первой версии.
            .children(self.search.as_ref().map(|query| {
                let (matches, current) = search_counts;
                search_bar(palette, radius_control, query, matches, current)
            }))
            // Нижняя строка: сведения о файле слева (по порциям через `gap_3`), клавиши
            // и кегль справа. Обрезка у левой группы — поэтому `LFCtrl+F…` больше не
            // случается: подсказки стоят своей группой и не сжимаются.
            .child(
                status_bar(palette)
                    .child(
                        status_facts()
                            .children(fact_parts.into_iter().map(status_fact))
                            .children((!reading).then_some(word_fact).flatten().map(status_fact)),
                    )
                    .children((!reading).then(|| {
                        status_hints()
                            .child(format!("{} %", zoom.percent()))
                    })),
            )
            // Раскрывашка меню и модальный диалог — поверх файла и футера.
            .children(menu_open)
            .children(context_layer)
            .children(dialog_open)
    }
}

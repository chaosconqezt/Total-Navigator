use super::*;
use crate::gui::wheel_rows_accumulated;
use crate::titlebar::title_bar;

/// Раздел меню окна, из которого собирается меню правой кнопки.
const EDITOR_CONTEXT_SECTION: &str = "edit";

impl EditorWindow {
    /// «Поиск…» (`Ctrl+F`) в меню правки открывает полосу в самом окне — как у просмотра.
    /// Модальный диалог остаётся для «Заменить по всему файлу» (`Ctrl+Shift+F`).
    fn intercept_menu_item(&mut self, item: usize, cx: &mut Context<Self>) -> bool {
        let kind = tn_core::winmenu::WindowKind::Editor;
        let is_search = {
            let root = self.root.read(cx);
            let section = root.shell().window_menu_section(kind);
            matches!(
                tn_core::winmenu::menus(kind)[section].entries.get(item),
                Some(tn_core::winmenu::WindowEntry::Key { label: "Поиск…" | "Найти…", .. })
            )
        };
        if !is_search {
            return false;
        }
        self.root.update(cx, |root, cx| {
            root.window_menu_close(kind);
            cx.notify();
        });
        self.root.update(cx, |root, cx| {
            root.editor_search("");
            cx.notify();
        });
        self.search = Some(String::new());
        cx.notify();
        true
    }
}

menu_host!(
    ViewerWindow,
    tn_core::winmenu::WindowKind::Viewer,
    |shell| shell.viewer().is_none()
);
menu_host!(
    EditorWindow,
    tn_core::winmenu::WindowKind::Editor,
    |shell| shell.editor().is_none()
);

// Правка

/// Окно правки: тот же каркас, что у просмотра, плюс каретка и статус «изменён».
pub struct EditorWindow {
    root: gpui_kit::Entity<NavigatorRoot>,
    focus: FocusHandle,
    focus_initialized: bool,
    scroll_pointer: ScrollPointer,
    wheel_remainder: f32,
    /// Границы поля текста — для автопрокрутки при протяжке за край (как у просмотра).
    body: ScrollPointer,
    /// Проверка, внешняя правка и курсор меняются в модели — окно обязано
    /// услышать это, а не ждать следующего нажатия.
    _root_changes: gpui_kit::Subscription,
    /// `Root` забирает Tab до `on_key_down`; подписка живёт вместе с окном.
    _tab_interceptor: gpui_kit::Subscription,
    /// Где отрисованы названия разделов меню — якорь раскрывашки (как у просмотра).
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
    /// Строка поиска в правке — та же полоса, что в просмотре
    /// `Ctrl+F` открывает её в окне, модальный диалог остаётся для замены по всему файлу.
    /// `Some` — полоса видна и забирает буквы себе, иначе они уходили бы в текст.
    search: Option<String>,
    /// Меню по правой кнопке строки — из «Правки» меню окна.
    context_menu: Option<TextMenu>,
    title: String,
    /// Активность окна: полоса заголовка различает фокус, а кадр при его смене
    /// сам не приходит.
    _activation: gpui_kit::Subscription,
}

impl EditorWindow {
    fn new(
        root: gpui_kit::Entity<NavigatorRoot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let root_changes = cx.observe(&root, |_, _, cx| cx.notify());
        let activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        // Не перехватываем клавиши другого окна или сфокусированной кнопки.
        let weak = cx.weak_entity();
        let editor_focus = focus.clone();
        let tab_interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            let modifiers = event.keystroke.modifiers;
            let Some(key) = crate::input::editor_tab_key(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
                modifiers.platform,
            ) else {
                return;
            };
            // В форме «Заменить» Tab принадлежит полям Input, но меняет активное поле модели.
            // Не отдаём его переходу фокуса GPUI, если Input сейчас сфокусирован.
            if !editor_focus.is_focused(window) && !window.has_focused_input(cx) {
                return;
            }
            let handled = weak
                .update(cx, |this: &mut Self, cx| {
                    this.root.update(cx, |root, cx| {
                        root.send_key_in(tn_core::winmenu::WindowKind::Editor, key);
                        cx.notify();
                    });
                    cx.notify();
                })
                .is_ok();
            if handled {
                cx.stop_propagation();
            }
        });
        // Крестик окна не должен молча терять несохранённые правки: грязный
        // буфер — вето на закрытие, чистый закрывается сразу.
        let closing = root.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            // Системный крестик не должен заменять уже открытый вопрос/модальный слой.
            let blocked = {
                let shell = closing.read(cx).shell();
                shell.dialog().is_some() || shell.palette().is_some() || shell.keys_screen().is_some()
            };
            if blocked {
                return false;
            }
            // Грязный буфер — вето, но не молчаливое: отложенно просим модель закрыть правку, и она откроет
            // вопрос «Сохранить изменения?». Ответ снимет редактор из модели, и `sync_windows` уберёт окно.
            if closing
                .read(cx)
                .shell()
                .editor()
                .is_some_and(|editor| editor.is_dirty())
            {
                let asked = closing.clone();
                cx.defer(move |cx| {
                    asked.update(cx, |root, cx| {
                        root.close_editor();
                        cx.notify();
                    });
                });
                return false;
            }
            let closing = closing.clone();
            cx.defer(move |cx| {
                closing.update(cx, |root, cx| {
                    root.close_editor();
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
            _tab_interceptor: tab_interceptor,
            section_x: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            search: None,
            context_menu: None,
            title: String::new(),
            _activation: activation,
        }
    }

    /// Зум текста: шаг считает модель — тот же, что у просмотра и протокола.
    fn zoom_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.zoom_by(delta);
            cx.notify();
        });
        cx.notify();
    }

    /// Клик в тексте: колонку считаем по ширине моноширинного знака, модель
    /// подрезает её по длине строки. Строка и сдвиг — те, что нарисованы.
    /// Число кликов (`click_count`) решает модель: `1` — каретка, `2` — слово, `3` — строка.
    fn click_text(
        &mut self,
        row: usize,
        x: f32,
        h_offset: usize,
        char_width: f32,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        let local_x = x - self.body.origin_x.get().unwrap_or(0.0);
        let gutter = editor_gutter(Zoom::new(self.root.read(cx).shell().zoom_percent()));
        let column = column_at_with(local_x, h_offset, char_width, gutter);
        self.root.update(cx, |root, cx| {
            root.editor_pointer_click(row, column, clicks);
            cx.notify();
        });
        cx.notify();
    }

    /// Протяжка мышью: точка считается так же, но якорь уже стоит — выделение тянется.
    fn drag_text(
        &mut self,
        row: usize,
        x: f32,
        h_offset: usize,
        char_width: f32,
        cx: &mut Context<Self>,
    ) {
        let local_x = x - self.body.origin_x.get().unwrap_or(0.0);
        let gutter = editor_gutter(Zoom::new(self.root.read(cx).shell().zoom_percent()));
        let column = column_at_with(local_x, h_offset, char_width, gutter);
        self.root.update(cx, |root, cx| {
            root.editor_pointer_drag(row, column);
            cx.notify();
        });
        cx.notify();
    }

    /// Искать набранное в правке: пустая строка — «ещё ничего не ввели», не ошибка.
    fn search_now(&mut self, cx: &mut Context<Self>) {
        let query = self.search.clone().unwrap_or_default();
        if query.is_empty() {
            self.root.update(cx, |root, cx| {
                root.editor_search("");
                cx.notify();
            });
            cx.notify();
            return;
        }
        self.root.update(cx, |root, cx| {
            root.editor_search(&query);
            cx.notify();
        });
        cx.notify();
    }

    /// `F3`/`Shift+F3` из полосы поиска правки.
    fn search_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.editor_next_match(delta);
            cx.notify();
        });
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let kind = tn_core::winmenu::WindowKind::Editor;
        // Попап по правой кнопке — верхний слой окна: пока он открыт, `Esc` и стрелки ведут
        // его, а не текст (`I20`, как у меню окна).
        if self.context_menu.is_some() {
            let (lines, chords) = text_menu_lines(kind, EDITOR_CONTEXT_SECTION, 0);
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
            // Остальные клавиши попап забирает себе: буквы и `Ctrl+Z` не должны
            // править текст за открытым меню.
            cx.notify();
            return;
        }
        let (overlay_open, text_entry, foreign_modal_open) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            let own_dialog = shell.dialog().is_some()
                && shell.dialog_owner() == tn_shell::DialogOwner::Window(kind);
            let foreign_modal_open = (shell.dialog().is_some() && !own_dialog)
                || shell.palette().is_some()
                || shell.keys_screen().is_some();
            let text_entry = own_dialog;
            let overlay_open = text_entry || shell.window_menu_is_open(kind);
            (overlay_open, text_entry, foreign_modal_open)
        };
        // A modal owned by the main window must shield F4 as well. In particular, Esc
        // must not route through this child window and replace the main window's dialog.
        if foreign_modal_open {
            return;
        }
        if overlay_open && window.has_focused_input(cx) {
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
                    root.editor_search("");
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
        // Открытая полоса поиска забирает клавиши себе — ровно так же, как в просмотре:
        // буква идёт в запрос, а не в текст. `Ctrl`/`Alt` уходят дальше по слоям.
        if self.search.is_some() {
            let text = chord_text(Press::new(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
            ));
            let find_shortcut = text.as_deref().is_some_and(|text| {
                self.root.read(cx).shell().shortcut_matches(Command::FindText, text)
            });
            match text.as_deref() {
                Some("escape") => {
                    self.search = None;
                    cx.notify();
                    return;
                }
                _ if find_shortcut => {
                    self.search = None;
                    cx.notify();
                    return;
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
                    let save_shortcut = text.as_deref().is_some_and(|chord| {
                        chord == tn_core::menu::SAVE_KEY.to_ascii_lowercase()
                    });
                    if save_shortcut || matches!(text.as_deref(), Some("f5" | "f8" | "f10" | "f11" | "alt-z")) {
                        if let Some(chord) = text.as_deref() {
                            self.root.update(cx, |root, cx| {
                                root.send_key_in(tn_core::winmenu::WindowKind::Editor, chord);
                                cx.notify();
                            });
                        }
                        cx.notify();
                        return;
                    }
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
        let text = editor_key_text_with_char(
            Press::new(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
            ),
            modifiers.platform,
            event.keystroke.key_char.as_deref(),
        );
        // Ввод, клавиши правки, кегль и перенос решает модель (`tn-shell`):
        // здесь только пересылка — так окно и протокол не расходятся.
        let Some(text) = text else { return };
        // `Ctrl+F` открывает полосу в окне, а не диалог главного окна
        // за спиной окна диалог пришлось бы искать. Сама полоса зовёт дверь модели
        // `editor_search` — то же, что сделал бы диалог.
        let find_shortcut = self
            .root
            .read(cx)
            .shell()
            .shortcut_matches(Command::FindText, &text);
        if find_shortcut {
            self.root.update(cx, |root, cx| {
                root.editor_search("");
                cx.notify();
            });
            self.search = Some(String::new());
            cx.notify();
            return;
        }
        let closed = self.root.update(cx, |root, cx| {
            root.send_key_in(tn_core::winmenu::WindowKind::Editor, &text);
            cx.notify();
            root.shell().editor().is_none()
        });
        if closed {
            window.remove_window();
        } else {
            cx.notify();
        }
    }
}

impl ScrollHost for EditorWindow {
    fn scroll_pointer(&self) -> &ScrollPointer {
        &self.scroll_pointer
    }

    fn scroll_fraction(&mut self, fraction: f64, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.editor_scroll_fraction(fraction);
            cx.notify();
        });
        cx.notify();
    }
}

impl Render for EditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modal_open = {
            let root = self.root.read(cx);
            let shell = root.shell();
            shell.dialog().is_some()
                && shell.dialog_owner()
                    == tn_shell::DialogOwner::Window(tn_core::winmenu::WindowKind::Editor)
        };
        if crate::input::should_focus_root(self.focus.is_focused(window), self.focus_initialized, modal_open) {
            window.focus(&self.focus, cx);
        }
        self.focus_initialized |= self.focus.is_focused(window);
        // Бумага и режим чтения — одна модель на оба окна.
        let (paper, reading) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            (shell.text_paper(), shell.reading_mode())
        };
        let palette = window_palette(paper, cx);
        let (mono, base) = mono_font(cx);
        // Радиус поля поиска — из темы, как у просмотра: полоса поиска одна на оба окна.
        let radius_control = cx.theme().radius;
        // Баннер — третья полоса, как в просмотре: строки считаются без него,
        // иначе последняя строка уезжала бы под баннер.
        let external = self.root.read(cx).shell().editor_external_change();
        // Кегль и перенос — из модели: те же числа, что у просмотра и протокола.
        let (zoom, wrap) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            (Zoom::new(shell.zoom_percent()), shell.wrap_enabled())
        };
        let text_size = px(base * zoom.scale());
        let row_height = px(line_height(zoom, reading));
        let rows_visible = text_rows(window, zoom, external, !reading, reading);
        // Как и в просмотре: высота окна применяется отложенно, а не из кадра.
        // Считается она по **своему** окну: у правки и просмотра высоты разные.
        if self.root.read(cx).editor_capacity() != rows_visible {
            let root = self.root.clone();
            cx.defer(move |cx| {
                root.update(cx, |root, cx| {
                    if root.shell().editor().is_some() {
                        root.set_editor_rows(rows_visible);
                        cx.notify();
                    }
                });
            });
        }

        // Меню под заголовком — до чтения модели: у его пунктов свои слушатели,
        // а `root.read` ниже занимает `cx` до конца кадра. Полоса разделов и раскрывашка —
        // тот же компонент, что у просмотра и у панелей: подписи, клавиши и `✗` считает модель.
        let toolbar_items = self.root.read(cx).shell().editor_toolbar();
        let toolbar = editor_toolbar_bar(palette, toolbar_items, cx);
        let (active_dialog, dialog_gen, own_dialog) = {
            let root = self.root.read(cx);
            let shell = root.shell();
            (
                shell.dialog().cloned(),
                root.dialog_gen(),
                shell.dialog_owner()
                    == tn_shell::DialogOwner::Window(tn_core::winmenu::WindowKind::Editor),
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
        let window_name = {
            let root = self.root.read(cx);
            let shell = root.shell();
            let file_name = shell
                .editor()
                .and_then(|editor| editor.path().file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "правка".to_string());
            let dirty = shell.editor().is_some_and(|editor| editor.is_dirty());
            tn_core::textwin::editor_window_titles(
                &file_name,
                dirty,
                shell.editor_external_change(),
            )
            .0
        };
        let menu_bar_visible = !reading
            || self
                .root
                .read(cx)
                .shell()
                .window_menu_is_open(tn_core::winmenu::WindowKind::Editor);
        let (menu_bar, menu_open) = {
            let state = WindowMenuState::read(
                tn_core::winmenu::WindowKind::Editor,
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
            // Тот же путь, что `on_window_should_close`: модальный слой не даёт
            // закрыть окно, а грязный буфер отвечает вопросом «Сохранить?».
            let blocked = {
                let shell = closing.read(cx).shell();
                shell.dialog().is_some()
                    || shell.palette().is_some()
                    || shell.keys_screen().is_some()
            };
            if blocked {
                return;
            }
            let closing = closing.clone();
            cx.defer(move |cx| {
                closing.update(cx, |root, cx| {
                    root.close_editor();
                    cx.notify();
                });
            });
        });
        // Меню по правой кнопке — тем же компонентом, что меню
        // окна и панелей.
        let context_layer: Option<gpui_kit::Div> = self.context_menu.map(|menu| {
            let (lines, chords) = text_menu_lines(
                tn_core::winmenu::WindowKind::Editor,
                EDITOR_CONTEXT_SECTION,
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
                            root.send_key_in(tn_core::winmenu::WindowKind::Editor, chord);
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
        // Палитру собираем до чтения модели: её элементы держат слушателей, а
        // `root.read` ниже занимает `cx` до конца кадра.
        let colors = color_strip(&self.root, palette, cx);
        let root = self.root.read(cx);
        let shell = root.shell();
        // Шапка — только имя и метка «изменён на диске»: позиция, строки,
        // размер, кодировка, концы строк и итог проверки — в футере. Так у
        // просмотра и правки одна раскладка полос.
        let file_name = shell
            .editor()
            .and_then(|editor| editor.path().file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "правка".to_string());
        let dirty = shell.editor().is_some_and(|editor| editor.is_dirty());
        let (title, os_title) = tn_core::textwin::editor_window_titles(
            &file_name,
            dirty,
            shell.editor_external_change(),
        );
        if os_title != self.title {
            window.set_window_title(&os_title);
            self.title = os_title;
        }
        let rows = shell.editor_rows();
        let top = shell.editor_window_top();
        // Выделение — из модели: те же границы, что видит протокол
        // (`state.editor.selection`), окно ничего не считает само.
        let selection = shell.editor_selection();
        let check = shell.editor_check_label();
        let error_line = shell.editor_error_line();
        // Вхождения слова из двойного клика, пара скобок под кареткой и уровни отступов —
        // считает модель, окно только красит. Все три читаются раз на кадр:
        // слово пересчитывается при смене слова, пара — только когда каретка рядом со скобкой.
        let word = shell.editor_word();
        let word_shown = word
            .as_ref()
            .map(|(text, _)| text.chars().count())
            .unwrap_or(0);
        let word_hits: Vec<(usize, usize)> = word.map(|(_, hits)| hits).unwrap_or_default();
        let bracket_pair = shell.editor_bracket_pair();
        let indent_levels = shell.editor_indent_levels();
        // Риски на треке: совпадения поиска акцентом, строка ошибки проверки — меткой.
        // `error_line` у модели с единицы, у трека строки с нуля — минус один здесь.
        let mut track_marks: Vec<(usize, Hsla)> = shell
            .editor_track_lines()
            .into_iter()
            .map(|line| (line, palette.accent))
            .collect();
        if let Some(line) = error_line {
            track_marks.push((line.saturating_sub(1), palette.mark));
        }
        // Шапка первой версии показывала кодировку и концы строк: у нас это две
        // кликабельные подписи — дропдауна в окне нет, а функция та же.
        let encoding = shell
            .editor()
            .map(|editor| editor.encoding().label())
            .unwrap_or("—");
        let line_ending = shell
            .editor()
            .map(|editor| editor.line_ending().label())
            .unwrap_or("—");
        let read_only = shell.editor_read_only();
        // Счётчики поиска — сразу, а не в замыкании: иначе `shell` уехал бы в него
        // и следующая цепочка с `cx.listener` получила бы конфликт заимствования.
        let search_counts = shell
            .editor()
            .map(|editor| (editor.matches(), editor.current_match()))
            .unwrap_or((0, None));
        // Слово из двойного клика — в сведения футера, как у просмотра.
        let word_fact = shell.editor().and_then(|editor| editor.word_label());
        let (cursor_row, cursor_col, total, editor_size) = match shell.editor() {
            Some(editor) => {
                let (row, col) = editor.cursor();
                (
                    row,
                    col,
                    editor.buffer().line_count(),
                    editor.buffer().byte_len() as u64,
                )
            }
            None => (0, 0, 0, 0),
        };
        // Горизонтальный сдвиг за кареткой: строки сдвигаются на одинаковое
        // число знаков, иначе конец длинной строки уходил бы за край вслепую.
        let mono_font_id = cx.text_system().resolve_font(&gpui_kit::font(mono.clone()));
        let char_width = window
            .text_system()
            .layout_width(mono_font_id, text_size, 'M')
            .as_f32();
        let gutter_w = editor_gutter(zoom);
        // Шаг направляющей — `TAB_SIZE` моноширинных знаков: то же число, что у `Tab`
        // и `Shift+Tab` (`tn_core::indent::TAB_SIZE`), иначе линии врали бы о вложенности.
        let indent_step = tn_core::indent::TAB_SIZE as f32 * char_width;
        // При переносе горизонтального сдвига нет: строка ломается по краю, и
        // сдвиг срезал бы её начало, показывая середину вместо целого.
        let h_offset = if wrap {
            0
        } else {
            shell.editor().map_or(0, |editor| editor.effective_hscroll())
        };

        let window_border = cx.theme().window_border;
        div()
            .id("editor-window-body")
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
                scroll_pointer_move(this, event, total, rows_visible, top, cx);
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
            // Колесо листает файл, как `editor scroll down 3` в протоколе;
            // с `Ctrl` — меняет кегль теми же шагами, что `Ctrl+±`.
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
                        root.editor_scroll(rows);
                        cx.notify();
                    });
                    cx.notify();
                }),
            )
            // Заголовок темы: меню слева в самой полосе (как в главном окне и TC),
            // имя и метка «изменён» — из модели. В режиме чтения меню скрывается
            // И открывается `F10` поверх окна.
            .child(titlebar)
            // Панель режимов окна правки: переключатели → действия (без дублирования имени и `×` в обычном режиме).
            .child(
                chrome_bar(palette)
                    .children(reading.then(|| chrome_title(palette, title, dirty)))
                    .child(
                        theme_toggle_button(
                            "editor-reading",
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
                    .child(
                        theme_toggle_button("editor-paper", format!("Бумага: {}", paper.label()))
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
                                    .child({
                                        let button = theme_toggle_button(
                                            "editor-readonly",
                                            if read_only { "RO" } else { "RW" },
                                        )
                                        .ghost()
                                .selected(read_only)
                                // Название — из реестра команд, а клавиша — **окна**:
                                // у `ToggleReadOnly` привязки в карте нет вовсе, а в окне
                                // Правки `Ctrl+R` значит именно это.
                                // Раньше здесь стоял `shortcut_label`, и подсказка молчала.
                                .tooltip(tn_core::menu::tooltip(
                                    tn_core::menu::title(Command::ToggleReadOnly),
                                    Some(
                                        &shell
                                            .text_window_key(Command::ToggleReadOnly, "ctrl-r")
                                            .unwrap_or_else(|| "Ctrl+R".to_string()),
                                    ),
                                ));
                                let button = if read_only { button.danger() } else { button };
                                button.on_click(cx.listener(|this, _, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_toggle_read_only();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }))
                            })
                            // Кодировка и концы строк — подписями со значением.
                            .child(
                                theme_toggle_button("editor-encoding", encoding.to_string())
                                    .ghost()
                                    .tooltip(tn_core::menu::tooltip(
                                        &format!("Кодировка · {encoding}"),
                                        // `Ctrl+E` в окне правки — **смена кодировки**
                                        // (`editor_cycle_encoding`), а в карте панелей эта же
                                        // клавиша листает историю ввода. Своей команды у двери
                                        // нет, поэтому подпись берётся из клавиши окна, а чужая
                                        // Команда не подставляется вовсе.
                                        Some(
                                            &shell
                                                .text_window_key(
                                                    Command::ToggleLineEnding,
                                                    "ctrl-e",
                                                )
                                                .unwrap_or_else(|| "Ctrl+E".to_string()),
                                        ),
                                    ))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_cycle_encoding();
                                        cx.notify();
                                    });
                                    cx.notify();
                                })),
                            )
                            .child(
                                theme_toggle_button("editor-eol", line_ending.to_string())
                                    .ghost()
                                    .tooltip(tn_core::menu::tooltip(
                                        &format!("Концы строк · {line_ending}"),
                                        // Кнопка жмёт `editor_toggle_line_ending`, а клавиша
                                        // окна — `Ctrl+Shift+E`; карта панелей про неё не знает
                                        Some(
                                            &shell
                                                .text_window_key(Command::ToggleLineEnding, "ctrl-shift-e")
                                                .unwrap_or_else(|| "Ctrl+Shift+E".to_string()),
                                        ),
                                    ))
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_toggle_line_ending();
                                        cx.notify();
                                    });
                                    cx.notify();
                                })),
                            ),
                    )
                    })
                    .when(!reading, |this| this.child(div().flex_1()))
                    .children(reading.then(|| {
                        theme_icon_button("editor-close-reading", IconName::Close)
                            .ghost()
                            .tooltip(tn_core::menu::tooltip("Закрыть", Some(tn_core::menu::CLOSE_KEY)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let closed = this.root.update(cx, |root, cx| {
                                    if root.shell().dialog().is_some()
                                        || root.shell().palette().is_some()
                                        || root.shell().keys_screen().is_some()
                                    {
                                        return false;
                                    }
                                    let closed = root.close_editor();
                                    cx.notify();
                                    closed
                                });
                                if closed {
                                    window.remove_window();
                                }
                            }))
                    })),
            )
            // Полоса кнопок правки: в чтении скрыта вместе с меню; F11 возвращает обычный вид.
            .children((!reading).then_some(toolbar))
            // Баннер внешней правки: те же три выхода, но штатными кнопками темы.
            .children(external.then(|| {
                external_banner(palette)
                    .child(
                        theme_button("editor-ext-reload", "Перечитать")
                            .outline()
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.editor_reload(true);
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        theme_button("editor-ext-overwrite", "Перезаписать")
                            .danger()
                            .outline()
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.editor_overwrite();
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        theme_button("editor-ext-ignore", "Игнорировать")
                            .outline()
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.editor_ignore_external_change();
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .font_family(mono)
                    .text_size(text_size)
                    .line_height(row_height)
                    // Режим чтения: та же колонка, что в просмотре, и тот же воздух —
                    // Иначе два окна читались бы по-разному.
                    .when(reading, |this| this.max_w(px(READING_WIDTH)).mx_auto().px_6().py_4())
                    .when(!reading, |this| this.pt_1())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .cursor(CursorStyle::IBeam)
                            // `move` тут нельзя: `cx.listener` ниже берёт `cx` на время
                            // вызова, и ленивый итератор утащил бы ссылку в замыкание — а
                            // футер под телом снова берёт `cx`. Собираем строки сразу.
                            // Границы поля текста — для автопрокрутки за край.
                            .on_children_prepainted({
                                let body_measured = std::rc::Rc::clone(&self.body.bounds);
                                let body_origin_x = std::rc::Rc::clone(&self.body.origin_x);
                                move |bounds, _window, _cx| {
                                    body_measured.set(bounds.first().zip(bounds.last()).map(|(first, last)| {
                                        let top = f32::from(first.origin.y);
                                        let bottom = f32::from(last.origin.y) + f32::from(last.size.height);
                                        (top, (bottom - top).max(0.0))
                                    }));
                                    body_origin_x.set(
                                        bounds.first().map(|bounds| f32::from(bounds.origin.x)),
                                    );
                                }
                            })
                            .children({
                                let mut last_number = top;
                                let mut row_elements = Vec::with_capacity(rows.len());
                                for (offset, row) in rows.iter().enumerate() {
                                // Номер строки файла — из снимка модели, а не из позиции
                                // в списке: при переносе (`wrap`) одна строка файла даёт
                                // несколько строк показа, и у продолжения номера нет —
                                // наследуем последний разобранный логический номер.
                                let number = if let Ok(line) = row.number.trim().parse::<usize>() {
                                    let n = line.saturating_sub(1);
                                    last_number = n;
                                    n
                                } else if wrap {
                                    last_number
                                } else {
                                    let n = top + offset;
                                    last_number = n;
                                    n
                                };
                                // Каретка не рисуется на колонке 0, если она уехала левее `h_offset`.
                                let caret = (number == cursor_row && cursor_col >= h_offset)
                                    .then(|| cursor_col - h_offset);
                                // `Editor::rows` уже применил effective_hscroll.
                                let text = row.text.clone();
                                let color =
                                    class_color(palette, row.class).unwrap_or(palette.text);
                                // Маркер ошибки в поле номера: строка с ошибкой — с «!».
                                // У продолжения переноса номера нет — и маркера тоже нет.
                                let numbered = !row.number.trim().is_empty();
                                let gutter = if numbered && error_line == Some(number + 1) {
                                    format!("{}!", row.number.trim_end())
                                } else {
                                    row.number.clone()
                                };
                                // Строка выделена целиком и вместе с переводом строки
                                // (тройной клик, `Shift+↓` через край): выделение начинается
                                // не позже её нулевой колонки и кончается не раньше нулевой
                                // колонки следующей. Тогда плашка обязана идти до края, а
                                // номер в поле — стоять в той же плашке; иначе выделенная
                                // строка висела обрубком по длине текста, а `- ` в начале
                                // читался как отдельно помеченный знак.
                                // При переносе одна логическая строка — несколько строк
                                // показа, и плашка на всю ширину там врёт: конец строки не
                                // совпадает с краем. В переносе остаётся посимвольная заливка.
                                let whole_row = !wrap
                                    && selection.is_some_and(|(start, end)| {
                                        start <= (number, 0) && end >= (number + 1, 0)
                                    });
                                // Вхождения слова и пара скобок в этой строке. Границы
                                // модель отдаёт в координатах файла, окно срезает их на
                                // горизонтальный сдвиг — иначе при `Alt+→` плашки уехали бы.
                                let visible_len = text.chars().count();
                                let mut marks: Vec<LineMark> = word_hits
                                    .iter()
                                    .filter(|(line, _)| *line == number)
                                    .filter_map(|(_, col)| {
                                        let start = col.saturating_sub(h_offset);
                                        let end = (col + word_shown)
                                            .saturating_sub(h_offset)
                                            .min(visible_len);
                                        (start < end && start < visible_len).then_some(LineMark {
                                            start,
                                            end,
                                            color: fade(palette.accent, WORD_ALPHA),
                                        })
                                    })
                                    .collect();
                                for (row, col) in bracket_pair.into_iter().flat_map(|pair| [pair.0, pair.1]) {
                                    if row != number {
                                        continue;
                                    }
                                    let start = col.saturating_sub(h_offset);
                                    if start < visible_len {
                                        marks.push(LineMark {
                                            start,
                                            end: start + 1,
                                            color: fade(palette.accent, BRACKET_ALPHA),
                                        });
                                    }
                                }
                                // Направляющие отступов: тонкие линии на каждом уровне.
                                // В переносе их нет — там одна логическая строка живёт
                                // несколькими строками показа, и уровень у них общий.
                                let indent_level = if wrap {
                                    0
                                } else {
                                    indent_levels.get(offset).copied().unwrap_or(0)
                                };
                                let mut line = div()
                                    .flex()
                                    .flex_row()
                                    .w_full()
                                    .when(wrap, |this| {
                                        let this = this.min_h(row_height).items_start();
                                        if reading { this } else { this.py_1() }
                                    })
                                    .when(!wrap, |this| this.h(row_height).items_center())
                                    .px_2()
                                    // Клик ставит каретку на строку и колонку: та же
                                    // дверь модели, что у `editor goto`, только с колонкой.
                                    .on_mouse_down(
                                        gpui_kit::MouseButton::Left,
                                        cx.listener(
                                            move |this,
                                                  event: &gpui_kit::MouseDownEvent,
                                                  _window,
                                                  cx| {
                                                this.scroll_pointer.grab.set(None);
                                                this.click_text(
                                                    number,
                                                    f32::from(event.position.x),
                                                    h_offset,
                                                    char_width,
                                                    event.click_count,
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                                    // Правая кнопка по строке — каретка туда, где щёлкнули,
                                    // и меню у мыши.
                                    .on_mouse_down(
                                        gpui_kit::MouseButton::Right,
                                        cx.listener(
                                            move |this,
                                                  event: &gpui_kit::MouseDownEvent,
                                                  _window,
                                                  cx| {
                                                this.click_text(
                                                    number,
                                                    f32::from(event.position.x),
                                                    h_offset,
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
                                    // Протяжка с нажатой левой: выделение от якоря до точки
                                    // под мышью. Без кнопки движение мыши ничего не делает.
                                    .on_mouse_move(cx.listener(
                                        move |this,
                                              event: &gpui_kit::MouseMoveEvent,
                                              _window,
                                              cx| {
                                            if this.scroll_pointer.grab.get().is_none()
                                                && event.pressed_button == Some(gpui_kit::MouseButton::Left)
                                            {
                                                this.drag_text(
                                                    number,
                                                    f32::from(event.position.x),
                                                    h_offset,
                                                    char_width,
                                                    cx,
                                                );
                                                // За краем поля — на строку вверх или вниз,
                                                // каретка едет за курсором: решает модель.
                                                if let Some((top, height)) = this.body.bounds.get() {
                                                    let y = f32::from(event.position.y);
                                                    if y < top {
                                                        this.root.update(cx, |root, cx| {
                                                            root.editor_auto_scroll(-1);
                                                            cx.notify();
                                                        });
                                                    } else if y > top + height {
                                                        this.root.update(cx, |root, cx| {
                                                            root.editor_auto_scroll(1);
                                                            cx.notify();
                                                        });
                                                    }
                                                }
                                            }
                                        },
                                    ));
                                // Строка каретки — тот же акцент, но еле заметный: спутать её
                                // с выделением нельзя, а каретку видно и на пустой строке.
                                // Целиком выделенная строка — сплошной плашкой: цвет
                                // выделения тот же, что у знаков, поэтому куски не спорят.
                                if whole_row {
                                    line = line.bg(selection_bg(&palette));
                                } else if number == cursor_row {
                                    line = line.bg(fade(palette.accent, 0.12));
                                }
                                row_elements.push(
                                    line.child(
                                        div()
                                            .w(px(gutter_w))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .pr_2()
                                            .text_color(palette.text_muted)
                                            .child(gutter),
                                    )
                                    .child(
                                        div()
                                            .relative()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .when(wrap, |this| this.whitespace_normal())
                                            .when(!wrap, |this| this.whitespace_nowrap())
                                            .text_color(color)
                                            // Линии уровня — до текста: они фон, а не помеха буквам.
                                            .children((0..indent_level).map(|step| {
                                                div()
                                                    .absolute()
                                                    .top(px(0.))
                                                    .left(px(step as f32 * indent_step))
                                                    .w(px(1.))
                                                    .h(row_height)
                                                    .bg(fade(palette.text_muted, GUIDE_ALPHA))
                                            }))
                                            .child(text_line(palette,
                                                &text,
                                                caret,
                                                // Границы — в координатах показанной строки: `text`
                                                // уже срезан на `h_offset`, поэтому и колонки
                                                // выделения сдвигаются на него же. Без этого при
                                                // `Alt+→` подсветка уезжала влево от букв.
                                                selection
                                                .filter(|_| !whole_row)
                                                .and_then(
                                                    |((start_row, start_col), (end_row, end_col))| {
                                                        (number >= start_row && number <= end_row)
                                                            .then(|| {
                                                                let len = text.chars().count();
                                                                let start = if number == start_row {
                                                                    start_col
                                                                } else {
                                                                    0
                                                                };
                                                                let end = if number == end_row {
                                                                    end_col
                                                                } else {
                                                                    row.text.chars().count()
                                                                };
                                                                let start = start
                                                                    .saturating_sub(h_offset)
                                                                    .min(len);
                                                                let end = end
                                                                    .saturating_sub(h_offset)
                                                                    .min(len);
                                                                (start, end)
                                                            })
                                                            .filter(|(start, end)| start < end)
                                                    },
                                                ),
                                                &marks,
                                                &[],
                                                char_width,
                                                wrap,
                                            )),
                                    ),
                                );
                                }
                                row_elements
                            }),
                    )
                    .child(scroll_bar(
                        "editor-scrollbar",
                        palette,
                        total,
                        rows_visible,
                        top,
                        &track_marks,
                        self.scroll_pointer.clone(),
                        cx,
                    ))
                    .children(colors),
            )
            // Строка поиска — над футером, та же полоса, что в просмотре.
            .children(self.search.as_ref().map(|query| {
                let (matches, current) = search_counts;
                search_bar(palette, radius_control, query, matches, current)
            }))
            // Футер — единственное место сведений о файле, как у просмотра: позиция, строки,
            // размер, кодировка, концы строк, итог проверки. Порции те же и в том же порядке,
            // что у `F3`; обрезка — у левой группы, поэтому подсказки справа целы.
            .child(
                status_bar(palette)
                    .child(
                        status_facts()
                            // Режим чтения: место в файле и кегль одной строкой.
                            // В обычном режиме сохраняем подробный статус каретки.
                            .child(status_fact(if reading {
                                format!("строка {} из {total} · {} %", cursor_row + 1, zoom.percent())
                            } else {
                                format!("стр {} кол {}", cursor_row + 1, cursor_col + 1)
                            }))
                            .children((!reading).then(|| status_fact(format!("{total} строк"))))
                            .children((!reading).then(|| status_fact(tn_core::units::size_text(editor_size))))
                            .children((!reading).then(|| status_fact(encoding)))
                            .children((!reading).then(|| status_fact(line_ending)))
                            .children((!reading).then(|| status_fact(if read_only { "только чтение" } else { "запись" })))
                            .children((!reading).then(|| status_fact(if dirty { "изменён" } else { "сохранён" })))
                            .children((!reading).then_some(word_fact).flatten().map(status_fact))
                            .children((!reading).then_some(check).flatten().map(|label| {
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_color(if error_line.is_some() {
                                        palette.mark
                                    } else {
                                        palette.text_muted
                                    })
                                    .child(label)
                            })),
                    )
                    .children((!reading).then(|| {
                        status_hints()
                            .children(error_line.is_some().then_some("F8 к ошибке"))
                            .child(format!("{} %", zoom.percent()))
                    })),
            )
            // Раскрывашка меню и модальный диалог — поверх текста и футера.
            .children(menu_open)
            .children(context_layer)
            .children(dialog_open)
    }
}

/// Иконка кнопки тулбара правки из набора темы.
fn editor_toolbar_icon(name: &str) -> gpui_kit::component::Icon {
    match name {
        "file-plus" => IconName::File.into(),
        "folder-open" => IconName::Folder.into(),
        "refresh" => IconName::RotateCw.into(),
        "save" => gpui_kit::assets::IconName::Save.into(),
        "file-text" => IconName::FileText.into(),
        "chevron-left" => IconName::ArrowLeft.into(),
        "chevron-right" => IconName::ArrowRight.into(),
        "scissors" => gpui_kit::assets::IconName::Scissors.into(),
        "trash" => IconName::Delete.into(),
        "copy" => IconName::Copy.into(),
        "clipboard" => gpui_kit::assets::IconName::ClipboardPaste.into(),
        "undo" => IconName::Undo2.into(),
        "redo" => IconName::Redo2.into(),
        "search" | "folder-search" => IconName::Search.into(),
        "replace" => IconName::Replace.into(),
        // Знаки комментария: `*` — закомментировать, `—` — раскомментировать. Своего
        // «речевого облачка» в наборе темы нет, а `ⓘ` на его месте читался как «информация».
        "asterisk" => IconName::Asterisk.into(),
        "dash" => IconName::Dash.into(),
        "type" | "message-square" => IconName::Info.into(),
        "minus" | "zoom-out" => IconName::Minus.into(),
        "settings" => IconName::Settings.into(),
        "zoom-in" => IconName::Plus.into(),
        "eye" => IconName::Eye.into(),
        _ => IconName::Info.into(),
    }
}

/// Полоса кнопок окна правки `F4`: группы с разделителями и иконочными кнопками `TOOLBAR_CONTROL`.
fn editor_toolbar_bar(
    palette: Palette,
    items: Vec<tn_shell::ToolbarItem>,
    cx: &mut Context<EditorWindow>,
) -> gpui_kit::Div {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .h(CHROME_BAR_REMS)
        .overflow_hidden()
        .bg(palette.chrome)
        .border_b_1()
        .border_color(palette.border);
    let mut prev_group: Option<&'static str> = None;
    for item in items {
        // Заглушки в полосе не рисуются: три серых `✗` подряд читались как «удалить» и
        // «закрыть», а не как «пока не сделано». Сами данные остаются в модели
        // (`state.editor.toolbar`, поле `stub`), поэтому карточки видят, что не сделано.
        if item.stub {
            continue;
        }
        if let Some(prev) = prev_group
            && prev != item.group
        {
            row = row.child(div().w(px(1.)).h(px(20.)).mx_1().bg(palette.border));
        }
        prev_group = Some(item.group);
        let id = item.id;
        let mut button = theme_icon_button(format!("editor-tb-{id}"), editor_toolbar_icon(item.icon))
            .tooltip(item.tooltip)
        .disabled(!item.enabled);
        button = if item.checked {
            button.outline().selected(true)
        } else {
            button.ghost()
        };
        if item.enabled {
            button = button.on_click(cx.listener(move |this, _, _window, cx| {
                this.root.update(cx, |root, cx| {
                    root.editor_toolbar_press(id);
                    cx.notify();
                });
                cx.notify();
            }));
        }
        row = row.child(button);
    }
    row
}

/// HEX-палитра правки — полосой справа от текста, как в первой версии
/// (`fm-ui/views/editor/colors.rs`): квадрат цвета, `#RRGGBB`, число вхождений.
/// Клик открывает диалог замены — тот же путь, что у протокола.
fn color_strip(
    root: &gpui_kit::Entity<NavigatorRoot>,
    palette: Palette,
    cx: &mut Context<EditorWindow>,
) -> Option<gpui_kit::AnyElement> {
    let colors = root.read(cx).shell().editor_colors();
    if colors.is_empty() {
        return None;
    }
    let rows: Vec<gpui_kit::AnyElement> = colors
        .iter()
        .enumerate()
        .map(|(index, color)| {
            let swatch = hex_color(&color.hex).unwrap_or(palette.text);
            let root = root.clone();
            div()
                .id(format!("editor-color-{index}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .h(ROW_HEIGHT)
                .hover(move |this| this.bg(fade(palette.accent, crate::gui::SOFT_ACCENT_FILL)))
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(move |_this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                        root.update(cx, |root, cx| {
                            root.pick_color(index);
                            cx.notify();
                        });
                        cx.notify();
                    }),
                )
                .child(div().w(px(14.)).h(px(14.)).flex_none().bg(swatch))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(color.hex.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(palette.text_muted)
                        .child(format!("×{}", color.count())),
                )
                .into_any_element()
        })
        .collect();
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(COLOR_STRIP_WIDTH))
            .overflow_y_scrollbar()
            .bg(palette.panel)
            .border_l_1()
            .border_color(palette.border)
            .children(rows)
            .into_any_element(),
    )
}

// Открытие окон из главного окна

/// Открыть окно просмотра. `None` — платформа не дала окно; тогда остаётся обычная панель, и это не
/// повод падать. Окно открывается через `gpui_kit::open_window`, а не сырым `cx.open_window`: тогда
/// у него есть `Root` — тема, фокус и будущие диалоги работают так же, как в главном окне
/// (`Multi Window`, gpui-kit).
pub fn open_viewer(
    cx: &mut gpui_kit::App,
    root: gpui_kit::Entity<NavigatorRoot>,
    parent: ParentWindow,
) -> Option<AnyWindowHandle> {
    let options = open_options(
        parent,
        CHILD_WINDOW_WIDTH,
        CHILD_WINDOW_HEIGHT,
        "Total Navigator — просмотр",
        cx,
    );
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| ViewerWindow::new(root.clone(), window, cx))
    })
    .ok()
    .map(|(handle, _content)| handle)
}

/// Открыть окно правки.
pub fn open_editor(
    cx: &mut gpui_kit::App,
    root: gpui_kit::Entity<NavigatorRoot>,
    parent: ParentWindow,
) -> Option<AnyWindowHandle> {
    let options = open_options(
        parent,
        CHILD_WINDOW_WIDTH,
        CHILD_WINDOW_HEIGHT,
        "Total Navigator — правка",
        cx,
    );
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| EditorWindow::new(root.clone(), window, cx))
    })
    .ok()
    .map(|(handle, _content)| handle)
}

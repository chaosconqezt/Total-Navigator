//! Отдельные окна просмотра (`F3`) и правки (`F4`) — перенос первой версии.
//!
//! В первой версии (`Copirust/crates/fm-ui/src/views/viewer.rs` и
//! `views/editor/mod.rs`) это были **свои окна**: своя шапка с названием файла,
//! размером и кнопками, моноширинный текст, зум `Ctrl+=`/`Ctrl+-`/`Ctrl+0`,
//! перенос строк `Alt+Z`, нижняя строка с позицией. Здесь то же самое, но данные
//! берутся из нашей модели: содержимое и клавиши решает `tn-shell`, окно только
//! рисует и пересылает нажатия.
//!
//! Почему отдельные окна, а не слои: слой внутри главного окна спорит за место с
//! панелями и закрывает их; в TC `F3`/`F4` открывают окно, которое можно
//! отодвинуть и смотреть рядом с панелями.

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, Bounds, FocusHandle, KeyDownEvent, ObjectFit, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, img, px, size,
};

use crate::gui::{NavigatorRoot, Palette, ansi_color, class_color, fade, hex_color, wheel_rows};
use crate::input::{Press, chord_text};
use crate::roles::DIM_OPACITY;

/// Строка файла кусками: если в ней есть ANSI — по цвету на фрагмент, иначе
/// одна деталь. Вырезанные коды приходят уже вырезанными из модели, поэтому
/// здесь только раскладка, а не разбор.
///
/// Начертание (`bold`, `underline`) пока не переносим: в логе важно, что
/// строка красная, а не каким шрифтом она набрана.
fn text_parts(palette: Palette, text: &str) -> Vec<gpui_kit::Div> {
    if !tn_core::highlight::has_ansi(text) {
        return vec![div().child(text.to_string())];
    }
    tn_core::highlight::parse_ansi(text)
        .into_iter()
        .map(|span| {
            let part = div().child(span.text);
            match span.style.color {
                Some(color) => part.text_color(ansi_color(palette, color)),
                None => part,
            }
        })
        .collect()
}

/// Высота шапки и нижней строки: одна на оба окна, чтобы они не «дышали».
const BAR_HEIGHT: f32 = 26.0;
/// Кегль шапки и нижней строки — тот же, что у главного окна: текст файла
/// живёт своим размером из темы, а хром не должен прыгать между окнами.
const CHROME_SIZE: f32 = 13.0;
/// Высота строки текста при зуме 100 %.
const LINE_HEIGHT: f32 = 18.0;
/// Шаги зума — как в первой версии (`theme::EDITOR_ZOOM_STEPS`).
const ZOOM_STEPS: [u16; 5] = [90, 100, 110, 125, 150];
/// Зум по умолчанию.
const ZOOM_DEFAULT: u16 = 100;

/// Шрифт текста: моноширинный из темы (`Consolas` на Windows, `Menlo` на macOS,
/// `DejaVu Sans Mono` на Linux). Имена шрифтов не пишем руками — тема уже
/// выбрала установленный на машине.
fn mono_font(cx: &gpui_kit::App) -> (SharedString, f32) {
    let theme = cx.theme();
    (
        theme.mono_font_family.clone(),
        f32::from(theme.mono_font_size),
    )
}

/// Высота строки растёт вместе с зумом: иначе при 125–150 % соседние строки
/// наезжают друг на друга, хотя сама буква уже выросла.
fn line_height(zoom: u16) -> f32 {
    LINE_HEIGHT * f32::from(zoom) / 100.0
}

/// Сколько строк текста помещается между шапкой и нижней строкой. Модель
/// получает это число: иначе прокрутка считала бы по высоте главного окна и
/// прятала конец файла за краем.
fn text_rows(window: &Window, zoom: u16) -> usize {
    let available = (f32::from(window.viewport_size().height) - BAR_HEIGHT * 2.0).max(0.0);
    ((available / line_height(zoom)).floor() as usize).max(1)
}

/// Геометрия окна: своё окно на весь экран не нужно, но и крошечным его делать
/// незачем — в первой версии окна просмотра и правки были примерно такими.
fn open_options(width: f32, height: f32, title: &str, cx: &mut gpui_kit::App) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        ..WindowOptions::default()
    }
}

// ---- Просмотр -----------------------------------------------------------

/// Окно просмотра. Живёт, пока в модели открыт просмотр.
pub struct ViewerWindow {
    root: gpui_kit::Entity<NavigatorRoot>,
    focus: FocusHandle,
    /// Шаг зума и перенос строк — состояние окна, а не модели: это вид, а не файл.
    zoom: u16,
    wrap: bool,
    /// Смена модели (поиск, прокрутка из другого окна, вотчер) обязана дойти до
    /// этого окна: чтение `Entity` в `render` само подписки не создаёт.
    _root_changes: gpui_kit::Subscription,
}

impl ViewerWindow {
    fn new(
        root: gpui_kit::Entity<NavigatorRoot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let root_changes = cx.observe(&root, |_, _, cx| cx.notify());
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
            zoom: ZOOM_DEFAULT,
            wrap: false,
            _root_changes: root_changes,
        }
    }

    /// Зум текста: только строки, шапка и статус остаются одного кегля.
    fn zoom_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let index = ZOOM_STEPS
            .iter()
            .position(|step| *step == self.zoom)
            .unwrap_or(1) as isize;
        let next = (index + delta).clamp(0, ZOOM_STEPS.len() as isize - 1) as usize;
        self.zoom = ZOOM_STEPS[next];
        cx.notify();
    }

    /// Перенос длинных строк: `Alt+Z` и клик по «перенос» в шапке делают одно
    /// и то же — это состояние окна, модель о нём не знает.
    fn wrap_toggle(&mut self, cx: &mut Context<Self>) {
        self.wrap = !self.wrap;
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let text = chord_text(Press::new(
            &event.keystroke.key,
            modifiers.control,
            modifiers.alt,
            modifiers.shift,
        ));
        match text.as_deref() {
            Some("ctrl-=") | Some("ctrl-shift-=") | Some("ctrl-+") => self.zoom_by(1, cx),
            Some("ctrl--") => self.zoom_by(-1, cx),
            Some("ctrl-0") => {
                self.zoom = ZOOM_DEFAULT;
                cx.notify();
            }
            Some("alt-z") => self.wrap_toggle(cx),
            _ => {
                // Всё остальное — модели: там же, где протокол, живут стрелки,
                // страницы, поиск, `F8` по ошибкам и `Esc`.
                let Some(text) = text else { return };
                let closed = self.root.update(cx, |root, cx| {
                    root.send_key(&text);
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
    }
}

impl Render for ViewerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let palette = gpui_kit_theme::active_palette(cx);
        // Моноширинный шрифт — требование пользователя: имена строк и текст
        // столбиком, как в первой версии. Размер шапки не наследуется от текста.
        let (mono, base) = mono_font(cx);
        let text_size = px(base * f32::from(self.zoom) / 100.0);
        let row_height = px(line_height(self.zoom));
        let rows_visible = text_rows(window, self.zoom);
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
        let root = self.root.read(cx);
        let shell = root.shell();
        let title = shell
            .viewer_title()
            .unwrap_or_else(|| "просмотр".to_string());
        let file_name = shell
            .viewer()
            .and_then(|viewer| viewer.path().file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "просмотр".to_string());
        window.set_window_title(&format!("{file_name} — Total Navigator — просмотр"));
        // Картинка: та же модель сообщает формат и размеры, а окно рисует файл
        // элементами `img` — так `F3` показывает изображение, а не hex-дамп.
        // Строки при этом пустые: содержимое уже показано картинкой.
        let image = shell
            .viewer_image()
            .map(|(path, info)| (path.to_path_buf(), info.clone()));
        let rows = if image.is_some() {
            Vec::new()
        } else {
            shell.viewer_rows()
        };
        let (position, mode, line_count) = match shell.viewer() {
            Some(viewer) => (
                (viewer.scroll() + 1).min(viewer.line_count().max(1)),
                if viewer.binary() { "hex" } else { "текст" },
                viewer.line_count(),
            ),
            None => (0, "—", 0),
        };
        let hit = shell.viewer().and_then(|viewer| viewer.hit());
        // ANSI первой версии: кнопка есть только там, где в файле есть цвета.
        let ansi = shell.viewer_ansi_enabled();
        let has_ansi = shell.viewer_has_ansi();
        let external = shell.viewer_external_change();
        let wrap = self.wrap;
        let caption = format!("{} %", self.zoom);

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .text_color(palette.text)
            .text_size(px(CHROME_SIZE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            // Колесо листает файл так же, как `wheel down 3` в протоколе:
            // строки считает модель, окно только пересылает.
            .on_scroll(
                cx.listener(|this, event: &gpui_kit::ScrollEvent, _window, cx| {
                    let rows = wheel_rows(event);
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
            // Шапка: название, режим, зум и кнопки — как в первой версии.
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(BAR_HEIGHT))
                    .px_2()
                    .bg(palette.panel)
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(palette.text_muted)
                            .child(mode),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(palette.text_muted)
                            .child(caption),
                    )
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .text_color(if self.wrap {
                                palette.folder
                            } else {
                                palette.text_muted
                            })
                            .child("перенос")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.wrap_toggle(cx);
                                }),
                            ),
                    )
                    .children(has_ansi.then(|| {
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .text_color(if ansi {
                                palette.folder
                            } else {
                                palette.text_muted
                            })
                            .child(if ansi { "ANSI" } else { "без ANSI" })
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.viewer_toggle_ansi();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            )
                    }))
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .child("Esc")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.send_key("escape");
                                        cx.notify();
                                    });
                                    window.remove_window();
                                }),
                            ),
                    ),
            )
            // Файл изменили снаружи: показываем это до `F5`, а не после.
            .children(external.then(|| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(BAR_HEIGHT))
                    .px_2()
                    .bg(fade(palette.warning, 0.16))
                    .text_color(palette.warning)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child("файл изменён снаружи"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .child("Перечитать (F5)")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.viewer_reload();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
            }))
            // Текст: моноширинный, номер строки своей колонкой.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .font_family(mono)
                    .text_size(text_size)
                    .line_height(row_height)
                    .children(rows.iter().map(move |row| {
                        let matched = hit.is_some_and(|line| row.number.trim() == line.to_string());
                        let color = class_color(palette, row.class)
                            .unwrap_or(palette.text);
                        let mut line = div().flex().flex_row().w_full().px_2();
                        if wrap {
                            // Перенос: высота строки свободная, иначе вторая
                            // половина логической строки обрезалась бы.
                            line = line.items_start().py_1();
                        } else {
                            line = line.h(row_height).items_center();
                        }
                        if matched {
                            line = line.bg(fade(palette.accent, 0.7));
                        }
                        line.child(
                            div()
                                .w(px(64.))
                                .flex_shrink_0()
                                .text_color(palette.text_muted)
                                .child(row.number.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .when(wrap, |this| this.whitespace_normal())
                                .when(!wrap, |this| this.whitespace_nowrap())
                                .text_color(color)
                                // Цвета файла: модель отдаёт строку как есть, а
                                // куски и оттенки раскладывает окно. Без этого
                                // `Ctrl+Shift+A` показывал бы сырые `\x1b[31m`.
                                .children(text_parts(palette, &row.text)),
                        )
                    })),
            )
            // Картинка: файл целиком, вписанный в окно; подпись — формат и размеры
            // (то же, что в заголовке окна, но перед глазами).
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
                    .child(div().flex_none().text_color(palette.text_muted).child(caption))
            }))
            // Нижняя строка: где мы в файле.
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(BAR_HEIGHT))
                    .px_2()
                    .border_t_1()
                    .border_color(palette.border)
                    .text_color(fade(palette.text_muted, DIM_OPACITY))
                    .child(format!("строка {position} из {line_count}"))
                    .child(
                        "Ctrl+= / Ctrl+- — кегль · Alt+Z — перенос · Ctrl+Shift+A — ANSI · F5 — перечитать · F8 — ошибка · Esc — закрыть",
                    ),
            )
    }
}

// ---- Правка -------------------------------------------------------------

/// Окно правки: тот же каркас, что у просмотра, плюс каретка и статус «изменён».
pub struct EditorWindow {
    root: gpui_kit::Entity<NavigatorRoot>,
    focus: FocusHandle,
    zoom: u16,
    /// Проверка, внешняя правка и курсор меняются в модели — окно обязано
    /// услышать это, а не ждать следующего нажатия.
    _root_changes: gpui_kit::Subscription,
}

impl EditorWindow {
    fn new(
        root: gpui_kit::Entity<NavigatorRoot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let root_changes = cx.observe(&root, |_, _, cx| cx.notify());
        // Крестик окна не должен молча терять несохранённые правки: грязный
        // буфер — вето на закрытие, чистый закрывается сразу.
        let closing = root.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            // Грязный буфер — вето сейчас, без обновления модели. Чистый
            // закрываем отложенно, как и просмотр.
            if closing
                .read(cx)
                .shell()
                .editor()
                .is_some_and(|editor| editor.is_dirty())
            {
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
            zoom: ZOOM_DEFAULT,
            _root_changes: root_changes,
        }
    }

    fn zoom_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let index = ZOOM_STEPS
            .iter()
            .position(|step| *step == self.zoom)
            .unwrap_or(1) as isize;
        let next = (index + delta).clamp(0, ZOOM_STEPS.len() as isize - 1) as usize;
        self.zoom = ZOOM_STEPS[next];
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let text = chord_text(Press::new(
            &event.keystroke.key,
            modifiers.control,
            modifiers.alt,
            modifiers.shift,
        ));
        match text.as_deref() {
            Some("ctrl-=") | Some("ctrl-shift-=") | Some("ctrl-+") => self.zoom_by(1, cx),
            Some("ctrl--") => self.zoom_by(-1, cx),
            Some("ctrl-0") => {
                self.zoom = ZOOM_DEFAULT;
                cx.notify();
            }
            _ => {
                let Some(text) = text else { return };
                // Ввод и клавиши правки решает модель (`tn-shell`): здесь только
                // пересылка — так окно и протокол не расходятся.
                let closed = self.root.update(cx, |root, cx| {
                    root.send_key(&text);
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
    }
}

impl Render for EditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let palette = gpui_kit_theme::active_palette(cx);
        let (mono, base) = mono_font(cx);
        let text_size = px(base * f32::from(self.zoom) / 100.0);
        let row_height = px(line_height(self.zoom));
        let rows_visible = text_rows(window, self.zoom);
        // Как и в просмотре: высота окна применяется отложенно, а не из кадра.
        if self.root.read(cx).shell().viewer_capacity() != rows_visible {
            let root = self.root.clone();
            cx.defer(move |cx| {
                root.update(cx, |root, cx| {
                    if root.shell().editor().is_some() {
                        root.set_viewer_rows(rows_visible);
                        cx.notify();
                    }
                });
            });
        }

        let root = self.root.read(cx);
        let shell = root.shell();
        let title = shell.editor_title().unwrap_or_else(|| "правка".to_string());
        let file_name = shell
            .editor()
            .and_then(|editor| editor.path().file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "правка".to_string());
        window.set_window_title(&format!("{file_name} — Total Navigator — правка"));
        let rows = shell.editor_rows();
        let top = shell.editor_window_top();
        let check = shell.editor_check_label();
        let error_line = shell.editor_error_line();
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
        let external = shell.editor_external_change();
        let (cursor_row, cursor_col, dirty, total) = match shell.editor() {
            Some(editor) => {
                let (row, col) = editor.cursor();
                (row, col, editor.is_dirty(), editor.buffer().line_count())
            }
            None => (0, 0, false, 0),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .text_color(palette.text)
            .text_size(px(CHROME_SIZE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(BAR_HEIGHT))
                    .px_2()
                    .bg(palette.panel)
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(if dirty {
                                palette.mark
                            } else {
                                palette.text
                            })
                            .child(title),
                    )
                    .children(check.map(|label| {
                        div()
                            .flex_none()
                            .text_color(if error_line.is_some() {
                                palette.mark
                            } else {
                                palette.text_muted
                            })
                            .child(label)
                    }))
                    // Кодировка: клик — следующая по списку (`editor_cycle_encoding`).
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .text_color(palette.text_muted)
                            .child(encoding)
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_cycle_encoding();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    // Концы строк: клик переключает LF и CRLF и метит буфер.
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .text_color(palette.text_muted)
                            .child(line_ending)
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_toggle_line_ending();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    // Режим «только чтение»: красный `RO`, пока запись запрещена.
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .text_color(if read_only {
                                palette.danger
                            } else {
                                palette.text_muted
                            })
                            .child(if read_only { "RO" } else { "RW" })
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_toggle_read_only();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(palette.text_muted)
                            .child(format!("{} %", self.zoom)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .child("F2")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.send_key("f2");
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .child("Esc")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.send_key("escape");
                                        cx.notify();
                                    });
                                    window.remove_window();
                                }),
                            ),
                    ),
            )
            // Баннер внешней правки: те же три выхода, что у окна первой версии.
            .children(external.then(|| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(BAR_HEIGHT))
                    .px_2()
                    .bg(fade(palette.warning, 0.16))
                    .text_color(palette.warning)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child("файл изменён снаружи"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .child("Перечитать")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_reload(true);
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .text_color(palette.danger)
                            .child("Перезаписать")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_overwrite();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .child("Игнорировать")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_ignore_external_change();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.))
                    .font_family(mono)
                    .text_size(text_size)
                    .line_height(row_height)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .children(rows.iter().enumerate().map(move |(offset, row)| {
                                let number = top + offset;
                                let caret = (number == cursor_row).then(|| {
                                    let head: String = row.text.chars().take(cursor_col).collect();
                                    let tail: String = row.text.chars().skip(cursor_col).collect();
                                    format!("{head}\u{258F}{tail}")
                                });
                                let text = caret.unwrap_or_else(|| row.text.clone());
                                let color = class_color(palette, row.class)
                                    .unwrap_or(palette.text);
                                // Маркер ошибки в поле номера: строка с ошибкой — с «!».
                                let number = if error_line == Some(number + 1) {
                                    format!("{}!", row.number.trim_end())
                                } else {
                                    row.number.clone()
                                };
                                let mut line = div()
                                    .flex()
                                    .flex_row()
                                    .w_full()
                                    .h(row_height)
                                    .items_center()
                                    .px_2();
                                if number_of(&row.number) == cursor_row {
                                    line =
                                        line.bg(fade(palette.accent, 0.55));
                                }
                                line.child(
                                    div()
                                        .w(px(64.))
                                        .flex_shrink_0()
                                        .text_color(palette.text_muted)
                                        .child(number),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_color(color)
                                        .child(text),
                                )
                            })),
                    )
                    .children(color_strip(&self.root, palette, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(BAR_HEIGHT))
                    .px_2()
                    .border_t_1()
                    .border_color(palette.border)
                    .text_color(fade(palette.text_muted, DIM_OPACITY))
                    .child(format!(
                        "стр {} кол {} · строк {total} · {encoding} · {line_ending}{}",
                        cursor_row + 1,
                        cursor_col + 1,
                        if read_only { " · только чтение" } else { "" }
                    ))
                    .child(if dirty {
                        "изменён · F2 — записать · F5 — перечитать · Esc — закрыть"
                    } else {
                        "сохранён · F2 — записать · F5 — перечитать · Esc — закрыть"
                    }),
            )
    }
}

/// HEX-палитра правки — полосой справа от текста, как в первой версии
/// (`fm-ui/views/editor/colors.rs`): квадрат цвета, `#RRGGBB`, число вхождений.
/// Клик открывает диалог замены — тот же путь, что у протокола.
fn color_strip(
    root: &gpui_kit::Entity<NavigatorRoot>,
    palette: Palette,
    cx: &mut Context<EditorWindow>,
) -> Option<gpui_kit::Div> {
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
                .h(px(LINE_HEIGHT))
                .cursor_pointer()
                .hover(move |this| this.bg(fade(palette.accent, 0.35)))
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
            .w(px(140.))
            .bg(palette.panel)
            .border_l_1()
            .border_color(palette.border)
            .children(rows),
    )
}

/// Номер строки из подписи `"{:>6}"`: нужен, чтобы подсветить строку каретки,
/// не заводя второй счётчик в вьюхе.
fn number_of(label: &str) -> usize {
    label.trim().parse::<usize>().unwrap_or(0).saturating_sub(1)
}

// ---- Открытие окон из главного окна -------------------------------------

/// Открыть окно просмотра. `None` — платформа не дала окно; тогда остаётся
/// обычная панель, и это не повод падать.
///
/// Окно открывается через `gpui_kit::open_window`, а не сырым `cx.open_window`:
/// тогда у него есть `Root` — тема, фокус и будущие диалоги/уведомления
/// работают так же, как в главном окне (`Multi Window`, gpui-kit).
pub fn open_viewer(
    cx: &mut gpui_kit::App,
    root: gpui_kit::Entity<NavigatorRoot>,
) -> Option<AnyWindowHandle> {
    let options = open_options(900.0, 620.0, "Total Navigator — просмотр", cx);
    gpui_kit::open_window(options, cx, move |window, cx| {
        // Окно открывается после главного, тему заново никто не ставит:
        // нативный заголовок Windows рисует из настроек персонализации, поэтому
        // прибиваем его к семейной роли руками.
        gpui_kit_theme::style_title_bar(window, cx);
        cx.new(|cx| ViewerWindow::new(root.clone(), window, cx))
    })
    .ok()
    .map(|(handle, _content)| handle)
}

/// Открыть окно правки.
pub fn open_editor(
    cx: &mut gpui_kit::App,
    root: gpui_kit::Entity<NavigatorRoot>,
) -> Option<AnyWindowHandle> {
    let options = open_options(900.0, 620.0, "Total Navigator — правка", cx);
    gpui_kit::open_window(options, cx, move |window, cx| {
        // То же, что у окна просмотра: нативный заголовок иначе остаётся серым.
        gpui_kit_theme::style_title_bar(window, cx);
        cx.new(|cx| EditorWindow::new(root.clone(), window, cx))
    })
    .ok()
    .map(|(handle, _content)| handle)
}

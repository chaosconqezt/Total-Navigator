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

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, Bounds, FocusHandle, KeyDownEvent, ObjectFit, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, img, px, size,
};

use crate::gui::{NavigatorRoot, Palette, ansi_color, class_color, fade, hex_color, wheel_rows};
use crate::input::{Press, chord_text};
use crate::roles::DIM_OPACITY;
use tn_core::command::Command;

/// Строка файла с ANSI-цветами: куски идут в один flex-ряд, поэтому цвета
/// остаются на одной строке, а не встают столбиком. Длинный кусок переносится
/// внутри себя (`min_w(0)`), иначе абзац лога уехал бы за край.
fn ansi_line(palette: Palette, text: &str, wrap: bool) -> gpui_kit::Div {
    if !tn_core::highlight::has_ansi(text) {
        return div().child(text.to_string());
    }
    let mut line = div().flex().flex_row().flex_wrap();
    for span in tn_core::highlight::parse_ansi(text) {
        let mut part = div().child(span.text);
        part = if wrap {
            part.min_w(px(0.))
        } else {
            part.flex_shrink_0()
        };
        if let Some(color) = span.style.color {
            part = part.text_color(ansi_color(palette, color));
        }
        line = line.child(part);
    }
    line
}

/// Вертикальный скроллбар для оконного показа строк: модель двигает окно
/// строками, а полоса показывает, где это окно стоит в файле.
fn scroll_bar(
    palette: Palette,
    total: usize,
    visible: usize,
    scroll: usize,
    track_height: f32,
) -> gpui_kit::Div {
    let total = total.max(1);
    let visible = visible.clamp(1, total);
    let track = track_height.max(1.0);
    let thumb_height = (track * visible as f32 / total as f32)
        .clamp(24.0_f32.min(track), track);
    let travel = (track - thumb_height).max(0.0);
    let last = total.saturating_sub(visible).max(1);
    let thumb_top = travel * (scroll.min(last) as f32 / last as f32);
    div()
        .flex_none()
        .relative()
        .w(px(10.))
        .h_full()
        .overflow_hidden()
        .bg(fade(palette.border, 0.5))
        .child(
            div()
                .absolute()
                .right(px(2.))
                .top(px(thumb_top))
                .w(px(6.))
                .h(px(thumb_height))
                .rounded(px(3.))
                .bg(palette.text_muted),
        )
}

/// Высота шапки и нижней строки: одна на оба окна, чтобы они не «дышали».
const BAR_HEIGHT: f32 = 26.0;
/// Кегль шапки и нижней строки — тот же, что у главного окна: текст файла
/// живёт своим размером из темы, а хром не должен прыгать между окнами.
const CHROME_SIZE: f32 = 13.0;
/// Высота строки текста при зуме 100 %.
const LINE_HEIGHT: f32 = 18.0;
/// Ширина колонки номеров: одна у просмотра и правки, иначе каретка и строки
/// начинались бы на разной вертикали.
const GUTTER_WIDTH: f32 = 64.0;
/// Полоса HEX-палитры справа от текста в правке.
const COLOR_STRIP_WIDTH: f32 = 140.0;
/// Ширина вертикального скроллбара.
const SCROLLBAR_WIDTH: f32 = 10.0;
/// Доля кегля, которую занимает моноширинный знак: нужна только для оценки
/// горизонтального сдвига и колонки под мышью, а не для вёрстки.
const MONO_ADVANCE: f32 = 0.6;
/// Ховер кнопки шапки: слабее строки списка, чтобы не спорить с текстом.
const CHROME_HOVER: f32 = 0.08;
/// Шаги зума — как в первой версии (`theme::EDITOR_ZOOM_STEPS`).
const ZOOM_STEPS: [u16; 5] = [90, 100, 110, 125, 150];
/// Зум по умолчанию.
const ZOOM_DEFAULT: u16 = 100;

/// Зум текста — состояние окна, а не файла. Одна арифметика на `F3` и `F4`:
/// шаги, границы и множитель не должны разъезжаться между окнами.
#[derive(Clone, Copy)]
struct Zoom(u16);

impl Zoom {
    const DEFAULT: Self = Self(ZOOM_DEFAULT);

    fn percent(self) -> u16 {
        self.0
    }

    fn scale(self) -> f32 {
        f32::from(self.0) / 100.0
    }

    /// Следующий шаг вверх (`1`) или вниз (`-1`); за границей стоит на месте.
    fn step(&mut self, delta: isize) {
        let index = ZOOM_STEPS
            .iter()
            .position(|step| *step == self.0)
            .unwrap_or(1) as isize;
        let next = (index + delta).clamp(0, ZOOM_STEPS.len() as isize - 1) as usize;
        self.0 = ZOOM_STEPS[next];
    }

    fn reset(&mut self) {
        self.0 = ZOOM_DEFAULT;
    }
}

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
fn line_height(zoom: Zoom) -> f32 {
    LINE_HEIGHT * zoom.scale()
}

/// Сколько строк текста помещается между шапкой и нижней строкой. Модель
/// получает это число: иначе прокрутка считала бы по высоте главного окна и
/// прятала конец файла за краем.
fn text_rows(window: &Window, zoom: Zoom, banner: bool) -> usize {
    let bars = if banner { 3.0 } else { 2.0 };
    let available = (f32::from(window.viewport_size().height) - BAR_HEIGHT * bars).max(0.0);
    ((available / line_height(zoom)).floor() as usize).max(1)
}

/// Колесо с `Ctrl` — это кегль, а не прокрутка. Одна и та же реакция у обоих
/// окон: вверх крупнее, вниз мельче.
fn wheel_zoom(event: &gpui_kit::ScrollEvent) -> Option<isize> {
    if !event.modifiers.control {
        return None;
    }
    let rows = wheel_rows(event);
    (rows != 0).then_some(if rows < 0 { 1 } else { -1 })
}

/// Верхняя шапка окна `F3`/`F4`: одна высота, отступы и граница.
fn chrome_bar(palette: Palette) -> gpui_kit::Div {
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
}

/// Название файла в шапке: `flex_1` и многоточие по краю, а не перенос шапки.
fn chrome_title(palette: Palette, title: String, dirty: bool) -> gpui_kit::Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(if dirty { palette.mark } else { palette.text })
        .child(title)
}

/// Немая подпись шапки: режим, кодировка, концы строк.
fn chrome_muted(palette: Palette, text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .flex_none()
        .text_color(palette.text_muted)
        .child(text.into())
}

/// Кликабельный переключатель: включённый — цветом папки, выключенный — немой.
fn chrome_toggle(palette: Palette, text: &str, active: bool) -> gpui_kit::Div {
    div()
        .flex_none()
        .cursor_pointer()
        .px_2()
        .text_color(if active {
            palette.folder
        } else {
            palette.text_muted
        })
        .hover(move |this| this.bg(fade(palette.text, CHROME_HOVER)))
        .child(text.to_string())
}

/// Кликабельная команда шапки (`F2`, `Esc`): тот же ритм, что у переключателя.
fn chrome_action(palette: Palette, text: &str) -> gpui_kit::Div {
    div()
        .flex_none()
        .cursor_pointer()
        .px_2()
        .text_color(palette.text)
        .hover(move |this| this.bg(fade(palette.text, CHROME_HOVER)))
        .child(text.to_string())
}

/// Бейдж кегля: `125 %`.
fn zoom_badge(palette: Palette, zoom: Zoom) -> gpui_kit::Div {
    div()
        .flex_none()
        .text_color(palette.text_muted)
        .child(format!("{} %", zoom.percent()))
}

/// Баннер «файл изменён снаружи»: текст и три выхода добавляет окно.
fn external_banner(palette: Palette) -> gpui_kit::Div {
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
}

/// Нижняя строка окна: где мы в файле и что можно нажать.
fn status_bar(palette: Palette) -> gpui_kit::Div {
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
}

/// Строка текста с кареткой: знак под кареткой (или пробел в конце строки)
/// рисуется плашкой. Вставленный в текст `▏` сдвигал бы всю строку на символ,
/// а плашка двигает только фон.
fn editor_line_text(
    palette: Palette,
    text: &str,
    caret: Option<usize>,
) -> gpui_kit::Div {
    let Some(index) = caret else {
        return div().child(text.to_string());
    };
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(index).collect();
    let at = chars.next();
    let tail: String = chars.collect();
    let mut line = div().flex().flex_row();
    if !head.is_empty() {
        line = line.child(div().flex_none().child(head));
    }
    line = line.child(
        div()
            .flex_none()
            .bg(palette.accent)
            .text_color(palette.content)
            .child(at.map_or_else(|| " ".to_string(), |ch| ch.to_string())),
    );
    if !tail.is_empty() {
        line = line.child(div().flex_none().child(tail));
    }
    line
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
        let has_markup = shell.viewer_has_markup();
        let raw = shell.viewer_raw_enabled();
        // Красивый рендер Markdown: `TextView` получает исходник целиком, а не
        // окно строк с номерами. Строки модели нужны исходнику и обычному тексту.
        let markdown = shell
            .viewer()
            .filter(|viewer| viewer.has_markup() && !viewer.raw())
            .map(|viewer| (viewer.path().to_path_buf(), viewer.raw_text()));
        let rows = if image.is_some() || markdown.is_some() {
            Vec::new()
        } else {
            shell.viewer_rows()
        };
        let (position, mode, line_count, scroll) = match shell.viewer() {
            Some(viewer) => (
                (viewer.scroll() + 1).min(viewer.line_count().max(1)),
                if viewer.binary() {
                    "hex"
                } else if markdown.is_some() {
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
        // ANSI первой версии: кнопка есть только там, где в файле есть цвета.
        let ansi = shell.viewer_ansi_enabled();
        let has_ansi = shell.viewer_has_ansi();
        let external = shell.viewer_external_change();
        let raw_key = shell
            .shortcut_label(Command::ToggleViewerRaw)
            .unwrap_or_default();
        let wrap = self.wrap;
        let caption = format!("{} %", self.zoom);
        let track_height = line_height(self.zoom) * rows_visible as f32;
        let markdown_mode = markdown.is_some();
        let position_text = if markdown_mode {
            format!("{line_count} строк · разметка")
        } else {
            format!("строка {position} из {line_count}")
        };
        // Подпись клавиши — из эффективной карты, а не строкой: переназначение
        // `Ctrl+Shift+M` обязано дойти до этой подсказки.
        let raw_hint = if has_markup && !raw_key.is_empty() {
            format!("{raw_key} — исходник · ")
        } else {
            String::new()
        };
        let hint = format!(
            "Ctrl+колесо / Ctrl+± — кегль · Alt+Z — перенос · {raw_hint}Ctrl+Shift+A — ANSI · F5 — перечитать · F8 — ошибка · Esc — закрыть"
        );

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
            // строки считает модель, окно только пересылает. С `Ctrl` колесо
            // делает то же, что `Ctrl+±`: кегль текста, а не прокрутка.
            // В рендере Markdown листает сам `TextView`, модель не двигаем.
            .on_scroll(
                cx.listener(|this, event: &gpui_kit::ScrollEvent, _window, cx| {
                    let rows = wheel_rows(event);
                    if rows == 0 {
                        return;
                    }
                    if event.modifiers.control {
                        // Колесо вверх — крупнее: `wheel_rows` уже перевернул знак.
                        this.zoom_by(if rows < 0 { 1 } else { -1 }, cx);
                        return;
                    }
                    let rows_are_ours = {
                        let root = this.root.read(cx);
                        let shell = root.shell();
                        !shell.viewer_has_markup() || shell.viewer_raw_enabled()
                    };
                    if !rows_are_ours {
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
                    // Разметка ↔ исходник: только у `.md`, подпись — из общего
                    // реестра, цвет говорит, какой режим включён сейчас.
                    .children(has_markup.then(|| {
                        div()
                            .flex_none()
                            .cursor_pointer()
                            .px_2()
                            .text_color(if raw {
                                palette.folder
                            } else {
                                palette.text_muted
                            })
                            .child(tn_core::menu::bottom_title(Command::ToggleViewerRaw))
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _: &gpui_kit::MouseDownEvent, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.viewer_toggle_raw();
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
            // Рендер Markdown — один прокручиваемый документ без колонки номеров.
            // Исходник и обычный текст — окно строк модели с номерами и полосой.
            // У картинки текстового тела нет: она занимает окно целиком.
            .children(image.is_none().then(|| {
                if let Some((path, source)) = markdown {
                div()
                    .id(SharedString::from(format!(
                        "viewer-markdown-{}",
                        path.display()
                    )))
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .overflow_y_scrollbar()
                    .px_6()
                    .py_4()
                    .child(
                        TextView::markdown(
                            SharedString::from(format!(
                                "viewer-document-{}",
                                path.display()
                            )),
                            source,
                        )
                        .text_size(text_size)
                        .text_color(palette.text),
                    )
                    .into_any_element()
            } else {
                let mut text_column = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .font_family(mono)
                    .text_size(text_size)
                    .line_height(row_height);
                text_column = text_column.children(rows.iter().map(move |row| {
                    let matched = hit.is_some_and(|line| row.number.trim() == line.to_string());
                    let color = class_color(palette, row.class).unwrap_or(palette.text);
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
                        .child(ansi_line(palette, &row.text, wrap));
                    line.child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_color(palette.text_muted)
                            .child(row.number.clone()),
                    )
                    .child(body)
                }));
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(text_column)
                    .child(scroll_bar(
                        palette,
                        line_count,
                        rows_visible,
                        scroll,
                        track_height,
                    ))
                    .into_any_element()
                }
            }))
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
                    .child(position_text)
                    .child(hint),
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

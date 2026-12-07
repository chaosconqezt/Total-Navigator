//! Отдельные окна просмотра (`F3`) и правки (`F4`).
//! В первой версии это были свои окна со своей шапкой, моноширинным текстом, зумом
//! `Ctrl+=`/`Ctrl+-`/`Ctrl+0`, переносом `Alt+Z` и футером с позицией. Здесь то же, но данные из
//! модели: содержимое и клавиши решает `tn-shell`. Окна, а не слои: слой спорит за место с панелями
//! и закрывает их, а окно можно отодвинуть и смотреть рядом, как в TC.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{IconName, TitleBar};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, Bounds, CursorStyle, FocusHandle, HighlightStyle, Hsla, KeyDownEvent,
    ObjectFit, Rems, Rgba, SharedString, StrikethroughStyle, StyledText, Window, WindowBounds,
    WindowOptions, div, img, px, size,
};
use gpui_kit_theme::roles::title_bar_look;
use gpui_kit_theme::{
    RADIUS_CONTROL, ROW_HEIGHT, TEXT, TITLE_BAR_HEIGHT, TOOLBAR_CONTROL, TextToken as _,
};

use crate::dialog::{
    dialog_layer, progress_layer, theme_button, theme_icon_button, theme_toggle_button,
};
use crate::dropdown::{dropdown, dropdown_height, dropdown_layer, dropdown_row_px, menu_bar};
use crate::gui::{
    MENU_MIN_WIDTH, NavigatorRoot, Palette, ansi_color, class_color, fade, hex_color, wheel_rows,
};
use crate::input::{Press, chord_text, editor_key_text_with_char, layout_char};
use tn_core::command::Command;

/// Колонка знака под мышью: левый край текста — за полем номеров. Сдвиг окна
/// (`h_offset`) прибавляется последним, уже после отсечения отрицательных пикселей:
/// иначе `max(0)` применялось бы к `usize` и клик слева от текста давал бы гигантский столбец.
fn column_at_with(x: f32, h_offset: usize, char_width: f32, gutter: f32) -> usize {
    let offset = (x - gutter - 8.0).max(0.0);
    (offset / char_width).floor() as usize + h_offset
}

/// Ширина поля номеров у правки с учётом масштаба текста.
fn editor_gutter(zoom: Zoom) -> f32 {
    GUTTER_WIDTH * zoom.scale()
}

/// Ширина поля номеров у просмотра: в режиме чтения и в разметке его нет.
fn viewer_gutter(reading: bool, markdown_mode: bool, zoom: Zoom) -> f32 {
    if reading || markdown_mode {
        0.0
    } else {
        GUTTER_WIDTH * zoom.scale()
    }
}

/// Строка текста с кареткой, выделением и (при наличии) стилями Markdown — одна на оба окна.
///
/// Рисуется единым `StyledText` с `HighlightStyle`-диапазонами без дробления на отдельные `div`,
/// поэтому клик, протяжка и выделение никогда не вызывают сдвига букв или скачков переноса.
/// Каретка в режиме без переноса — абсолютная 2px-черта по ширине моноширинного знака; при
/// переносе — акцентная плашка на знаке под курсором.
#[allow(clippy::too_many_arguments)]
fn text_line(
    palette: Palette,
    text: &str,
    caret: Option<usize>,
    selected: Option<(usize, usize)>,
    marks: &[LineMark],
    runs: &[tn_core::markdown::Run],
    char_width: f32,
    wrap: bool,
) -> gpui_kit::Div {
    let mut chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let selection = selected
        .filter(|(start, end)| start < end)
        .map(|(start, end)| (start.min(len), end.min(len)));
    let caret = caret.map(|index| index.min(len));
    let marks: Vec<LineMark> = marks
        .iter()
        .filter_map(|mark| {
            let start = mark.start.min(len);
            let end = mark.end.min(len);
            (start < end).then_some(LineMark { start, end, ..*mark })
        })
        .collect();

    // В режиме переноса каретка за концом строки подсвечивается на добавленном пробеле;
    // без переноса каретка рисуется абсолютной чертой и строку не меняет вовсе.
    let wrap_caret_at_end = wrap && caret == Some(len);
    if wrap_caret_at_end {
        chars.push(' ');
    }
    let display_text: String = chars.iter().collect();
    let total_chars = chars.len();

    // Побайтовые смещения для каждого символа (`char_idx -> byte_offset`).
    let mut byte_offsets = Vec::with_capacity(total_chars + 1);
    let mut byte_pos = 0usize;
    for ch in &chars {
        byte_offsets.push(byte_pos);
        byte_pos += ch.len_utf8();
    }
    byte_offsets.push(byte_pos);

    // Диапазоны стилей Markdown в символьных координатах строки.
    let mut run_ranges: Vec<(usize, usize, tn_core::markdown::RunStyle)> = Vec::new();
    if !runs.is_empty() {
        let mut cursor_ch = 0usize;
        for run in runs {
            let rlen = run.text.chars().count();
            let start = cursor_ch.min(len);
            let end = (cursor_ch + rlen).min(len);
            if start < end && run.style != tn_core::markdown::RunStyle::Text {
                run_ranges.push((start, end, run.style));
            }
            cursor_ch += rlen;
        }
    }

    let wrap_caret_char = wrap.then_some(caret).flatten();
    let has_highlights = !run_ranges.is_empty()
        || !marks.is_empty()
        || selection.is_some()
        || wrap_caret_char.is_some();

    let styled = if has_highlights && total_chars > 0 {
        let mut boundaries = vec![0usize, total_chars];
        for (s, e, _) in &run_ranges {
            boundaries.push(*s);
            boundaries.push(*e);
        }
        for m in &marks {
            boundaries.push(m.start);
            boundaries.push(m.end);
        }
        if let Some((s, e)) = selection {
            boundaries.push(s);
            boundaries.push(e);
        }
        if let Some(c) = wrap_caret_char
            && c < total_chars
        {
            boundaries.push(c);
            boundaries.push(c + 1);
        }
        boundaries.sort_unstable();
        boundaries.dedup();

        let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
        for pair in boundaries.windows(2) {
            let s = pair[0];
            let e = pair[1];
            if s >= e {
                continue;
            }
            let mut style = HighlightStyle::default();
            let mut any = false;

            if let Some((_, _, run_style)) = run_ranges.iter().find(|(rs, re, _)| s >= *rs && e <= *re) {
                match run_style {
                    tn_core::markdown::RunStyle::Text => {}
                    tn_core::markdown::RunStyle::Strong => {
                        style.color = Some(readable_on(&palette, palette.accent));
                        any = true;
                    }
                    tn_core::markdown::RunStyle::Emphasis => {
                        style.color = Some(readable_on(&palette, palette.success));
                        any = true;
                    }
                    tn_core::markdown::RunStyle::Strike => {
                        style.color = Some(palette.text_muted);
                        style.strikethrough = Some(StrikethroughStyle {
                            thickness: px(1.0),
                            color: Some(palette.text_muted),
                        });
                        any = true;
                    }
                    tn_core::markdown::RunStyle::Code => {
                        style.color = Some(readable_on(&palette, palette.mark));
                        style.background_color = Some(palette.panel);
                        any = true;
                    }
                    tn_core::markdown::RunStyle::Link => {
                        style.color = Some(readable_on(&palette, palette.info));
                        any = true;
                    }
                }
            }
            if let Some(mark) = marks.iter().find(|m| s >= m.start && e <= m.end) {
                style.background_color = Some(mark.color);
                any = true;
            }
            if selection.is_some_and(|(ss, se)| s >= ss && e <= se) {
                style.background_color = Some(selection_bg(&palette));
                style.color = Some(palette.text);
                any = true;
            }
            if wrap_caret_char == Some(s) && e == s + 1 {
                style.background_color = Some(palette.accent);
                any = true;
            }
            if any {
                highlights.push((byte_offsets[s]..byte_offsets[e], style));
            }
        }
        StyledText::new(SharedString::from(display_text)).with_highlights(highlights)
    } else {
        StyledText::new(SharedString::from(display_text))
    };

    let mut container = div().relative().w_full().child(styled);
    if !wrap && let Some(col) = caret {
        container = container.child(
            div()
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .left(px(col as f32 * char_width))
                .w(px(CARET_WIDTH))
                .bg(palette.accent),
        );
    }
    container
}

/// Токен темы, читаемый на бумаге окна: тёмная и светлая палитры держат одни
/// роли с разной яркостью, и «яркий» акцент светлой темы на светлой бумаге
/// не читается (инлайн-код и ссылки в `F3` были почти невидимы на «Бумаге»).
/// Яркость ведём к бумаге: на светлой — не светлее 38 %, на тёмной — не темнее 55 %;
/// оттенок токена при этом сохраняется.
pub(crate) fn readable_on(palette: &Palette, color: Hsla) -> Hsla {
    let l = if palette.content.l > 0.5 {
        color.l.min(0.38)
    } else {
        color.l.max(0.55)
    };
    Hsla { l, ..color }
}

/// Плотность акцента под выделением: каретка — тот же цвет в полную силу, поэтому
/// выделение видно как «фон», а каретка как «точка» (одна палитра, два оттенка).
const SELECTION_ALPHA: f32 = 0.45;

/// Выделение — непрозрачный композит акцента над фоном окна. Полупрозрачная
/// плашка проигрывала фонам спанов (инлайн-код в разметке): непрозрачный
/// кусок `panel` перекрывал выделение, а поверх кода цвет смешивался.
pub(crate) fn selection_bg(palette: &Palette) -> Hsla {
    let fg = Rgba::from(fade(palette.accent, SELECTION_ALPHA));
    let bg = Rgba::from(palette.window);
    Hsla::from(Rgba {
        r: fg.r * fg.a + bg.r * (1.0 - fg.a),
        g: fg.g * fg.a + bg.g * (1.0 - fg.a),
        b: fg.b * fg.a + bg.b * (1.0 - fg.a),
        a: 1.0,
    })
}
/// Толщина каретки в окнах `F3`/`F4`: тонкая черта, а не плашка на знаке.
const CARET_WIDTH: f32 = 2.0;
/// Вхождения слова из двойного клика: мягче выделения, чтобы не спорить с ним.
const WORD_ALPHA: f32 = 0.25;
/// Пара скобок под кареткой: заметнее вхождений, но не выделение.
const BRACKET_ALPHA: f32 = 0.35;
/// Направляющая отступа в правке: тонкая линия, а не плашка.
const GUIDE_ALPHA: f32 = 0.45;

/// Кусок строки, который красится не выделением и не кареткой: вхождение слова из
/// двойного клика или скобка из пары под кареткой. Границы приходят из модели
/// (`word.matches`, `editor_bracket_pair`), окно только красит — своей арифметики нет.
#[derive(Clone, Copy)]
struct LineMark {
    start: usize,
    end: usize,
    color: Hsla,
}

/// Строка поиска в окне просмотра: запрос, счётчик совпадений и подсказка. Своя полоса, а не диалог
/// главного окна: диалог живёт в главном окне, и при открытом `F3` его пришлось бы искать за спиной.
fn search_bar(
    palette: Palette,
    _radius_control: gpui_kit::Pixels,
    query: &str,
    matches: usize,
    current: Option<usize>,
) -> gpui_kit::Div {
    let counter = if query.is_empty() {
        "введите запрос".to_string()
    } else if matches == 0 {
        "ничего не найдено".to_string()
    } else {
        format!("{} из {}", current.map(|n| n + 1).unwrap_or(1), matches)
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(ROW_HEIGHT)
        .flex_none()
        .px_2()
        .bg(palette.chrome)
        .border_b_1()
        .border_color(palette.border)
        .text_body()
        .child(
            div()
                .flex_none()
                .text_color(palette.text_muted)
                .child("поиск:"),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_row()
                .items_center()
                .px_1p5()
                .rounded(px(RADIUS_CONTROL))
                .bg(palette.content)
                .border_1()
                .border_color(palette.accent)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(palette.text)
                // Каретка — узкой плашкой после запроса, а не литералом `▏`: литерал
                // зависит от шрифта и читался как часть строки поиска.
                .child(query.to_string())
                .child(
                    div()
                        .w(px(1.5))
                        .h(TEXT)
                        .flex_none()
                        .bg(palette.accent),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_color(if matches == 0 && !query.is_empty() {
                    palette.mark
                } else {
                    palette.text_muted
                })
                .child(counter),
        )
        .child(
            div()
                .flex_none()
                .text_color(palette.text_muted)
                .child("Enter — искать · F3 / Shift+F3 — по совпадениям · Esc — закрыть"),
        )
}

/// Строка файла с ANSI-цветами: куски идут в один flex-ряд, поэтому цвета
/// остаются на одной строке, а не встают столбиком. Длинный кусок переносится
/// внутри себя (`min_w(0)`), иначе абзац лога уехал бы за край.
fn ansi_line(palette: Palette, text: &str, wrap: bool) -> gpui_kit::Div {
    if !tn_core::highlight::has_ansi(text) {
        return div().child(text.to_string());
    }
    let mut line = div().flex().flex_row().when(wrap, |this| this.flex_wrap());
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

/// Разметка Markdown уже разобрана моделью: используем единый `text_line` на `StyledText`,
/// чтобы стили, выделение и каретка не сдвигали строку.
fn markdown_line(
    palette: Palette,
    runs: &[tn_core::markdown::Run],
    char_width: f32,
    wrap: bool,
) -> gpui_kit::Div {
    let text: String = runs.iter().map(|run| run.text.as_str()).collect();
    text_line(palette, &text, None, None, &[], runs, char_width, wrap)
}

/// Геометрия трека приходит после раскладки, а место захвата живёт между кадрами.
#[derive(Clone, Default)]
pub(crate) struct ScrollPointer {
    pub(crate) bounds: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    pub(crate) origin_x: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    pub(crate) grab: std::rc::Rc<std::cell::Cell<Option<f64>>>,
}

trait ScrollHost: Sized + 'static {
    fn scroll_pointer(&self) -> &ScrollPointer;
    fn scroll_fraction(&mut self, fraction: f64, cx: &mut Context<Self>);
}

/// Общее поведение окон текста (`F3` и `F4`): клавиши, полоса поиска, клики и протяжка.
/// Скелет один и описан дефолтными методами; каждое окно даёт только свои точки:
/// вид окна, вызовы модели (`viewer_*`/`editor_*` у корня) и гаттер. До этого
/// `key` жил копиями в обоих окнах и расходился в мелочах — щит от чужой модалки
/// главного окна был только у правки; теперь расхождение видно в одном месте — хуках ниже.
trait TextWindowHost: Sized + 'static {
    /// Какое это окно для модели: `send_key_in`, меню, диалоги.
    fn window_kind(&self) -> tn_core::winmenu::WindowKind;
    /// Корень приложения: через него окно просит модель и шлёт ей клавиши.
    fn root_entity(&self) -> &gpui_kit::Entity<NavigatorRoot>;
    /// Строка поиска в окне: `Some` — полоса видна и забирает буквы себе.
    fn search_field(&mut self) -> &mut Option<String>;
    /// Меню по правой кнопке строки, если открыто.
    fn context_menu_field(&mut self) -> &mut Option<TextMenu>;
    /// Раздел меню окна, из которого собирается меню правой кнопки.
    fn context_section(&self) -> &'static str;
    /// Найти запрос дверью этого окна (`viewer_search`/`editor_search` у корня).
    fn apply_search(&mut self, query: &str, cx: &mut Context<Self>);
    /// Шаг по совпадениям (`F3`/`Shift+F3` из полосы поиска).
    fn step_search(&mut self, delta: isize, cx: &mut Context<Self>);
    /// Окно уже закрыто моделью: его надо убрать с экрана, а не ждать кадра.
    fn window_gone(&self, shell: &tn_shell::Shell) -> bool;
    /// Ширина поля номеров слева от текста при текущем зуме и режиме.
    fn pointer_gutter(&self, cx: &mut Context<Self>) -> f32;
    /// Клик в тексте дошёл до модели: число кликов решает она.
    fn pointer_click(&mut self, row: usize, column: usize, clicks: usize, cx: &mut Context<Self>);
    /// Протяжка мышью дошла до модели.
    fn pointer_drag(&mut self, row: usize, column: usize, cx: &mut Context<Self>);
    /// Границы видимого поля текста: по ним считается колонка под курсором.
    fn body_pointer(&self) -> &ScrollPointer;
    /// Текст клавиши для модели после полосы поиска: у просмотра — аккорд, у правки —
    /// аккорд или введённый символ (`editor_key_text_with_char`).
    fn final_key_text(&self, event: &KeyDownEvent) -> Option<String>;
    /// Клавиши, доступные при открытой полосе поиска: они не печатаются в запрос,
    /// а уходят модели. У правки сюда же — сохранение (`Ctrl+S`).
    fn search_passthrough(&self, text: Option<&str>) -> bool {
        matches!(text, Some("f5" | "f8" | "f10" | "f11" | "alt-z"))
    }

    /// Искать набранное: пустая строка — «ещё ничего не ввели», не ошибка.
    fn search_now(&mut self, cx: &mut Context<Self>) {
        let query = self.search_field().clone().unwrap_or_default();
        self.apply_search(&query, cx);
        cx.notify();
    }

    /// `F3`/`Shift+F3` из строки поиска: следующее и предыдущее совпадение.
    fn search_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.step_search(delta, cx);
        cx.notify();
    }

    /// Зум текста: шаг считает модель (`tn-shell`), окно только просит. Так `Ctrl+колесо`,
    /// `Ctrl+=` и `zoom_in` из протокола — одно число.
    fn zoom_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.root_entity().update(cx, |root, cx| {
            root.zoom_by(delta);
            cx.notify();
        });
        cx.notify();
    }

    /// Клик в тексте: колонку считаем по ширине моноширинного знака, модель
    /// подрезает её по длине строки. Число кликов решает она.
    fn click_text(
        &mut self,
        row: usize,
        x: f32,
        h_offset: usize,
        char_width: f32,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        let local_x = x - self.body_pointer().origin_x.get().unwrap_or(0.0);
        let gutter = self.pointer_gutter(cx);
        let column = column_at_with(local_x, h_offset, char_width, gutter);
        self.pointer_click(row, column, clicks, cx);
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
        let local_x = x - self.body_pointer().origin_x.get().unwrap_or(0.0);
        let gutter = self.pointer_gutter(cx);
        let column = column_at_with(local_x, h_offset, char_width, gutter);
        self.pointer_drag(row, column, cx);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let kind = self.window_kind();
        // Попап по правой кнопке — верхний слой окна: пока он открыт, `Esc` и стрелки ведут
        // его, а не текст (`I20`, как у меню окна).
        if self.context_menu_field().is_some() {
            let (lines, chords) = text_menu_lines(kind, self.context_section(), 0);
            let key = event.keystroke.key.to_lowercase();
            let handled = text_menu_key(self.context_menu_field(), &key, lines.len());
            // `Enter` — выбранный пункт: та же дверь, что у клавиши пункта.
            if key == "enter" {
                if let Some(menu) = self.context_menu_field().take() {
                    if let Some(chord) = chords.get(menu.selected).copied() {
                        self.root_entity().update(cx, |root, cx| {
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
            // Остальные клавиши попап забирает себе: текст и команды за открытым
            // меню не действуют.
            cx.notify();
            return;
        }
        let (overlay_open, text_entry, foreign_modal_open) = {
            let root = self.root_entity().read(cx);
            let shell = root.shell();
            let own_dialog = shell.dialog().is_some()
                && shell.dialog_owner() == tn_shell::DialogOwner::Window(kind);
            let foreign_modal_open = (shell.dialog().is_some_and(|dialog| dialog.is_modal())
                && !own_dialog)
                || shell.palette().is_some()
                || shell.keys_screen().is_some();
            let text_entry = own_dialog;
            let overlay_open = text_entry || shell.window_menu_is_open(kind);
            (overlay_open, text_entry, foreign_modal_open)
        };
        // Модалка главного окна (диалог, палитра, экран клавиш) закрывает оба окна:
        // `Esc` не должен идти через дочернее окно и подменять чужой диалог.
        if foreign_modal_open {
            return;
        }
        if overlay_open && window.has_focused_input(cx) {
            // GPUI Kit Input владеет обычным вводом. Окно маршрутизирует только `Esc`,
            // чтобы модальный слой закрылся, не дублируя команды текста и каретки.
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                self.root_entity().update(cx, |root, cx| {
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
                let root = self.root_entity().read(cx);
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
                self.root_entity().update(cx, |root, cx| {
                    root.window_menu_close(kind);
                    cx.notify();
                });
                self.apply_search("", cx);
                *self.search_field() = Some(String::new());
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
                self.root_entity().update(cx, |root, cx| {
                    root.send_key_in(kind, &text);
                    cx.notify();
                });
            }
            return;
        }
        // Открытая полоса поиска забирает клавиши себе: буква идёт в запрос, а не
        // в текст. Пунктуация может не иметь имени привязки, но всё равно является
        // вводом — не отбрасываем её до этой ветки.
        if self.search_field().is_some() {
            let text = chord_text(Press::new(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
            ));
            let find_shortcut = text.as_deref().is_some_and(|text| {
                self.root_entity()
                    .read(cx)
                    .shell()
                    .shortcut_matches(Command::FindText, text)
            });
            match text.as_deref() {
                Some("escape") => {
                    *self.search_field() = None;
                    cx.notify();
                }
                _ if find_shortcut => {
                    *self.search_field() = None;
                    cx.notify();
                }
                Some("enter") => self.search_now(cx),
                Some("f3") => self.search_step(1, cx),
                Some("shift-f3") => self.search_step(-1, cx),
                Some("space") => {
                    if let Some(query) = self.search_field().as_mut() {
                        query.push(' ');
                    }
                    self.search_now(cx);
                }
                Some("backspace") => {
                    if let Some(query) = self.search_field().as_mut() {
                        query.pop();
                    }
                    self.search_now(cx);
                }
                _ => {
                    // Команды самого окна остаются доступны при открытой полосе поиска.
                    if self.search_passthrough(text.as_deref()) {
                        if let Some(chord) = text.as_deref() {
                            self.root_entity().update(cx, |root, cx| {
                                root.send_key_in(kind, chord);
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
                        if let Some(query) = self.search_field().as_mut() {
                            query.push(ch);
                        }
                        self.search_now(cx);
                    }
                }
            }
            return;
        }
        let Some(text) = self.final_key_text(event) else { return };
        // Всё — модели, включая кегль и перенос: там же, где протокол, живут стрелки,
        // страницы, поиск и `F8` по ошибкам. Окно ничего не решает само — иначе
        // клавиша и протокол расходились бы.
        let find_shortcut = self
            .root_entity()
            .read(cx)
            .shell()
            .shortcut_matches(Command::FindText, &text);
        if find_shortcut {
            self.apply_search("", cx);
            *self.search_field() = Some(String::new());
            cx.notify();
            return;
        }
        self.root_entity().update(cx, |root, cx| {
            // Клавиша идёт в это окно: `press` увёл бы её в правку под ним.
            root.send_key_in(kind, &text);
            // Главное окно тоже должно узнать: иначе оно прорисует панели со
            // старым состоянием и не уберёт нашу ручку.
            cx.notify();
        });
        if self.window_gone(self.root_entity().read(cx).shell()) {
            window.remove_window();
        } else {
            cx.notify();
        }
    }
}

/// Движение обрабатывается на корне окна, а не только над узким треком:
/// при выходе указателя в текст захват не пропадает и текст не выделяется.
fn scroll_pointer_move<V: ScrollHost>(
    this: &mut V,
    event: &gpui_kit::MouseMoveEvent,
    total: usize,
    visible: usize,
    scroll: usize,
    cx: &mut Context<V>,
) {
    let pointer = this.scroll_pointer().clone();
    if event.pressed_button != Some(gpui_kit::MouseButton::Left) {
        pointer.grab.set(None);
        return;
    }
    let (Some(grab), Some((top, height))) = (pointer.grab.get(), pointer.bounds.get()) else {
        return;
    };
    let y = f64::from(f32::from(event.position.y) - top);
    if let Some(fraction) = tn_core::textwin::ScrollTrack::new(height.into(), total, visible, scroll)
        .and_then(|track| track.fraction(y, grab))
    {
        this.scroll_fraction(fraction, cx);
    }
}

/// Полоса измеряет реальный трек после раскладки. И рисунок, и мышь пользуются
/// одной геометрией; при изменении высоты запрашивается следующий кадр.
fn scroll_bar<V: ScrollHost>(
    id: &'static str,
    palette: Palette,
    total: usize,
    visible: usize,
    scroll: usize,
    // Риски на треке: `(строка с нуля, цвет)` — совпадения поиска и строка ошибки.
    // Строки считает модель (`track_lines`, `error_line`), окно только красит.
    marks: &[(usize, Hsla)],
    pointer: ScrollPointer,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let height = pointer
        .bounds
        .get()
        .map(|(_, height)| height)
        .unwrap_or(0.0);
    let track = tn_core::textwin::ScrollTrack::new(height.into(), total, visible, scroll);
    // Пиксель риски — та же доля хода, что у ползунка: одна арифметика на полосу.
    let ticks: Vec<_> = if height > 0.0 && total > 0 {
        marks
            .iter()
            .map(|(line, color)| {
                let fraction = (*line as f64 / total as f64).clamp(0.0, 1.0);
                div()
                    .absolute()
                    .right(px(0.))
                    .top(px((fraction * f64::from(height)) as f32))
                    .w(px(4.))
                    .h(px(2.))
                    .bg(*color)
            })
            .collect()
    } else {
        Vec::new()
    };
    let measured = pointer.clone();
    let weak = cx.weak_entity();
    div()
        // Измерение объявлено **до** `.id(...)`: `on_children_prepainted` — метод `Div`, а `id`
        // делает его `Stateful<Div>`, у которого такого метода нет (`gpui-kit` 0.12).
        .on_children_prepainted(move |bounds, _window, cx| {
            let next = bounds.first().map(|bounds| {
                (f32::from(bounds.origin.y), f32::from(bounds.size.height))
            });
            let old_height = measured.bounds.get().map(|(_, height)| height);
            measured.bounds.set(next);
            if old_height != next.map(|(_, height)| height) {
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |_this, cx| cx.notify());
                });
            }
        })
        .id(id)
        .flex_none()
        .w(px(SCROLLBAR_WIDTH))
        .h_full()
        .bg(fade(palette.border, 0.5))
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(move |this: &mut V, event: &gpui_kit::MouseDownEvent, _window, cx| {
                let pointer = this.scroll_pointer().clone();
                pointer.grab.set(None);
                let Some((top, height)) = pointer.bounds.get() else {
                    return;
                };
                let Some(track) =
                    tn_core::textwin::ScrollTrack::new(height.into(), total, visible, scroll)
                else {
                    return;
                };
                let y = f64::from(f32::from(event.position.y) - top);
                let Some(grab) = track.grab_offset(y) else {
                    return;
                };
                pointer.grab.set(Some(grab));
                if let Some(fraction) = track.fraction(y, grab) {
                    this.scroll_fraction(fraction, cx);
                }
            }),
        )
        // Единственный ребёнок занимает весь трек — его реальные границы измеряются выше.
        // Риски идут **до** ползунка: ползунок главнее и перекрывает их собой.
        .child(
            div()
                .relative()
                .w_full()
                .h_full()
                .overflow_hidden()
                .children(ticks)
                .children(track.map(|track| {
                    div()
                        .absolute()
                        .right(px(2.))
                        .top(px(track.thumb_top as f32))
                        .w(px(6.))
                        .h(px(track.thumb_height as f32))
                        .rounded(px(gpui_kit_theme::RADIUS_CONTROL))
                        .bg(palette.text_muted)
                })),
        )
}

/// Ширина колонки оглавления 180 = 45 шагов сетки 4 px.
/// Ширина одна: колонка не тянется мышью, потому что своей ручки у неё нет.
const OUTLINE_WIDTH: f32 = 180.0;
/// Шапка и тулбар — ровно высота иконочной кнопки темы: полоса не может быть ниже контрола.
const CHROME_BAR_REMS: Rems = TOOLBAR_CONTROL;

/// Высота полосы шапки/футера/тулбара **при том же масштабе**, что и текст.
///
/// Раньше она бралась от системного кегля и от зума не зависела: при 200 % текст
/// вырастал вдвое, а шапка, футер и тулбар оставались прежней высоты — окно теряло
/// До трети места под текст, и «видно N строк» не совпадало с глазами.
fn chrome_bar_px(window: &Window, zoom: Zoom) -> f32 {
    f32::from(CHROME_BAR_REMS.to_pixels(window.rem_size())) * zoom.scale()
}

fn row_px(window: &Window) -> f32 {
    f32::from(ROW_HEIGHT.to_pixels(window.rem_size()))
}
/// Высота строки текста при зуме 100 %.
const LINE_HEIGHT: f32 = 18.0;

/// Режим чтения: строки выше в 1.25 раза, текст — в колонке `READING_WIDTH` px.
/// 760 px моноширинного текста — это ~80 знаков, та самая «книжная» мера.
/// Воздух по краям — как у панелей, а не как у страницы: боковой 12, сверху и снизу по 8
/// (отсюда суммарный `READING_VERTICAL_PADDING`), иначе колонка читалась как веб-статья.
const READING_LINE_FACTOR: f32 = 1.25;
const READING_WIDTH: f32 = 760.0;
const READING_SIDE_PADDING: f32 = 12.0;
/// Суммарный вертикальный отступ колонки чтения: по 8 px сверху и снизу (`py_2`).
const READING_VERTICAL_PADDING: f32 = 16.0;
/// Ширина колонки номеров: одна у просмотра и правки, иначе каретка и строки
/// начинались бы на разной вертикали.
const GUTTER_WIDTH: f32 = 64.0;
/// Предел одной порции сведений в футере: длинное имя кодировки или «показано начало»
/// не выдавливают подсказки за край, а обрезаются многоточием внутри своей порции.
const STATUS_FACT_WIDTH: f32 = 220.0;
/// Полоса HEX-палитры справа от текста в правке.
const COLOR_STRIP_WIDTH: f32 = 140.0;
/// Ширина вертикального скроллбара.
const SCROLLBAR_WIDTH: f32 = 10.0;
/// Пределы кегля: те же, что у таблицы шагов в модели (`tn-shell`,
/// `TEXT_ZOOM_STEPS`). Окно их не выбирает — оно только не рисует за ними,
/// если число пришло откуда-то ещё.
const ZOOM_MIN: u16 = 50;
const ZOOM_MAX: u16 = 200;

/// Кегль текста, каким его видит окно: процент из модели и множитель. Число живёт в `tn-shell`
/// (`state` показывает его протоколу, I16), окно только переводит его в пиксели; шаги и границы —
/// там же: разъехавшийся кегль `F3`/`F4` был ровно тем, что чинилось.
#[derive(Clone, Copy)]
struct Zoom(u16);

impl Zoom {
    fn new(percent: u16) -> Self {
        Self(percent.clamp(ZOOM_MIN, ZOOM_MAX))
    }

    fn percent(self) -> u16 {
        self.0
    }

    fn scale(self) -> f32 {
        f32::from(self.0) / 100.0
    }
}

/// Шрифт текста: семейство моноширинное из темы (`Consolas` на Windows, `Menlo` на macOS,
/// `DejaVu Sans Mono` на Linux), а кегль — токен `TEXT` темы, тот же, что у панелей
/// (`text_body` главного окна): при зуме 100 % текст `F3`/`F4` равен панельному, как и
/// обещает `TEXT_ZOOM_DEFAULT` в модели. Имена шрифтов не пишем руками — тема уже
/// выбрала установленный на машине.
fn mono_font(cx: &gpui_kit::App, window: &Window) -> (SharedString, f32) {
    let theme = cx.theme();
    (
        theme.mono_font_family.clone(),
        f32::from(TEXT.to_pixels(window.rem_size())),
    )
}

/// Во сколько раз заголовок разметки крупнее основного текста: структура
/// видна размером, а не только цветом. `HighlightStyle` размер куска не несёт,
/// поэтому окно задаёт кегль всей строке (`windows/viewer.rs`), а таблица
/// масштабов одна на оба окна — здесь.
fn heading_factor(level: u8) -> f32 {
    match level {
        1 => 1.55,
        2 => 1.4,
        3 => 1.28,
        4 => 1.18,
        5 => 1.1,
        _ => 1.05,
    }
}

/// Высота строки растёт вместе с зумом: иначе при 125–150 % соседние строки
/// наезжают друг на друга, хотя сама буква уже выросла. В режиме чтения строки выше в
/// `READING_LINE_FACTOR` раза — и **та же** функция считает видимые строки модели, иначе
/// прокрутка и число строк в окне разъехались бы на эту четверть.
fn line_height(zoom: Zoom, reading: bool) -> f32 {
    let factor = if reading { READING_LINE_FACTOR } else { 1.0 };
    LINE_HEIGHT * zoom.scale() * factor
}

/// Бумага окна текста: `System` — общая палитра программы (тема ОС), `Dark`/`Light` — семейные
/// документы темы, разрешённые в палитру один раз. Разбор документа в каждом кадре
/// был бы разбором TOML шестьдесят раз в секунду, поэтому результат помнится.
fn window_palette(paper: tn_core::textwin::TextPaper, cx: &gpui_kit::App) -> Palette {
    use std::sync::OnceLock;
    use tn_core::textwin::TextPaper;
    let active = || gpui_kit_theme::active_palette(cx);
    let mode = match paper {
        TextPaper::System => return active(),
        TextPaper::Dark => gpui_kit::component::theme::ThemeMode::Dark,
        TextPaper::Light => gpui_kit::component::theme::ThemeMode::Light,
    };
    static DARK: OnceLock<Option<Palette>> = OnceLock::new();
    static LIGHT: OnceLock<Option<Palette>> = OnceLock::new();
    let slot = if mode == gpui_kit::component::theme::ThemeMode::Dark {
        &DARK
    } else {
        &LIGHT
    };
    let resolved = slot.get_or_init(|| {
        gpui_kit_theme::embedded_documents()
            .ok()
            .and_then(|documents| {
                let document = if mode == gpui_kit::component::theme::ThemeMode::Dark {
                    documents.dark
                } else {
                    documents.light
                };
                document
                    .resolve(mode, &gpui_kit_theme::Overrides::default())
                    .ok()
            })
    });
    // Документа нет или он битый — честный откат на палитру программы, а не пустой фон.
    (*resolved).unwrap_or_else(active)
}

/// Сколько строк текста помещается между шапкой и нижней строкой. Модель
/// получает это число: иначе прокрутка считала бы по высоте главного окна и
/// прятала конец файла за краем.
fn text_rows(window: &Window, zoom: Zoom, banner: bool, has_toolbar: bool, reading: bool) -> usize {
    // Заголовок темы + шапка + футер; тулбар правки и баннер — когда они видны.
    // Меню окон `F3`/`F4` живёт в заголовке, отдельной строки у него нет.
    // В чтении тулбар скрыт; вертикальный `py_4` у колонки тоже отнимает место.
    // Шапка, футер и тулбар растут вместе с текстом: масштаб окна — один на всё
    // Высота строк панелей — своя, она от зума не зависит.
    let bar_h = chrome_bar_px(window, zoom);
    let r_h = row_px(window);
    let mut chrome = f32::from(TITLE_BAR_HEIGHT) + bar_h + r_h;
    if has_toolbar {
        chrome += bar_h;
    }
    if banner {
        chrome += bar_h;
    }
    if reading {
        chrome += READING_VERTICAL_PADDING; // `py_2`: по 8 px сверху и снизу.
    }
    let available = (f32::from(window.viewport_size().height) - chrome).max(0.0);
    ((available / line_height(zoom, reading)).floor() as usize).max(1)
}

/// Колесо с `Ctrl` — это кегль, а не прокрутка. Одна и та же реакция у обоих
/// окон: вверх крупнее, вниз мельче.
fn wheel_zoom(event: &gpui_kit::ScrollEvent) -> Option<isize> {
    if !event.modifiers.control {
        return None;
    }
    let rows = wheel_rows(event, 1.0);
    (rows != 0).then_some(if rows < 0 { 1 } else { -1 })
}

/// Верхняя шапка окна `F3`/`F4`: одна высота, отступы и граница.
fn chrome_bar(palette: Palette) -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(CHROME_BAR_REMS)
        .px_2()
        .bg(palette.chrome)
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

/// Группа действий шапки: `gap_1` внутри, `gap_2` до соседней группы. Порядок один на
/// `F3` и `F4` — переключатели, потом действия, потом закрытие.
fn chrome_actions() -> gpui_kit::Div {
    div().flex().flex_row().items_center().gap_1().flex_none()
}

/// Левая половина футера: сведения о файле. Место кончается — сведения ужимаются
/// многоточием, а не наезжают на подсказки справа (на скриншоте было `LFCtrl+F…`).
fn status_facts() -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .whitespace_nowrap()
}

/// Одна порция сведений в футере: своя ширина по тексту и обрезка многоточием.
fn status_fact(text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .flex_none()
        .max_w(px(STATUS_FACT_WIDTH))
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(text.into())
}

/// Правая половина футера: подсказки клавиш и кегль. Не сжимается — она коротка и
/// её пропажа хуже обрезки сведений.
fn status_hints() -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .flex_none()
        .whitespace_nowrap()
}

/// Баннер «файл изменён снаружи»: текст и три выхода добавляет окно.
fn external_banner(palette: Palette) -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(CHROME_BAR_REMS)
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

/// Нижняя строка окна: слева сведения о файле, справа подсказки и кегль.
///
/// Две группы, а не одна строка: у левой `flex_1` и обрезка, у правой своя ширина —
/// поэтому подсказки не наезжают на позицию и не уезжают за край окна.
fn status_bar(
    palette: Palette,
    radii: gpui_kit::Corners<gpui_kit::Pixels>,
) -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .h(ROW_HEIGHT)
        .px_2()
        .overflow_hidden()
        .bg(palette.chrome)
        .border_t_1()
        .border_color(palette.border)
        // Полоса касается нижних углов окна: свои радиусы, иначе фон закроет дугу рамки.
        .rounded_bl(radii.bottom_left)
        .rounded_br(radii.bottom_right)
        .text_color(palette.text_muted)
}

/// Что окно делает со своим меню: двери — в модели (`NavigatorRoot`), окна `F3` и `F4` отличаются
/// только `kind`. Полоса и раскрывашка собираются один раз на оба окна (`window_menu`) тем же
/// компонентом, что меню панелей (`dropdown::menu_bar` + `dropdown::dropdown`).
trait MenuHost: Sized + 'static {
    /// Нажатие или наведение на название раздела.
    fn menu_open_section(&mut self, index: usize, cx: &mut Context<Self>);
    /// Повторный клик по раскрытому разделу.
    fn menu_close(&mut self, cx: &mut Context<Self>);
    /// Мышь наведена на строку раскрывашки: курсор на неё.
    fn menu_hover_item(&mut self, item: usize, cx: &mut Context<Self>);
    /// Клик по строке: выполнить пункт, меню сворачивается (а «Выход» убирает и само окно).
    fn menu_run_item(&mut self, item: usize, window: &mut Window, cx: &mut Context<Self>);
}

/// Снимок меню окна из модели: разделы, раскрытый раздел и его строки. Читается один раз до
/// сборки: `root.read(cx)` держит `cx`, а слушателям полосы и раскрывашки нужен `&mut`.
#[derive(Clone)]
struct WindowMenuState {
    sections: Vec<(&'static str, &'static str)>,
    open: usize,
    shown: bool,
    lines: Vec<tn_core::menu::MenuLine>,
}

impl WindowMenuState {
    fn read(kind: tn_core::winmenu::WindowKind, shell: &tn_shell::Shell) -> Self {
        Self {
            sections: tn_core::winmenu::menus(kind)
                .iter()
                .map(|menu| (menu.id, menu.title))
                .collect(),
            open: shell.window_menu_section(kind),
            shown: shell.window_menu_is_open(kind),
            lines: shell.window_menu_lines(kind),
        }
    }
}

/// Меню окна: полоса разделов (`menu_bar`) и раскрывашка открытого раздела (`dropdown`) — тот же
/// компонент, что меню панелей («Справка» у правого края, строки высотой со строку панели, `✗` в
/// своей колонке). Клик по названию раскрывает или сворачивает (как `F10`), наведение при раскрытом
/// меню переводит на соседний раздел, как в TC.
///
/// Разделы живут в полосе заголовка темы — том же `TitleBar`, что у главного окна: хост кладёт
/// возвращённую полосу в `title_bar(..., Some(bar))`, поэтому попап начинается ровно под заголовком,
/// а справа остаются кнопки окна.
fn window_menu<V: MenuHost>(
    menu: &WindowMenuState,
    palette: Palette,
    window: &Window,
    menu_bar_visible: bool,
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
    cx: &mut Context<V>,
) -> (gpui_kit::Div, Option<gpui_kit::Div>) {
    let viewport = window.viewport_size();
    let viewport_width = f32::from(viewport.width);
    let viewport_height = f32::from(viewport.height);
    let bar_top = 0.0;
    // Полоса разделов — часть заголовка окна: её высота `TITLE_BAR_HEIGHT`, а не отдельная
    // строка под ним. Попап начинается под заголовком; в режиме чтения полосы меню нет,
    // поэтому и высота не резервируется.
    let bar_h = if menu_bar_visible { f32::from(TITLE_BAR_HEIGHT) } else { 0.0 };
    let dropdown_top = if menu_bar_visible {
        (bar_top + bar_h - 5.0).max(0.0)
    } else {
        bar_top
    };
    let dropdown_max_h = (viewport_height - dropdown_top - 8.0).max(0.0);
    let WindowMenuState {
        sections,
        open,
        shown,
        lines,
    } = menu;
    let (open, shown) = (*open, *shown);
    let bar = menu_bar(
        sections,
        shown.then_some(open),
        true,
        title_bar_look(&palette, window.is_window_active()).foreground,
        palette,
        std::rc::Rc::clone(&section_x),
        cx,
        move |this, index, _click_x, cx| {
            // Повторный клик по раскрытому разделу сворачивает меню — как `F10`.
            if shown && index == open {
                this.menu_close(cx);
            } else {
                this.menu_open_section(index, cx);
            }
        },
        move |this, index, cx| {
            if shown && index != open {
                this.menu_open_section(index, cx);
            }
        },
    );
    let menu_open = shown.then(|| {
        let anchor = section_x
            .borrow()
            .iter()
            .find(|(slot, _)| *slot == open)
            .map(|(_, x)| *x)
            .unwrap_or(0.0)
            .min((viewport_width - MENU_MIN_WIDTH).max(0.0));
        let need_scroll = dropdown_height(&lines, dropdown_row_px(f32::from(window.rem_size()))) > dropdown_max_h;
        let menu = dropdown(
            lines.clone(),
            anchor,
            // Под полосой заголовка: меню — его часть.
            dropdown_top,
            palette,
            None,
            cx,
            |this: &mut V, item: usize, cx: &mut Context<V>| this.menu_hover_item(item, cx),
            |this: &mut V, item: usize, window: &mut Window, cx: &mut Context<V>| {
                this.menu_run_item(item, window, cx);
            },
        );
        let content: gpui_kit::AnyElement = if need_scroll {
            menu.h(px(dropdown_max_h))
                .max_h(px(dropdown_max_h))
                .overflow_y_scrollbar()
                .into_any_element()
        } else {
            menu.into_any_element()
        };
        dropdown_layer(bar_top, bar_h, content, cx, |this: &mut V, cx| {
            this.menu_close(cx);
        })
    });
    (bar, menu_open)
}


/// Геометрия окна: своё окно на весь экран не нужно, но и крошечным его делать
/// Базовый размер отдельных окон просмотра (`F3`) и правки (`F4`). Если родительское окно
/// компактнее, дочернее поджимается к его рамке (`view::centered_in_parent`).
const CHILD_WINDOW_WIDTH: f32 = 900.0;
const CHILD_WINDOW_HEIGHT: f32 = 620.0;

/// Геометрия и монитор родительского окна (`Window::bounds()` + `Window::display()`), чтобы
/// дочерние окна `F3`/`F4` открывались строго по центру родителя на его мониторе, а не на
/// основном экране ОС.
#[derive(Clone, Copy, Debug)]
pub struct ParentWindow {
    pub bounds: Bounds<gpui_kit::Pixels>,
    pub display_id: Option<gpui_kit::DisplayId>,
}

impl ParentWindow {
    pub fn of(window: &Window, cx: &gpui_kit::App) -> Self {
        Self {
            bounds: window.bounds(),
            display_id: window.display(cx).map(|display| display.id()),
        }
    }
}

fn open_options(
    parent: ParentWindow,
    width: f32,
    height: f32,
    min_size: (f32, f32),
    title: &str,
    cx: &mut gpui_kit::App,
) -> WindowOptions {
    let parent_width = f32::from(parent.bounds.size.width);
    let parent_height = f32::from(parent.bounds.size.height);
    let bounds = if parent_width > 0.0 && parent_height > 0.0 {
        let rect = crate::view::centered_in_parent(
            crate::view::WindowRect {
                x: f32::from(parent.bounds.origin.x),
                y: f32::from(parent.bounds.origin.y),
                width: parent_width,
                height: parent_height,
            },
            width,
            height,
        );
        Bounds {
            origin: gpui_kit::point(px(rect.x), px(rect.y)),
            size: size(px(rect.width), px(rect.height)),
        }
    } else {
        Bounds::centered(parent.display_id, size(px(width), px(height)), cx)
    };
    let mut titlebar = TitleBar::title_bar_options();
    titlebar.title = Some(title.into());
    WindowOptions {
        titlebar: Some(titlebar),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(min_size.0), px(min_size.1))),
        display_id: parent.display_id,
        ..TitleBar::window_options()
    }
}

// Контекстное меню окон `F3`/`F4`

/// Где открыто меню по правой кнопке в окне `F3`/`F4` и какой пункт выбран.
///
/// Одно состояние на оба окна: строки — те же `tn_core::menu::MenuLine`, что у меню окна и
/// панелей (одна сетка, один компонент `dropdown`), поэтому попап не заводит своей вёрстки.
#[derive(Clone, Copy)]
pub(crate) struct TextMenu {
    /// Точка щелчка в координатах окна.
    pub at: (f32, f32),
    /// Выбранный пункт: мышь и стрелки правят одно и то же число, как в меню панелей.
    pub selected: usize,
}

impl TextMenu {
    pub(crate) fn at(x: f32, y: f32) -> Self {
        Self {
            at: (x, y),
            selected: 0,
        }
    }
}

/// Строки контекстного меню окна из раздела меню окна (`tn_core::winmenu`).
///
/// Подписи и клавиши берутся **у модели**, а не пишутся в окне: попап, меню окна и подсказки
/// обязаны говорить одно и то же (правило `ui_rules` про литералы клавиш). Работают только
/// пункты `WindowEntry::Key` — те, что и так нажимают клавишу; остальные (состояния,
/// переключатели, `✗`) в попап не едут, чтобы не обещать того, чего окно не сделает.
///
/// Возвращает и строки, и клавиши: `dropdown` берёт строки себе, а нажатие уходит той же
/// дверью, что и клавиша (`NavigatorRoot::send_key_in`).
pub(crate) fn text_menu_lines(
    kind: tn_core::winmenu::WindowKind,
    section: &str,
    selected: usize,
) -> (Vec<tn_core::menu::MenuLine>, Vec<&'static str>) {
    let mut lines: Vec<tn_core::menu::MenuLine> = Vec::new();
    let mut chords: Vec<&'static str> = Vec::new();
    for menu in tn_core::winmenu::menus(kind).iter().filter(|menu| menu.id == section) {
        for entry in menu.entries {
            if let tn_core::winmenu::WindowEntry::Key { label, chord } = entry {
                let index = lines.len();
                lines.push(tn_core::menu::MenuLine {
                    text: (*label).to_string(),
                    title: (*label).to_string(),
                    // Подпись клавиши — из той же записи модели, что нажимается.
                    key: tn_core::keys::Chord::parse(*chord).map(|chord| chord.label()),
                    missing: false,
                    marked: false,
                    selected: index == selected,
                    header: false,
                    selectable: true,
                    item: Some(index),
                });
                chords.push(*chord);
            }
        }
    }
    (lines, chords)
}

/// Один шаг по контекстному меню окна: `true` — клавишу забрал попап, в текст она не идёт.
pub(crate) fn text_menu_key(menu: &mut Option<TextMenu>, key: &str, items: usize) -> bool {
    let Some(current) = *menu else {
        return false;
    };
    match key {
        "escape" => {
            *menu = None;
            true
        }
        "up" | "arrowup" => {
            *menu = Some(TextMenu {
                selected: current.selected.saturating_sub(1),
                ..current
            });
            true
        }
        "down" | "arrowdown" => {
            *menu = Some(TextMenu {
                selected: (current.selected + 1).min(items.saturating_sub(1)),
                ..current
            });
            true
        }
        _ => false,
    }
}

/// Попап у мыши внутри окна `F3`/`F4`: тот же `dropdown`, что у меню окна и панелей, плюс
/// подложка, которая закрывает меню щелчком мимо.
///
/// Высота — по строкам, прокрутка — только если меню не влезает в окно, а у нижнего края окно
/// раскрывает меню вверх: одно правило с меню панелей (`gui::context_menu_panel`).
pub(crate) fn text_menu_layer<V: 'static>(
    lines: Vec<tn_core::menu::MenuLine>,
    at: (f32, f32),
    palette: Palette,
    // Высота полосы меню в заголовке: подложка не закрывает саму полосу, чтобы её пункты
    // оставались нажимаемыми, как у меню окна. Нет полосы (режим чтения) — `0.0`.
    bar_height: f32,
    window: &Window,
    cx: &mut Context<V>,
    on_hover: impl Fn(&mut V, usize, &mut Context<V>) + 'static,
    on_run: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> gpui_kit::Div {
    let viewport = window.viewport_size();
    let viewport_width = f32::from(viewport.width);
    let viewport_height = f32::from(viewport.height);
    let height = dropdown_height(&lines, dropdown_row_px(f32::from(window.rem_size())));
    let max_h = (viewport_height - 16.0).max(0.0);
    let anchor_x = at.0.min((viewport_width - MENU_MIN_WIDTH).max(0.0));
    let anchor_y = if at.1 + height <= viewport_height - 8.0 {
        at.1
    } else if at.1 - height >= 8.0 {
        at.1 - height
    } else {
        (viewport_height - height.min(max_h) - 8.0).max(0.0)
    };
    let menu = dropdown(lines, anchor_x, anchor_y, palette, None, cx, on_hover, on_run);
    let content: gpui_kit::AnyElement = if height > max_h {
        menu.h(px(max_h))
            .max_h(px(max_h))
            .overflow_y_scrollbar()
            .into_any_element()
    } else {
        menu.into_any_element()
    };
    dropdown_layer(0.0, bar_height, content, cx, on_close)
}

// Просмотр

/// Окно просмотра. Живёт, пока в модели открыт просмотр.

/// Правка и просмотр отличаются только `kind`.
macro_rules! menu_host {
    ($window:ty, $kind:expr, $is_closed:expr) => {
        impl MenuHost for $window {
            fn menu_open_section(&mut self, index: usize, cx: &mut Context<Self>) {
                self.root.update(cx, |root, cx| {
                    root.window_menu_open($kind, index);
                    cx.notify();
                });
                cx.notify();
            }

            fn menu_close(&mut self, cx: &mut Context<Self>) {
                self.root.update(cx, |root, cx| {
                    root.window_menu_close($kind);
                    cx.notify();
                });
                cx.notify();
            }

            fn menu_hover_item(&mut self, item: usize, cx: &mut Context<Self>) {
                if self.root.read(cx).shell().window_menu_item($kind) == Some(item) {
                    return;
                }
                self.root.update(cx, |root, cx| {
                    root.window_menu_select($kind, item);
                    cx.notify();
                });
                cx.notify();
            }

            fn menu_run_item(&mut self, item: usize, window: &mut Window, cx: &mut Context<Self>) {
                if self.intercept_menu_item(item, cx) {
                    return;
                }
                let closed = self.root.update(cx, |root, cx| {
                    root.window_menu_run($kind, item);
                    cx.notify();
                    let is_closed: fn(&tn_shell::Shell) -> bool = $is_closed;
                    is_closed(root.shell())
                });
                if closed {
                    window.remove_window();
                } else {
                    cx.notify();
                }
            }
        }
    };
}

impl ViewerWindow {
    /// «Поиск…» (`Ctrl+F`) в меню просмотра открывает полосу поиска в самом окне, как и клавиша.
    fn intercept_menu_item(&mut self, item: usize, cx: &mut Context<Self>) -> bool {
        let kind = tn_core::winmenu::WindowKind::Viewer;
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
        self.apply_search("", cx);
        self.search = Some(String::new());
        cx.notify();
        true
    }
}


mod editor;
mod preview;
mod tool;
mod viewer;

use preview::{PreviewBackend, preview_image};

pub use editor::{EditorWindow, open_editor, open_viewer};
pub use tool::open_tool;
pub use viewer::ViewerWindow;

//! Отдельные окна просмотра (`F3`) и правки (`F4`).
//! В первой версии это были свои окна со своей шапкой, моноширинным текстом, зумом
//! `Ctrl+=`/`Ctrl+-`/`Ctrl+0`, переносом `Alt+Z` и футером с позицией. Здесь то же, но данные из
//! модели: содержимое и клавиши решает `tn-shell`. Окна, а не слои: слой спорит за место с панелями
//! и закрывает их, а окно можно отодвинуть и смотреть рядом, как в TC.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::IconName;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, Bounds, FocusHandle, KeyDownEvent, ObjectFit, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, img, px, size,
};

use crate::dialog::{dialog_layer, theme_button, theme_icon_button};
use crate::dropdown::{dropdown, menu_bar};
use crate::dropdown::dropdown_layer;
use crate::gui::{
    MENU_BAR_HEIGHT, MENU_MIN_WIDTH, NavigatorRoot, Palette, TOOLBAR_HEIGHT, ansi_color,
    class_color, fade, hex_color, wheel_rows,
};
use crate::input::{Press, chord_text, editor_key_text_with_char, layout_char};
use crate::roles::DIM_OPACITY;
use tn_core::command::Command;

/// Сдвиг по горизонтали: начало строки срезается, когда перенос выключен. Знаки, а не байты: в UTF-8
/// сдвиг по байтам разрезал бы букву — окно показывало бы мусор вместо кириллицы.
fn shifted(text: &str, offset: usize, wrap: bool) -> String {
    if wrap || offset == 0 {
        return text.to_string();
    }
    text.chars().skip(offset).collect()
}

/// Колонка знака под мышью: левый край текста — за полем номеров. Сдвиг окна
/// (`h_offset`) прибавляется последним, уже после отсечения отрицательных пикселей:
/// иначе `max(0)` применялось бы к `usize` и клик слева от текста давал бы гигантский столбец.
fn column_at(x: f32, h_offset: usize, char_width: f32) -> usize {
    let offset = (x - GUTTER_WIDTH - 8.0).max(0.0);
    (offset / char_width).floor() as usize + h_offset
}

/// Строка текста с кареткой и выделением — одна на оба окна.
///
/// Каретка — плашка под знаком (вставленный `▏` сдвигал бы всю строку), выделение — тот же
/// акцент, что у плашки активной панели, только прозрачнее: человек видит выделение и каретку
/// одним цветом и различает их плотностью. Окно не считает ни одного числа — границы приходят
/// из модели (`state.viewer.selection` / `state.editor.selection`).
fn text_line(
    palette: Palette,
    text: &str,
    caret: Option<usize>,
    selected: Option<(usize, usize)>,
) -> gpui_kit::Div {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let selection = selected
        .filter(|(start, end)| start < end)
        .map(|(start, end)| (start.min(len), end.min(len)));
    let caret = caret.map(|index| index.min(len));
    if selection.is_none() && caret.is_none() {
        return div().child(text.to_string());
    }
    // Каретка за концом строки рисуется пробелом: строка не сдвигается.
    let total = if caret == Some(len) { len + 1 } else { len };
    let selected_at =
        |index: usize| selection.is_some_and(|(start, end)| index >= start && index < end);
    let mut line = div().flex().flex_row().flex_wrap();
    let mut index = 0;
    while index < total {
        let mut end = index + 1;
        while end < total && caret != Some(end) && selected_at(end) == selected_at(index) {
            end += 1;
        }
        let mut chunk: String = chars[index.min(len)..end.min(len)].iter().collect();
        if end > len {
            chunk.push(' ');
        }
        let mut cell = div().flex_none().child(chunk);
        if selected_at(index) {
            cell = cell
                .bg(fade(palette.accent, SELECTION_ALPHA))
                .text_color(palette.text);
        }
        if caret == Some(index) {
            cell = cell.bg(palette.accent).text_color(palette.content);
        }
        line = line.child(cell);
        index = end;
    }
    line
}

/// Плотность акцента под выделением: каретка — тот же цвет в полную силу, поэтому
/// выделение видно как «фон», а каретка как «точка» (одна палитра, два оттенка).
const SELECTION_ALPHA: f32 = 0.45;

/// Строка поиска в окне просмотра: запрос, счётчик совпадений и подсказка. Своя полоса, а не диалог
/// главного окна: диалог живёт в главном окне, и при открытом `F3` его пришлось бы искать за спиной.
fn search_bar(
    palette: Palette,
    radius_control: gpui_kit::Pixels,
    query: &str,
    matches: usize,
    current: Option<usize>,
) -> gpui_kit::Div {
    let counter = if query.trim().is_empty() {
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
        .h(px(BAR_HEIGHT))
        .flex_none()
        .px_2()
        .bg(palette.panel)
        .border_b_1()
        .border_color(palette.border)
        // Кегль полосы — общий кегль окна (`CHROME_SIZE`), не свой: правило
        // «один кегль» проверяет `tn-ui/tests/ui_rules.rs`.
        .text_size(px(CHROME_SIZE))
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
                .px_1p5()
                .rounded(radius_control)
                .bg(palette.content)
                .border_1()
                .border_color(palette.accent)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(palette.text)
                // Каретка — плашкой после запроса: так видно, что поле живое.
                .child(format!("{query}▏")),
        )
        .child(
            div()
                .flex_none()
                .text_color(if matches == 0 && !query.trim().is_empty() {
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

/// Геометрия трека приходит после раскладки, а место захвата живёт между кадрами.
#[derive(Clone, Default)]
struct ScrollPointer {
    bounds: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    grab: std::rc::Rc<std::cell::Cell<Option<f64>>>,
}

trait ScrollHost: Sized + 'static {
    fn scroll_pointer(&self) -> &ScrollPointer;
    fn scroll_fraction(&mut self, fraction: f64, cx: &mut Context<Self>);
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
    pointer: ScrollPointer,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let height = pointer
        .bounds
        .get()
        .map(|(_, height)| height)
        .unwrap_or(0.0);
    let track = tn_core::textwin::ScrollTrack::new(height.into(), total, visible, scroll);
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
        .child(
            div().relative().w_full().h_full().overflow_hidden().children(track.map(|track| {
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

/// Высота нижней строки и баннера: одна на оба окна, чтобы они не «дышали».
const BAR_HEIGHT: f32 = 26.0;
/// Высота шапки окна: иконочная кнопка `ICON_BUTTON_SIZE` (32 px, `FM-42`) и по 2 px сверху и
/// снизу. Футер остаётся `BAR_HEIGHT` — там только текст, и расти ему незачем.
const CHROME_BAR_HEIGHT: f32 = 36.0;
/// Кегль шапки и нижней строки — тот же, что у главного окна: текст файла
/// живёт своим размером из темы, а хром не должен прыгать между окнами.
const CHROME_SIZE: f32 = 13.0;
/// Высота строки текста при зуме 100 %.
const LINE_HEIGHT: f32 = 18.0;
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
/// Доля кегля, которую занимает моноширинный знак: нужна только для оценки
/// горизонтального сдвига и колонки под мышью, а не для вёрстки.
const MONO_ADVANCE: f32 = 0.6;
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
fn text_rows(window: &Window, zoom: Zoom, banner: bool, has_toolbar: bool) -> usize {
    // Шапка (с иконочными кнопками) + футер; баннер и тулбар правки — когда они есть.
    let mut chrome = CHROME_BAR_HEIGHT + BAR_HEIGHT + MENU_BAR_HEIGHT;
    if has_toolbar {
        chrome += TOOLBAR_HEIGHT;
    }
    if banner {
        chrome += CHROME_BAR_HEIGHT;
    }
    let available = (f32::from(window.viewport_size().height) - chrome).max(0.0);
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
        .h(px(CHROME_BAR_HEIGHT))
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
        .h(px(CHROME_BAR_HEIGHT))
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
fn status_bar(palette: Palette) -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .h(px(BAR_HEIGHT))
        .px_2()
        .overflow_hidden()
        .border_t_1()
        .border_color(palette.border)
        .text_color(fade(palette.text_muted, DIM_OPACITY))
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
fn window_menu<V: MenuHost>(
    menu: &WindowMenuState,
    palette: Palette,
    viewport_width: f32,
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
    cx: &mut Context<V>,
) -> (gpui_kit::Div, Option<gpui_kit::Div>) {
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
        let content = dropdown(
            lines.clone(),
            anchor,
            // Под полосой меню: шапка окна (с иконочными кнопками) + сама полоса.
            CHROME_BAR_HEIGHT + MENU_BAR_HEIGHT,
            palette,
            cx,
            |this: &mut V, item: usize, cx: &mut Context<V>| this.menu_hover_item(item, cx),
            |this: &mut V, item: usize, window: &mut Window, cx: &mut Context<V>| {
                this.menu_run_item(item, window, cx);
            },
        );
        dropdown_layer(CHROME_BAR_HEIGHT, MENU_BAR_HEIGHT, content, cx, |this: &mut V, cx| {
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
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: parent.display_id,
        ..WindowOptions::default()
    }
}

// ---- Просмотр -----------------------------------------------------------

/// Окно просмотра. Живёт, пока в модели открыт просмотр.
pub struct ViewerWindow {
    root: gpui_kit::Entity<NavigatorRoot>,
    focus: FocusHandle,
    focus_initialized: bool,
    scroll_pointer: ScrollPointer,
    /// Смена модели (поиск, прокрутка из другого окна, вотчер) обязана дойти до
    /// этого окна: чтение `Entity` в `render` само подписки не создаёт.
    _root_changes: gpui_kit::Subscription,
    /// Строка поиска в окне: `Ctrl+F` открывает, `Esc` закрывает, `Enter` ищет.
    /// `Some` — полоса видна и забирает буквы себе, иначе они уходили бы в
    /// привязки (`n` листало бы совпадения вместо того, чтобы печататься).
    search: Option<String>,
    /// Где отрисованы названия разделов меню (`x` в координатах окна): по ним раскрывашка
    /// встаёт под своим названием — так же, как меню панелей (`NavigatorRoot::section_x`).
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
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
            focus_initialized: false,
            scroll_pointer: ScrollPointer::default(),
            _root_changes: root_changes,
            search: None,
            section_x: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
        }
    }

    /// Искать набранное: пустая строка — не ошибка, а «ещё ничего не ввели».
    fn search_now(&mut self, cx: &mut Context<Self>) {
        let query = self.search.clone().unwrap_or_default();
        if query.trim().is_empty() {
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
            match text.as_deref() {
                Some("escape" | "ctrl-f") => {
                    self.search = None;
                    cx.notify();
                }
                Some("enter") => self.search_now(cx),
                Some("f3") => self.search_step(1, cx),
                Some("shift-f3") => self.search_step(-1, cx),
                Some("backspace") => {
                    if let Some(query) = self.search.as_mut() {
                        query.pop();
                    }
                    self.search_now(cx);
                }
                _ => {
                    // `Ctrl`/`Alt` — не буква: сочетание уходит дальше по слоям,
                    // а в поле попадает только чистый набор.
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
        // `Ctrl+F` — поиск в самом окне, как `viewer.find` первой версии (и то же — `Enter` на
        // «Поиск…» в раскрытом меню окна, чтобы диалог не открывался позади просмотра).
        let menu_runs_search = text == "enter" && {
            let root = self.root.read(cx);
            let shell = root.shell();
            let kind = tn_core::winmenu::WindowKind::Viewer;
            shell.window_menu_is_open(kind)
                && shell.window_menu_item(kind).is_some_and(|item| {
                    matches!(
                        tn_core::winmenu::menus(kind)[shell.window_menu_section(kind)]
                            .entries
                            .get(item),
                        Some(tn_core::winmenu::WindowEntry::Key { chord: "ctrl-f", .. })
                    )
                })
        };
        if text == "ctrl-f" || menu_runs_search {
            if menu_runs_search {
                self.root.update(cx, |root, cx| {
                    root.window_menu_close(tn_core::winmenu::WindowKind::Viewer);
                    cx.notify();
                });
            }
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
        let modal_open = self.root.read(cx).shell().dialog().is_some();
        if crate::input::should_focus_root(self.focus.is_focused(window), self.focus_initialized, modal_open) {
            window.focus(&self.focus, cx);
        }
        self.focus_initialized |= self.focus.is_focused(window);
        let palette = gpui_kit_theme::active_palette(cx);
        // Моноширинный шрифт — требование пользователя: имена строк и текст
        // столбиком, как в первой версии. Размер шапки не наследуется от текста.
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
        let row_height = px(line_height(zoom));
        let rows_visible = text_rows(window, zoom, external, false);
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
        let viewport_width = f32::from(window.viewport_size().width);
        let radius_control = cx.theme().radius;
        let active_dialog = self.root.read(cx).shell().dialog().cloned();
        let dialog_open = active_dialog.as_ref().map(|dialog| {
            dialog_layer(dialog, palette, cx, |this: &mut Self, action, cx| {
                this.root.update(cx, |root, cx| {
                    root.apply_dialog_action(action);
                    cx.notify();
                });
                cx.notify();
            })
        });
        let (menu_bar, menu_open) = {
            let state = WindowMenuState::read(
                tn_core::winmenu::WindowKind::Viewer,
                self.root.read(cx).shell(),
            );
            window_menu(
                &state,
                palette,
                viewport_width,
                std::rc::Rc::clone(&self.section_x),
                cx,
            )
        };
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
        window.set_window_title(&format!("{file_name} — Total Navigator — просмотр"));
        // Картинка: та же модель сообщает формат и размеры, а окно рисует файл
        // элементами `img` — так `F3` показывает изображение, а не hex-дамп.
        // Строки при этом пустые: содержимое уже показано картинкой.
        let image = shell
            .viewer_image()
            .map(|(path, info)| (path.to_path_buf(), info.clone()));
        let has_markup = shell.viewer_has_markup();
        let raw = shell.viewer_raw_enabled();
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
        // ANSI первой версии: кнопка есть только там, где в файле есть цвета.
        let ansi = shell.viewer_ansi_enabled();
        let has_ansi = shell.viewer_has_ansi();
        let raw_key = shell
            .shortcut_label(Command::ToggleViewerRaw)
            .unwrap_or_default();
        // Ширина моноширинного знака: по ней окно переводит `x` мыши в колонку. Числа
        // выделения считает модель — окно только передаёт точку.
        let char_width = base * zoom.scale() * MONO_ADVANCE;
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
        let fact_parts: Vec<String> = if let Some((_, info)) = image.as_ref() {
            vec![info.label(), file_size]
        } else if shell.viewer().is_some_and(|viewer| viewer.binary()) {
            vec!["hex".to_string(), position_text, file_size]
        } else {
            let mut parts = vec![position_text, file_size, encoding_label.to_string(), eol_label.to_string()];
            if cut_short {
                parts.push("показано начало".to_string());
            }
            if has_ansi && ansi {
                parts.push("ANSI".to_string());
            }
            parts
        };
        // Подпись клавиши — из эффективной карты, а не строкой: переназначение
        // `Ctrl+Shift+M` обязано дойти до этой подсказки.
        let raw_hint = if has_markup && !raw_key.is_empty() {
            format!("{raw_key} исходник · ")
        } else {
            String::new()
        };
        // Футер говорит о трёх главных клавишах, а не о всех: длинный хвост подсказок
        // вылезал за край и обрезался (`LFCtrl+F…`). Остальные — в меню и в подсказках
        // кнопок шапки, где у каждой клавиши своё место.
        let find_key = shell
            .shortcut_label(Command::FindText)
            .unwrap_or_else(|| "Ctrl+F".to_string());
        let wrap_key = shell
            .shortcut_label(Command::ToggleWrap)
            .unwrap_or_else(|| "Alt+Z".to_string());
        let refresh_key = shell.shortcut_label(Command::Refresh);
        let refresh_label = refresh_key.as_deref().unwrap_or("F5");
        let hint = format!("{find_key} поиск · {wrap_key} перенос · {raw_hint}{refresh_label} перечитать");

        div()
            .id("viewer-window-body")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .text_color(palette.text)
            .text_size(px(CHROME_SIZE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(move |this, event: &gpui_kit::MouseMoveEvent, _window, cx| {
                scroll_pointer_move(this, event, line_count, rows_visible, scroll, cx);
            }))
            .on_mouse_up(gpui_kit::MouseButton::Left, cx.listener(|this, _, _window, _cx| {
                this.scroll_pointer.grab.set(None);
            }))
            // Колесо листает файл так же, как `wheel down 3` в протоколе: строки считает модель, окно только
            // пересылает. С `Ctrl` колесо делает то же, что `Ctrl+±`: кегль текста, а не прокрутка.
            // Разметка листается так же, как текст: строки у обоих режимов одни и те же.
            .on_scroll(
                cx.listener(|this, event: &gpui_kit::ScrollEvent, _window, cx| {
                    if let Some(delta) = wheel_zoom(event) {
                        this.zoom_by(delta, cx);
                        return;
                    }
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
            // Шапка: слева название и режим, справа действия штатными кнопками темы.
            // Порядок один на `F3` и `F4`: переключатели → действия → закрытие.
            .child(
                chrome_bar(palette)
                    .child(chrome_title(palette, title, false))
                    .child(chrome_muted(palette, mode))
                    .child(
                        chrome_actions()
                            .children((image.is_none()).then(|| {
                                theme_icon_button("viewer-search", IconName::Search).outline().tooltip(tn_core::menu::tooltip(
                                        "Найти",
                                        shell.shortcut_label(Command::FindText).as_deref(),
                                    ))
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.search = Some(String::new());
                                    cx.notify();
                                }))
                            }))
                            .children(has_markup.then(|| {
                                theme_button(
                                    "viewer-raw",
                                    tn_core::menu::bottom_title(Command::ToggleViewerRaw),
                                )
                                .outline()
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
                                theme_button("viewer-wrap", "Перенос")
                                    .outline()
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
                                theme_button("viewer-ansi", "ANSI")
                                    .outline()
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
                            }))
                            .child(
                                theme_icon_button("viewer-close", IconName::Close).outline().tooltip(tn_core::menu::tooltip(
                                        "Закрыть",
                                        Some(tn_core::menu::CLOSE_KEY),
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let closed = this.root.update(cx, |root, cx| {
                                            root.close_viewer();
                                            cx.notify();
                                            root.shell().viewer().is_none()
                                        });
                                        if closed {
                                            window.remove_window();
                                        }
                                    })),
                            ),
                    ),
            )
            // Меню под заголовком: названия разделов; пункты открытого раздела —
            // раскрывашкой поверх файла (последним ребёнком, как меню панелей).
            .child(menu_bar)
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
                        .font_family(mono)
                        .text_size(text_size)
                        .line_height(row_height);
                    // Строки собираем сразу: `cx.listener` ниже берёт `cx` на время вызова,
                    // и ленивый итератор утащил бы ссылку в замыкание, а футер снова берёт `cx`.
                    text_column = text_column.children(rows.iter().enumerate().map(|(index, row)| {
                        let matched = hit.is_some_and(|line| row.number.trim() == line.to_string());
                        let color = class_color(palette, row.class).unwrap_or(palette.text);
                        // Номер строки в файле: каретка и выделение живут в координатах
                        // файла, а не окна.
                        let row_abs = scroll + index;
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
                                    }
                                },
                            ));
                        // Сдвиг по горизонтали: окно показывает строку с
                        // `width_shift`-го знака, когда перенос выключен.
                        let visible_text = shifted(&row.text, width_shift, wrap);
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
                            .child(if caret.is_some() || selected.is_some() {
                                text_line(palette, &visible_text, caret, selected)
                            } else {
                                ansi_line(palette, &visible_text, wrap)
                            });
                        // В разметке номеров нет (как в Lister), но колонка остаётся: её
                        // ширину вычитает `column_at`, и клик иначе попадал бы на слово левее.
                        line.child(
                            div()
                                .w(px(GUTTER_WIDTH))
                                .flex_shrink_0()
                                .text_color(palette.text_muted)
                                .child(if markdown_mode {
                                    String::new()
                                } else {
                                    row.number.clone()
                                }),
                        )
                        .child(body)
                    }).collect::<Vec<_>>());
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .child(text_column)
                        .child(scroll_bar(
                            "viewer-scrollbar",
                            palette,
                            line_count,
                            rows_visible,
                            scroll,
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
                    .child(status_facts().children(fact_parts.into_iter().map(status_fact)))
                    .child(
                        status_hints()
                            .child(hint)
                            .child(format!("{} %", zoom.percent())),
                    ),
            )
            // Раскрывашка меню и модальный диалог — поверх файла и футера.
            .children(menu_open)
            .children(dialog_open)
    }
}

/// Двери меню окна в модель: всё — через `NavigatorRoot`, окно само ничего не решает.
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
    /// Клик в тексте просмотра: колонку считаем по ширине моноширинного знака, сдвиг окна
    /// прибавляется последним. Число кликов решает модель: `1` — каретка, `2` — слово,
    /// `3` — строка. Строка — та, что нарисована (`scroll + index`), а не номер в кадре.
    fn click_text(
        &mut self,
        row: usize,
        x: f32,
        h_offset: usize,
        char_width: f32,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        let column = column_at(x, h_offset, char_width);
        self.root.update(cx, |root, cx| {
            root.viewer_pointer_click(row, column, clicks);
            cx.notify();
        });
        cx.notify();
    }

    /// Протяжка мышью в просмотре: якорь стоит на месте нажатия, каретка идёт за курсором,
    /// разряд (знак, слово, строка) — от последнего клика.
    fn drag_text(
        &mut self,
        row: usize,
        x: f32,
        h_offset: usize,
        char_width: f32,
        cx: &mut Context<Self>,
    ) {
        let column = column_at(x, h_offset, char_width);
        self.root.update(cx, |root, cx| {
            root.viewer_pointer_drag(row, column);
            cx.notify();
        });
        cx.notify();
    }

    /// «Поиск…» (`Ctrl+F`) в меню просмотра открывает полосу поиска в самом окне, как и клавиша.
    fn intercept_menu_item(&mut self, item: usize, cx: &mut Context<Self>) -> bool {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let is_search = {
            let root = self.root.read(cx);
            let section = root.shell().window_menu_section(kind);
            matches!(
                tn_core::winmenu::menus(kind)[section].entries.get(item),
                Some(tn_core::winmenu::WindowEntry::Key { chord: "ctrl-f", .. })
            )
        };
        if !is_search {
            return false;
        }
        self.root.update(cx, |root, cx| {
            root.window_menu_close(kind);
            cx.notify();
        });
        self.search = Some(String::new());
        cx.notify();
        true
    }
}

impl EditorWindow {
    fn intercept_menu_item(&mut self, _item: usize, _cx: &mut Context<Self>) -> bool {
        false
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

// ---- Правка -------------------------------------------------------------

/// Окно правки: тот же каркас, что у просмотра, плюс каретка и статус «изменён».
pub struct EditorWindow {
    root: gpui_kit::Entity<NavigatorRoot>,
    focus: FocusHandle,
    focus_initialized: bool,
    scroll_pointer: ScrollPointer,
    /// Проверка, внешняя правка и курсор меняются в модели — окно обязано
    /// услышать это, а не ждать следующего нажатия.
    _root_changes: gpui_kit::Subscription,
    /// `Root` забирает Tab до `on_key_down`; подписка живёт вместе с окном.
    _tab_interceptor: gpui_kit::Subscription,
    /// Где отрисованы названия разделов меню — якорь раскрывашки (как у просмотра).
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
}

impl EditorWindow {
    fn new(
        root: gpui_kit::Entity<NavigatorRoot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let root_changes = cx.observe(&root, |_, _, cx| cx.notify());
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
            if !editor_focus.is_focused(window) {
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
            _root_changes: root_changes,
            _tab_interceptor: tab_interceptor,
            section_x: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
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

    /// Перенос длинных строк в правке: `Alt+Z` и кнопка в шапке. У просмотра это было, у правки — нет:
    /// длинная строка уезжала за край, и добраться до её конца можно было только горизонтальной прокруткой.
    fn wrap_toggle(&mut self, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.wrap_toggle();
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
        let column = column_at(x, h_offset, char_width);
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
        let column = column_at(x, h_offset, char_width);
        self.root.update(cx, |root, cx| {
            root.editor_pointer_drag(row, column);
            cx.notify();
        });
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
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
        let modal_open = self.root.read(cx).shell().dialog().is_some();
        if crate::input::should_focus_root(self.focus.is_focused(window), self.focus_initialized, modal_open) {
            window.focus(&self.focus, cx);
        }
        self.focus_initialized |= self.focus.is_focused(window);
        let palette = gpui_kit_theme::active_palette(cx);
        let (mono, base) = mono_font(cx);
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
        let row_height = px(line_height(zoom));
        let rows_visible = text_rows(window, zoom, external, true);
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
        let viewport_width = f32::from(window.viewport_size().width);
        let toolbar_items = self.root.read(cx).shell().editor_toolbar();
        let toolbar = editor_toolbar_bar(palette, toolbar_items, cx);
        let active_dialog = self.root.read(cx).shell().dialog().cloned();
        let dialog_open = active_dialog.as_ref().map(|dialog| {
            dialog_layer(dialog, palette, cx, |this: &mut Self, action, cx| {
                this.root.update(cx, |root, cx| {
                    root.apply_dialog_action(action);
                    cx.notify();
                });
                cx.notify();
            })
        });
        let (menu_bar, menu_open) = {
            let state = WindowMenuState::read(
                tn_core::winmenu::WindowKind::Editor,
                self.root.read(cx).shell(),
            );
            window_menu(
                &state,
                palette,
                viewport_width,
                std::rc::Rc::clone(&self.section_x),
                cx,
            )
        };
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
        window.set_window_title(&os_title);
        let rows = shell.editor_rows();
        let top = shell.editor_window_top();
        // Выделение — из модели: те же границы, что видит протокол
        // (`state.editor.selection`), окно ничего не считает само.
        let selection = shell.editor_selection();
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
        let refresh_key = shell.shortcut_label(Command::Refresh);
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
        let char_width = base * zoom.scale() * MONO_ADVANCE;
        let strip = if shell.editor_colors().is_empty() {
            0.0
        } else {
            COLOR_STRIP_WIDTH
        };
        let text_area =
            f32::from(window.viewport_size().width) - GUTTER_WIDTH - 16.0 - SCROLLBAR_WIDTH - strip;
        let visible_cols = ((text_area / char_width).floor() as usize).max(1);
        // При переносе горизонтального сдвига нет: строка ломается по краю, и
        // сдвиг срезал бы её начало, показывая середину вместо целого.
        let h_offset = if wrap {
            0
        } else {
            cursor_col.saturating_sub(visible_cols.saturating_sub(1))
        };

        div()
            .id("editor-window-body")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .text_color(palette.text)
            .text_size(px(CHROME_SIZE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(move |this, event: &gpui_kit::MouseMoveEvent, _window, cx| {
                scroll_pointer_move(this, event, total, rows_visible, top, cx);
            }))
            .on_mouse_up(gpui_kit::MouseButton::Left, cx.listener(|this, _, _window, _cx| {
                this.scroll_pointer.grab.set(None);
            }))
            // Колесо листает файл, как `editor scroll down 3` в протоколе;
            // с `Ctrl` — меняет кегль теми же шагами, что `Ctrl+±`.
            .on_scroll(
                cx.listener(|this, event: &gpui_kit::ScrollEvent, _window, cx| {
                    if let Some(delta) = wheel_zoom(event) {
                        this.zoom_by(delta, cx);
                        return;
                    }
                    let rows = wheel_rows(event);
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
            // Шапка: слева название и метка «изменён», справа действия — тот же порядок,
            // что у просмотра: переключатели → действия → закрытие. Кодировка и концы строк
            // переехали из футера сюда иконками: там они были кнопками в `BUTTON_WIDTH` и
            // выдавливали подсказки, а сведения о файле остаются в футере текстом.
            .child(
                chrome_bar(palette)
                    .child(chrome_title(palette, title, dirty))
                    .child(
                        chrome_actions()
                            .child({
                                let button = theme_button(
                                    "editor-readonly",
                                    if read_only { "RO" } else { "RW" },
                                )
                                .outline()
                                .selected(read_only)
                                // Название и клавиша — из модели: у `RO`/`RW` есть команда
                                // `ToggleReadOnly` и своя привязка (`Ctrl+R`), литерал разошёлся бы.
                                .tooltip(tn_core::menu::tooltip(
                                    tn_core::menu::title(Command::ToggleReadOnly),
                                    shell.shortcut_label(Command::ToggleReadOnly).as_deref(),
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
                            .child(
                                theme_button("editor-wrap", "Перенос")
                                    .outline()
                                    .selected(wrap)
                                    .tooltip(tn_core::menu::tooltip(
                                        "Перенос строк",
                                        shell.shortcut_label(Command::ToggleWrap).as_deref(),
                                    ))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.wrap_toggle(cx);
                                    })),
                            )
                            .child(
                                theme_icon_button("editor-encoding", IconName::FileText)
                                    .outline()
                                    .tooltip(tn_core::menu::tooltip(
                                        &format!("Кодировка · {encoding}"),
                                        Some("Ctrl+E"),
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
                                theme_icon_button("editor-eol", IconName::Replace).outline().tooltip(tn_core::menu::tooltip(
                                        &format!("Концы строк · {line_ending}"),
                                        shell
                                            .shortcut_label(Command::ToggleLineEnding)
                                            .as_deref(),
                                    ))
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.root.update(cx, |root, cx| {
                                        root.editor_toggle_line_ending();
                                        cx.notify();
                                    });
                                    cx.notify();
                                })),
                            )
                            // Иконки «сохранить» в наборе темы нет, а слово «F2» — то же
                            // действие той же клавишей, что и раньше: кнопка осталась, но
                            // теперь в рамке, как остальные действия шапки.
                            .child(
                                theme_button("editor-save", "Записать")
                                    .outline()
                                    .tooltip(tn_core::menu::tooltip(
                                        "Записать файл",
                                        Some(tn_core::menu::SAVE_KEY),
                                    ))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.root.update(cx, |root, cx| {
                                            root.send_key_in(
                                                tn_core::winmenu::WindowKind::Editor,
                                                "f2",
                                            );
                                            cx.notify();
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                theme_icon_button("editor-close", IconName::Close).outline().tooltip(tn_core::menu::tooltip(
                                        "Закрыть",
                                        Some(tn_core::menu::CLOSE_KEY),
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let closed = this.root.update(cx, |root, cx| {
                                            // Не вытесняем чужой модальный вопрос вопросом о записи.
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
                                    })),
                            ),
                    ),
            )
            // Меню под заголовком: разделы и пункты открытого раздела.
            .child(menu_bar)
            // Полоса кнопок правки: 10 групп с разделителями, данные и доступность из модели.
            .child(toolbar)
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
                            // `move` тут нельзя: `cx.listener` ниже берёт `cx` на время
                            // вызова, и ленивый итератор утащил бы ссылку в замыкание — а
                            // футер под телом снова берёт `cx`. Собираем строки сразу.
                            .children(rows.iter().enumerate().map(|(offset, row)| {
                                let number = top + offset;
                                // Каретка — плашкой на знаке под ней, а не вставленным
                                // символом: строка не сдвигается, а за концом строки
                                // виден пробел. Строки уже сдвинуты за кареткой.
                                let caret = (number == cursor_row)
                                    .then(|| cursor_col.saturating_sub(h_offset));
                                let text: String = row.text.chars().skip(h_offset).collect();
                                let color =
                                    class_color(palette, row.class).unwrap_or(palette.text);
                                // Маркер ошибки в поле номера: строка с ошибкой — с «!».
                                let gutter = if error_line == Some(number + 1) {
                                    format!("{}!", row.number.trim_end())
                                } else {
                                    row.number.clone()
                                };
                                let mut line = div()
                                    .flex()
                                    .flex_row()
                                    .w_full()
                                    .when(wrap, |this| this.min_h(row_height).items_start().py_1())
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
                                            }
                                        },
                                    ));
                                // Строка каретки — тот же акцент, но еле заметный: спутать её
                                // с выделением нельзя, а каретку видно и на пустой строке.
                                if number == cursor_row {
                                    line = line.bg(fade(palette.accent, 0.12));
                                }
                                line.child(
                                    div()
                                        .w(px(GUTTER_WIDTH))
                                        .flex_shrink_0()
                                        .text_color(palette.text_muted)
                                        .child(gutter),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .when(wrap, |this| this.whitespace_normal())
                                        .when(!wrap, |this| this.whitespace_nowrap())
                                        .text_color(color)
                                        .child(text_line(palette,
                                            &text,
                                            caret,
                                            // Границы — в координатах показанной строки: `text`
                                            // уже срезан на `h_offset`, поэтому и колонки
                                            // выделения сдвигаются на него же. Без этого при
                                            // `Alt+→` подсветка уезжала влево от букв.
                                            selection.and_then(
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
                                                                len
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
                                        )),
                                )
                            }).collect::<Vec<_>>()),
                    )
                    .child(scroll_bar(
                        "editor-scrollbar",
                        palette,
                        total,
                        rows_visible,
                        top,
                        self.scroll_pointer.clone(),
                        cx,
                    ))
                    .children(colors),
            )
            // Футер — единственное место сведений о файле, как у просмотра: позиция, строки,
            // размер, кодировка, концы строк, итог проверки. Порции те же и в том же порядке,
            // что у `F3`; обрезка — у левой группы, поэтому подсказки справа целы.
            .child(
                status_bar(palette)
                    .child(
                        status_facts()
                            .child(status_fact(format!("стр {} кол {}", cursor_row + 1, cursor_col + 1)))
                            .child(status_fact(format!("{total} строк")))
                            .child(status_fact(tn_core::units::size_text(editor_size)))
                            .child(status_fact(encoding))
                            .child(status_fact(line_ending))
                            .child(status_fact(if read_only { "только чтение" } else { "запись" }))
                            .child(status_fact(if dirty { "изменён" } else { "сохранён" }))
                            .children(check.map(|label| {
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
                    .child(
                        status_hints()
                            .child(format!(
                                "{} записать · {} перечитать",
                                tn_core::menu::SAVE_KEY,
                                refresh_key.as_deref().unwrap_or("F5")
                            ))
                            .child(if error_line.is_some() {
                                "F8 к ошибке"
                            } else {
                                "Ctrl+колесо кегль"
                            })
                            .child(format!("{} %", zoom.percent())),
                    ),
            )
            // Раскрывашка меню и модальный диалог — поверх текста и футера.
            .children(menu_open)
            .children(dialog_open)
    }
}

/// Иконка кнопки тулбара правки из набора темы.
fn editor_toolbar_icon(name: &str) -> IconName {
    match name {
        "file-plus" => IconName::File,
        "folder-open" => IconName::Folder,
        "refresh" => IconName::RotateCw,
        "save" => IconName::Check,
        "file-text" => IconName::FileText,
        "chevron-left" => IconName::ArrowLeft,
        "chevron-right" => IconName::ArrowRight,
        "scissors" | "trash" => IconName::Delete,
        "copy" => IconName::Copy,
        "clipboard" => IconName::PanelLeft,
        "undo" => IconName::ArrowLeft,
        "redo" => IconName::ArrowRight,
        "search" | "folder-search" => IconName::Search,
        "replace" => IconName::Replace,
        "type" | "message-square" => IconName::Info,
        "minus" | "zoom-out" => IconName::Minus,
        "settings" => IconName::Settings,
        "zoom-in" => IconName::Plus,
        "eye" => IconName::Eye,
        _ => IconName::Info,
    }
}

/// Полоса кнопок окна правки `F4`: 10 групп с разделителями и иконочными кнопками `32 px`.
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
        .h(px(TOOLBAR_HEIGHT))
        .bg(palette.chrome)
        .border_b_1()
        .border_color(palette.border);
    let mut prev_group: Option<&'static str> = None;
    for item in items {
        if let Some(prev) = prev_group
            && prev != item.group
        {
            row = row.child(div().w(px(1.)).h(px(20.)).mx_1().bg(palette.border));
        }
        prev_group = Some(item.group);
        let id = item.id;
        let icon = if item.stub {
            IconName::Close
        } else {
            editor_toolbar_icon(item.icon)
        };
        let mut button = theme_icon_button(format!("editor-tb-{id}"), icon)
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
                .h(px(crate::gui::ROW_HEIGHT))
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

// ---- Открытие окон из главного окна -------------------------------------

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
        // То же, что у окна просмотра: нативный заголовок иначе остаётся серым.
        gpui_kit_theme::style_title_bar(window, cx);
        cx.new(|cx| EditorWindow::new(root.clone(), window, cx))
    })
    .ok()
    .map(|(handle, _content)| handle)
}

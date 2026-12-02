//! Отдельные окна просмотра (`F3`) и правки (`F4`).
//! В первой версии это были свои окна со своей шапкой, моноширинным текстом, зумом
//! `Ctrl+=`/`Ctrl+-`/`Ctrl+0`, переносом `Alt+Z` и футером с позицией. Здесь то же, но данные из
//! модели: содержимое и клавиши решает `tn-shell`. Окна, а не слои: слой спорит за место с панелями
//! и закрывает их, а окно можно отодвинуть и смотреть рядом, как в TC.

use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, Bounds, FocusHandle, KeyDownEvent, ObjectFit, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, img, px, size,
};

use crate::dialog::{dialog_layer, theme_button};
use crate::dropdown::{dropdown, menu_bar};
use crate::gui::{
    MENU_BAR_HEIGHT, MENU_MIN_WIDTH, NavigatorRoot, Palette, ansi_color, class_color, fade,
    hex_color, wheel_rows,
};
use crate::input::{Press, chord_text, typed_char};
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
    let thumb_height = (track * visible as f32 / total as f32).clamp(24.0_f32.min(track), track);
    let travel = (track - thumb_height).max(0.0);
    let last = total.saturating_sub(visible).max(1);
    let thumb_top = travel * (scroll.min(last) as f32 / last as f32);
    div()
        .flex_none()
        .relative()
        .w(px(SCROLLBAR_WIDTH))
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
                .rounded(px(gpui_kit_theme::RADIUS_CONTROL))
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
fn text_rows(window: &Window, zoom: Zoom, banner: bool) -> usize {
    let bars = if banner { 3.0 } else { 2.0 };
    let chrome = BAR_HEIGHT * bars + MENU_BAR_HEIGHT;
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
        dropdown(
            lines.clone(),
            anchor,
            // Под полосой меню: заголовок окна + сама полоса (та же высота, что у панелей).
            BAR_HEIGHT + MENU_BAR_HEIGHT,
            palette,
            cx,
            |this: &mut V, item: usize, cx: &mut Context<V>| this.menu_hover_item(item, cx),
            |this: &mut V, item: usize, window: &mut Window, cx: &mut Context<V>| {
                this.menu_run_item(item, window, cx);
            },
        )
    });
    (bar, menu_open)
}

/// Строка текста с кареткой и выделением.
/// Каретка — плашка под знаком (вставленный `▏` сдвигал бы всю строку, а плашка двигает только фон).
/// Выделение — фон роли `framework_selection`: та же роль, что у списков, литеральных цветов нет
/// (I15). Строка режется на куски по границам выделения и каретки, и каждый кусок несёт ровно один
/// фон — иначе пришлось бы рисовать два слоя друг над другом.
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
    // Курсор за концом строки рисуется пробелом — как было до выделения.
    let total = if caret == Some(len) { len + 1 } else { len };
    let selected_at =
        |index: usize| selection.is_some_and(|(start, end)| index >= start && index < end);
    let mut line = div().flex().flex_row();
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
                .bg(palette.framework_selection.unwrap_or(palette.row_selected))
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
        let Some(text) = text else { return };
        // Открытая строка поиска забирает клавиши себе: буква печатается, а не
        // превращается в привязку. `Esc` закрывает полосу, а не просмотр.
        if self.search.is_some() {
            match text.as_str() {
                "escape" | "ctrl-f" => {
                    self.search = None;
                    cx.notify();
                }
                "enter" => self.search_now(cx),
                "f3" => self.search_step(1, cx),
                "shift-f3" => self.search_step(-1, cx),
                "backspace" => {
                    if let Some(query) = self.search.as_mut() {
                        query.pop();
                    }
                    self.search_now(cx);
                }
                _ => {
                    // `Ctrl`/`Alt` — не буква: сочетание уходит дальше по слоям,
                    // а в поле попадает только чистый набор.
                    if modifiers.control || modifiers.alt {
                        return;
                    }
                    if let Some(ch) = typed_char(&event.keystroke.key, modifiers.shift) {
                        if let Some(query) = self.search.as_mut() {
                            query.push(ch);
                        }
                        self.search_now(cx);
                    }
                }
            }
            return;
        }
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
                        Some(tn_core::winmenu::WindowEntry::Key {
                            chord: "ctrl-f",
                            ..
                        })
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

impl Render for ViewerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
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
        let rows_visible = text_rows(window, zoom, external);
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
        // Красивый рендер Markdown: `TextView` получает исходник целиком, а не
        // окно строк с номерами. Строки модели нужны исходнику и обычному тексту.
        // С включённой кареткой (`F6`) разметка показывается строками модели:
        // `TextView` не умеет выделять кусок, а `rows` уже отдаёт текст без маркеров.
        let markdown = shell
            .viewer()
            .filter(|viewer| viewer.has_markup() && !viewer.raw() && !viewer.cursor_on())
            .map(|viewer| (viewer.path().to_path_buf(), viewer.raw_text()));
        let rows = if image.is_some() || markdown.is_some() {
            Vec::new()
        } else {
            shell.viewer_rows()
        };
        // Сдвиг окна по горизонтали (`Alt+←`/`Alt+→`): модель помнит число, окно
        // срезает его с начала строки. При переносе сдвига нет.
        let width_shift = shell.viewer().map(|viewer| viewer.hscroll()).unwrap_or(0);
        // Каретка и выделение — из модели, одним форматом с правкой
        // (`state.viewer.{cursor,selection}`); окно ничего не считает само.
        let cursor = shell.viewer_cursor();
        let selection = shell.viewer_selection();
        let (position, mode, line_count, scroll) = match shell.viewer() {
            Some(viewer) => (
                (viewer.scroll() + 1).min(viewer.line_count().max(1)),
                if viewer.is_image() {
                    "картинка"
                } else if viewer.binary() {
                    "hex"
                } else if markdown.is_some() || (viewer.has_markup() && !viewer.raw()) {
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
        let raw_key = shell
            .shortcut_label(Command::ToggleViewerRaw)
            .unwrap_or_default();
        let track_height = line_height(zoom) * rows_visible as f32;
        let markdown_mode = markdown.is_some();
        let position_text = if markdown_mode {
            format!("{line_count} строк · разметка")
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
        let facts = if let Some((_, info)) = image.as_ref() {
            format!("{} · {file_size}", info.label())
        } else if shell.viewer().is_some_and(|viewer| viewer.binary()) {
            format!("hex · {position_text} · {file_size}")
        } else {
            format!(
                "{position_text} · {file_size} · {encoding_label} · {eol_label}{}{}",
                if cut_short {
                    " · показано начало"
                } else {
                    ""
                },
                if has_ansi && ansi { " · ANSI" } else { "" },
            )
        };
        // Подпись клавиши — из эффективной карты, а не строкой: переназначение
        // `Ctrl+Shift+M` обязано дойти до этой подсказки.
        let raw_hint = if has_markup && !raw_key.is_empty() {
            format!("{raw_key} — исходник · ")
        } else {
            String::new()
        };
        let hint = format!(
            "Ctrl+F — поиск · Alt+Z — перенос · {raw_hint}Ctrl+Shift+A — ANSI · F5 — перечитать · F8 — ошибка · Esc — закрыть"
        );

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .text_color(palette.text)
            .text_size(px(CHROME_SIZE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            // Колесо листает файл так же, как `wheel down 3` в протоколе: строки считает модель, окно только
            // пересылает. С `Ctrl` колесо делает то же, что `Ctrl+±`: кегль текста, а не прокрутка. В рендере
            // Markdown листает сам `TextView`, модель не двигаем.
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
            // Шапка: название, режим и штатные кнопки `gpui-kit` размера `CONTROL_SIZE`.
            .child(
                chrome_bar(palette)
                    .child(chrome_title(palette, title, false))
                    .child(chrome_muted(palette, mode))
                    .children((image.is_none()).then(|| {
                        theme_button("viewer-search", "найти")
                            .ghost()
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
                        .ghost()
                        .selected(raw)
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.root.update(cx, |root, cx| {
                                root.viewer_toggle_raw();
                                cx.notify();
                            });
                            cx.notify();
                        }))
                    }))
                    .child(
                        theme_button("viewer-wrap", "перенос")
                            .ghost()
                            .selected(wrap)
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.wrap_toggle(cx);
                            })),
                    )
                    .children(has_ansi.then(|| {
                        theme_button("viewer-ansi", if ansi { "ANSI" } else { "без ANSI" })
                            .ghost()
                            .selected(ansi)
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.viewer_toggle_ansi();
                                    cx.notify();
                                });
                                cx.notify();
                            }))
                    }))
                    .child(
                        theme_button("viewer-close", "Esc")
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                let closed = this.root.update(cx, |root, cx| {
                                    root.send_key("escape");
                                    cx.notify();
                                    root.shell().viewer().is_none()
                                });
                                if closed {
                                    window.remove_window();
                                }
                            })),
                    ),
            )
            // Меню под заголовком: названия разделов; пункты открытого раздела —
            // раскрывашкой поверх файла (последним ребёнком, как меню панелей).
            .child(menu_bar)
            // Файл изменили снаружи: показываем это до `F5`, а не после.
            .children(external.then(|| {
                external_banner(palette).child(
                    theme_button("viewer-reload", "Перечитать (F5)")
                        .outline()
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.root.update(cx, |root, cx| {
                                root.viewer_reload();
                                cx.notify();
                            });
                            cx.notify();
                        })),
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
                                SharedString::from(format!("viewer-document-{}", path.display())),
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
                    text_column =
                        text_column.children(rows.iter().enumerate().map(move |(index, row)| {
                            let matched =
                                hit.is_some_and(|line| row.number.trim() == line.to_string());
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
                            // Сдвиг по горизонтали: окно показывает строку с
                            // `width_shift`-го знака, когда перенос выключен.
                            let visible_text = shifted(&row.text, width_shift, wrap);
                            // Номер строки в файле: выделение и каретка живут в
                            // координатах файла, а не окна.
                            let row_abs = scroll + index;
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
                                .child(if caret.is_some() || selected.is_some() {
                                    text_line(palette, &visible_text, caret, selected)
                                } else {
                                    ansi_line(palette, &visible_text, wrap)
                                });
                            line.child(
                                div()
                                    .w(px(GUTTER_WIDTH))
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
                let (matches, current) = shell
                    .viewer()
                    .map(|viewer| (viewer.matches(), viewer.current_match()))
                    .unwrap_or((0, None));
                search_bar(palette, radius_control, query, matches, current)
            }))
            // Нижняя строка: сведения о файле слева, клавиши и кегль справа.
            .child(status_bar(palette).child(facts).child(format!(
                "{} · {} %",
                hint,
                zoom.percent()
            )))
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
    /// «Поиск…» (`Ctrl+F`) в меню просмотра открывает полосу поиска в самом окне, как и клавиша.
    fn intercept_menu_item(&mut self, item: usize, cx: &mut Context<Self>) -> bool {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let is_search = {
            let root = self.root.read(cx);
            let section = root.shell().window_menu_section(kind);
            matches!(
                tn_core::winmenu::menus(kind)[section].entries.get(item),
                Some(tn_core::winmenu::WindowEntry::Key {
                    chord: "ctrl-f",
                    ..
                })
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
    /// Проверка, внешняя правка и курсор меняются в модели — окно обязано
    /// услышать это, а не ждать следующего нажатия.
    _root_changes: gpui_kit::Subscription,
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
            _root_changes: root_changes,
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
    fn click_text(
        &mut self,
        row: usize,
        x: f32,
        h_offset: usize,
        char_width: f32,
        cx: &mut Context<Self>,
    ) {
        let column = ((x - GUTTER_WIDTH - 8.0).max(0.0) / char_width).floor() as usize + h_offset;
        self.root.update(cx, |root, cx| {
            root.editor_pointer_down(row, column);
            cx.notify();
        });
        cx.notify();
    }

    /// Протяжка мышью: та же точка текста, но якорь уже стоит — выделение тянется.
    fn drag_text(
        &mut self,
        row: usize,
        x: f32,
        h_offset: usize,
        char_width: f32,
        cx: &mut Context<Self>,
    ) {
        let column = ((x - GUTTER_WIDTH - 8.0).max(0.0) / char_width).floor() as usize + h_offset;
        self.root.update(cx, |root, cx| {
            root.editor_pointer_drag(row, column);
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

impl Render for EditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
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
        let rows_visible = text_rows(window, zoom, external);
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
        let title = if shell.editor_external_change() {
            format!("{file_name} · изменён на диске")
        } else {
            file_name.clone()
        };
        window.set_window_title(&format!("{file_name} — Total Navigator — правка"));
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
        let (cursor_row, cursor_col, dirty, total, editor_size) = match shell.editor() {
            Some(editor) => {
                let (row, col) = editor.cursor();
                (
                    row,
                    col,
                    editor.is_dirty(),
                    editor.buffer().line_count(),
                    editor.buffer().byte_len() as u64,
                )
            }
            None => (0, 0, false, 0, 0),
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
        let track_height = line_height(zoom) * rows_visible as f32;

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .text_color(palette.text)
            .text_size(px(CHROME_SIZE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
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
            .child(
                chrome_bar(palette)
                    .child(chrome_title(palette, title, dirty))
                    .child({
                        let button =
                            theme_button("editor-readonly", if read_only { "RO" } else { "RW" })
                                .ghost()
                                .selected(read_only);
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
                        theme_button("editor-wrap", "перенос")
                            .ghost()
                            .selected(wrap)
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.wrap_toggle(cx);
                            })),
                    )
                    .child(
                        theme_button("editor-save", "F2")
                            .ghost()
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.send_key("f2");
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        theme_button("editor-close", "Esc")
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                let closed = this.root.update(cx, |root, cx| {
                                    root.send_key("escape");
                                    cx.notify();
                                    root.shell().editor().is_none()
                                });
                                if closed {
                                    window.remove_window();
                                }
                            })),
                    ),
            )
            // Меню под заголовком: разделы и пункты открытого раздела.
            .child(menu_bar)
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
                                    .h(row_height)
                                    .items_center()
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
                                                this.click_text(
                                                    number,
                                                    f32::from(event.position.x),
                                                    h_offset,
                                                    char_width,
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                                    // Протяжка с нажатой левой: выделение от якоря до
                                    // точки под мышью. Без кнопки движение мыши ничего не делает.
                                    .on_mouse_move(cx.listener(
                                        move |this,
                                              event: &gpui_kit::MouseMoveEvent,
                                              _window,
                                              cx| {
                                            if event.pressed_button
                                                == Some(gpui_kit::MouseButton::Left)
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
                                if number == cursor_row {
                                    line = line.bg(fade(palette.accent, 0.55));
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
                                        .overflow_hidden()
                                        .when(wrap, |this| this.whitespace_normal())
                                        .when(!wrap, |this| this.whitespace_nowrap())
                                        .text_color(color)
                                        .child(text_line(
                                    palette,
                                    &text,
                                    caret,
                                    selection.and_then(|((start_row, start_col), (end_row, end_col))| {
                                        (number >= start_row && number <= end_row).then(|| {
                                            let start = if number == start_row { start_col } else { 0 };
                                            let end = if number == end_row {
                                                end_col
                                            } else {
                                                text.chars().count()
                                            };
                                            (start, end)
                                        })
                                    }),
                                )),
                                )
                            }).collect::<Vec<_>>()),
                    )
                    .child(scroll_bar(
                        palette,
                        total,
                        rows_visible,
                        top,
                        track_height,
                    ))
                    .children(colors),
            )
            // Футер — единственное место сведений о файле, как у просмотра: позиция, размер, кодировка, концы
            // строк, итог проверки. Кодировка и концы строк кликабельны — те же действия, что были кнопками в
            // шапке, только там теперь место под действия.
            .child(
                status_bar(palette)
                    .child(format!(
                        "стр {} кол {} · {total} строк · {}{}",
                        cursor_row + 1,
                        cursor_col + 1,
                        tn_core::units::size_text(editor_size),
                        if read_only { " · только чтение" } else { "" }
                    ))
                    .child(
                        theme_button("editor-encoding", encoding)
                            .ghost()
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.editor_cycle_encoding();
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        theme_button("editor-eol", line_ending)
                            .ghost()
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.root.update(cx, |root, cx| {
                                    root.editor_toggle_line_ending();
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .children(check.map(|label| {
                        div()
                            .text_color(if error_line.is_some() {
                                palette.mark
                            } else {
                                palette.text_muted
                            })
                            .child(label)
                    }))
                    .child(format!(
                        // Кегль и колесо — общие для F3 и F4; подпись говорит о
                        // правке: запись, перечитывание, переход к ошибке.
                        "{} · F2 — записать · F5 — перечитать · {} · {} % · Esc — закрыть",
                        if dirty { "изменён" } else { "сохранён" },
                        if error_line.is_some() {
                            "F8 — к ошибке · Shift+F8 — назад"
                        } else {
                            "Ctrl+колесо — кегль"
                        },
                        zoom.percent()
                    )),
            )
            // Раскрывашка меню и модальный диалог — поверх текста и футера.
            .children(menu_open)
            .children(dialog_open)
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

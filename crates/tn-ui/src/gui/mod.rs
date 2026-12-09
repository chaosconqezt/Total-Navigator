//! Слой GPUI: окно, две панели, меню-бар, нижняя строка, оверлеи.
//!
//! Ни логики файловых операций, ни второго источника истины: всё поведение — `tn-shell`
//! (`press`, `dispatch`, `snapshot`), а вьюха раскладывает его состояние в роли (`view`,
//! `roles`) и берёт цвета из семейной палитры `gpui-kit-theme`. Модуль под фичей `gui`:
//! GPU-стек не нужен ни тестам поведения, ни агенту. Клавиша окна переводится в строку
//! привязки чистым `input::chord_text`, поэтому «F5 в окне = `f5` в протоколе»
//! проверяется тестом без дисплея.

use std::time::Instant;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, IconName};
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, IntoElement, Keystroke, ObjectFit, SharedString, Window, div, img, px};

use tn_core::menu;
use tn_shell::{Outcome, Shell, Side};

use crate::dialog::{
    DialogAction, DialogInputTarget, dialog_layer, inline_path_input, keys_layer, palette_layer,
    progress_layer,
};
use crate::dropdown::{dropdown, dropdown_height, dropdown_layer, dropdown_row_px, menu_bar};
use crate::input::{Press, layered_key_text};
use crate::roles::{Background, DIM_OPACITY, NameColor};
use crate::titlebar::title_bar;
use crate::view::{Pane, Row, pane_of};
use gpui_kit_theme::controls::{bar_flex_button, icon_button, text_button, toggle_look};
use gpui_kit_theme::list;
use gpui_kit_theme::roles::{
    RowLook, file_icon, folder_icon, hover_background, pane_header_underline,
    soft_accent_background, title_bar_look,
};
use gpui_kit_theme::{
    BAND_HEIGHT, MENU_MIN_WIDTH, PANE_UNDERLINE, ROW_HEIGHT,
    SCROLLBAR_WIDTH as PANEL_SCROLLBAR_WIDTH, TITLE_BAR_HEIGHT, TextToken as _,
};

/// Высота строки в пикселях — из токена темы и текущего `rem` окна. Одно число на отрисовку
/// и на попадание мыши: строка под курсором и строка под мышью не могут разойтись.
fn row_px(window: &Window) -> f32 {
    f32::from(ROW_HEIGHT.to_pixels(window.rem_size()))
}

/// Плотная высота строки файловой панели: доля токена `ROW_HEIGHT` с полом 18 px —
/// при плотном токене темы (22 px) строка панели становится 18 px, ритм TC.
fn panel_row_px(window: &Window) -> f32 {
    gpui_kit_theme::panel_row_px(f32::from(window.rem_size()))
}

/// Высота полосы тулбара — единый семейный токен `BAND_HEIGHT`.
fn toolbar_px(window: &Window) -> f32 {
    f32::from(BAND_HEIGHT.to_pixels(window.rem_size()))
}

/// Сколько строк панели видно в окне такой высоты. Хром считается из токенов темы и `rem`
/// окна, а не из литерала: при смене системного кегля строки и полосы растут вместе.
/// Постоянный хром и нижняя полоса; вызывающая сторона резервирует место под условные фильтры и статус.
fn visible_rows(window: &Window, reserved_px: f32) -> usize {
    visible_rows_for_reserved(
        f32::from(window.viewport_size().height),
        row_px(window),
        panel_row_px(window),
        toolbar_px(window),
        reserved_px,
    )
}

/// Чистая арифметика видимых строк: тест проверяет её без окна, отрисовка зовёт с
/// настоящими `rem`, высотой окна и условной высотой дополнительных полос. Живёт только в
/// тестовой сборке — иначе это мёртвый код рядом с единственной рабочей дверью.
#[cfg(test)]
fn visible_rows_for(viewport_height: f32, row: f32, bar: f32) -> usize {
    visible_rows_for_reserved(viewport_height, row, row, bar, 0.0)
}

fn visible_rows_for_reserved(
    viewport_height: f32,
    chrome_row: f32,
    panel_row: f32,
    bar: f32,
    reserved_px: f32,
) -> usize {
    let chrome = chrome_row * 7.0 + bar + 8.0 + reserved_px.max(0.0);
    let usable = (viewport_height - chrome).max(panel_row);
    ((usable / panel_row).floor() as usize).clamp(1, 500)
}

/// Верх первой нарисованной строки панели, в координатах окна.
/// Кладётся при отрисовке (`on_children_prepainted` списка), читается обработчиком мыши: клик
/// переводится в номер строки арифметикой (`input::click_row`), а не попаданием в каждую строку.
/// Поэтому клик работает и на пустом месте под списком, и не зависит от того, зарегистрировалась
/// ли строка целью мыши — на этом и спотыкалось живое окно: колесо работало, а клик нет.
type ListTop = std::rc::Rc<std::cell::Cell<Option<gpui_kit::Pixels>>>;

/// Палитра окна — семейная. Вторая не заводится: имена полей и значения приходят из
/// `gpui-kit-theme` (`content`, `panel`, `text`, `text_muted`, `accent`, `folder`, `mark`, `border`).
pub use gpui_kit_theme::Palette;

/// Диагностика ввода: `TN_DEBUG_INPUT=1` печатает в stderr каждое событие, дошедшее до окна.
/// Нужна для одного вопроса — «дошло ли»: если нажатия нет в выводе, виновата платформа (фокус,
/// раскладка, координаты), а не `tn-shell`, и искать надо не здесь.
fn debug_input() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TN_DEBUG_INPUT").is_some())
}

pub(crate) fn fade(color: Hsla, factor: f32) -> Hsla {
    Hsla {
        a: color.a * factor,
        ..color
    }
}

// Строки и панели

/// Колесо в строки списка: плюс — вниз по списку.
///
/// Два правила, и оба ловились на живом окне: `ScrollDelta::Lines` — это уже **строки**,
/// а не щелчки (X11 шлёт `y = +3` на одно деление колеса, и умножение на три давало
/// прокрутку втрое быстрее, чем ждёт человек), пиксели тачпада делятся на высоту строки;
/// знак у платформы **обратный** нашему (в GPUI плюс — колесо вверх, а `Shell::scroll`
/// ждёт «плюс = окно едет вниз», как `wheel down 3` в протоколе), поэтому знак
/// переворачивается здесь один раз и только здесь.
pub(crate) fn wheel_rows(event: &gpui_kit::ScrollEvent, row_height: f32) -> isize {
    match event.delta {
        gpui_kit::ScrollDelta::Lines(point) => -point.y.round() as isize,
        gpui_kit::ScrollDelta::Pixels(point) => (-f32::from(point.y) / row_height).round() as isize,
    }
}

/// Колесо/тачпад с накоплением дробной строки: мелкие пиксельные события не теряются.
pub(crate) fn wheel_rows_accumulated(
    event: &gpui_kit::ScrollEvent,
    row_height: f32,
    remainder: &mut f32,
) -> isize {
    match event.delta {
        gpui_kit::ScrollDelta::Lines(point) => {
            *remainder = 0.0;
            -point.y.round() as isize
        }
        gpui_kit::ScrollDelta::Pixels(point) => {
            if row_height <= 0.0 {
                return 0;
            }
            let rows = -f32::from(point.y) / row_height + *remainder;
            let whole = rows.trunc() as isize;
            *remainder = rows - whole as f32;
            whole
        }
    }
}

/// Клик по строке или ячейке с учётом модификаторов (`Shift` — диапазон,
/// `Ctrl` — точечное переключение отметки). Возвращает `(Outcome, allow_double_click)`.
fn click_row_with_modifiers(
    shell: &mut Shell,
    side: Side,
    row_one_based: usize,
    modifiers: gpui_kit::Modifiers,
) -> (Outcome, bool) {
    if modifiers.shift {
        (shell.click_range(side, row_one_based), false)
    } else if modifiers.control {
        (shell.click_mark(side, row_one_based), false)
    } else {
        (shell.click_at(side, row_one_based), true)
    }
}

fn row_element(
    palette: Palette,
    row: &Row,
    active: bool,
    brief: bool,
    thumbnails: bool,
    size_width: f32,
    date_width: f32,
    row_height: f32,
    id: String,
) -> gpui_kit::AnyElement {
    let look = RowLook {
        cursor: row.style.background == Background::Cursor,
        marked: row.style.name == NameColor::Marked,
        hover: false,
        active,
    };
    let name = if row.style.name == NameColor::Parent && !look.cursor {
        palette.text_muted
    } else {
        list::row_name_foreground(look, &palette)
    };
    let name = if row.style.dim {
        fade(name, DIM_OPACITY)
    } else {
        name
    };
    let secondary = if look.cursor {
        list::row_foreground(look, &palette)
    } else {
        palette.text_muted
    };
    let body = if row.style.dim {
        fade(secondary, DIM_OPACITY)
    } else {
        secondary
    };
    // `id` нужен интерактивности (`hover`), поэтому он есть у каждой строки —
    // иначе тип элемента менялся бы на середине цепочки.
    let mut row_div = div()
        .id(id.clone())
        .flex()
        .flex_row()
        .w_full()
        .h(px(row_height))
        .px_1()
        .items_center();
    if look.cursor {
        row_div = row_div.bg(list::row_background(look, &palette));
    } else {
        let hover_look = RowLook {
            hover: true,
            ..look
        };
        let hover = list::row_background(hover_look, &palette);
        row_div = row_div.hover(move |this| this.bg(hover));
    }
    // Эскизы: миниатюра слева от имени. Рисуем только там, где модель уже
    // посчитала эскиз (`row.thumb`), — значит, файл точно картинка, и строка
    // не ждёт ни декодера, ни отказа. Уменьшает картинку GPU (`ScaleDown`).
    if thumbnails && row.thumb.is_some() && row.kind == tn_core::entry::EntryKind::File {
        row_div = row_div.child(
            img(std::path::Path::new(&row.path))
                .id(SharedString::from(format!("thumb-{id}")))
                .flex_none()
                .w(px(row_height - 4.0))
                .h(px(row_height - 4.0))
                .object_fit(ObjectFit::ScaleDown),
        );
    } else {
        let (icon, base) = match row.kind {
            tn_core::entry::EntryKind::Parent => (IconName::ArrowUp, file_icon(&palette)),
            tn_core::entry::EntryKind::Dir => (IconName::Folder, folder_icon(&palette)),
            tn_core::entry::EntryKind::File => (IconName::File, file_icon(&palette)),
        };
        let icon_color = if look.cursor {
            let c = list::row_foreground(look, &palette);
            if row.style.dim {
                fade(c, DIM_OPACITY)
            } else {
                c
            }
        } else if row.style.dim {
            fade(base, DIM_OPACITY)
        } else {
            base
        };
        row_div = row_div.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .w(px(row_height - 6.0))
                .h(px(row_height - 6.0))
                .text_color(icon_color)
                .child(Icon::new(icon)),
        );
    }
    row_div = row_div.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .pl_1()
            .pr_2()
            .text_color(name)
            .child(row.name.clone()),
    );
    // Краткий вид: колонок размера и даты нет вовсе, а не «пустые колонки» —
    // иначе имена всё равно сжимались бы до ширины колонок.
    if !brief {
        row_div = row_div
            .child(
                div()
                    .w(px(size_width))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .pr_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(body)
                    .child(row.size.clone()),
            )
            .child(
                div()
                    .w(px(date_width))
                    .flex_shrink_0()
                    .pl_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(body)
                    .child(row.date.clone()),
            );
    }
    row_div.into_any_element()
}

/// Заголовки колонок — заголовки таблицы, не самодельные кнопки. Модель меняет
/// сортировку и направление; отрисовка лишь передаёт выбранное поле.
fn pane_columns(
    side: Side,
    shell: &Shell,
    brief: bool,
    size_width: f32,
    date_width: f32,
    row_height: f32,
    col_edges: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    palette: Palette,
    cx: &mut Context<NavigatorRoot>,
) -> gpui_kit::Div {
    let spec = shell.pane(side).sort();
    let panel_active = shell.active() == side;
    let columns = if brief {
        vec![(tn_core::sort::SortKey::Name, "Имя", None)]
    } else {
        vec![
            (tn_core::sort::SortKey::Name, "Имя", None),
            (tn_core::sort::SortKey::Size, "Размер", Some(size_width)),
            (tn_core::sort::SortKey::Modified, "Дата", Some(date_width)),
        ]
    };
    let edges_for_paint = std::rc::Rc::clone(&col_edges);
    let mut header = div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(row_height))
        .px_1()
        .bg(palette.chrome)
        .text_color(palette.text_muted)
        .on_children_prepainted(move |bounds, _window, _cx| {
            if bounds.len() >= 3 {
                edges_for_paint.set(Some((
                    f32::from(bounds[1].origin.x),
                    f32::from(bounds[2].origin.x),
                )));
            } else {
                edges_for_paint.set(None);
            }
        });
    for (key, label, width) in columns {
        let sorted = spec.key == key;
        let active = sorted && panel_active;
        let arrow = if sorted {
            if spec.ascending { "↑" } else { "↓" }
        } else {
            ""
        };
        let hover_bg = hover_background(&palette);
        let side_for_click = side;
        let mut column = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .h_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_color(if active {
                palette.accent
            } else {
                palette.text_muted
            })
            .when(active, |this| this.bg(soft_accent_background(&palette)))
            .hover(move |this| this.bg(hover_bg))
            .child(div().overflow_hidden().whitespace_nowrap().child(label))
            .child(
                div()
                    .w(px(14.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(arrow),
            );
        if let Some(width) = width {
            column = column
                .w(px(width))
                .flex_none()
                .border_l_1()
                .border_color(palette.border);
            if key == tn_core::sort::SortKey::Size {
                column = column.justify_end().pr_2();
            } else if key == tn_core::sort::SortKey::Modified {
                column = column.pl_1();
            }
        } else {
            column = column.flex_1().min_w(px(0.)).pl(px(row_height + 2.0));
        }
        let edges_for_click = std::rc::Rc::clone(&col_edges);
        header = header.child(column.on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(
                move |this: &mut NavigatorRoot, event: &gpui_kit::MouseDownEvent, _window, cx| {
                    if this.shell.active() != side_for_click {
                        this.shell.dispatch_switch(side_for_click);
                    }
                    let x = f32::from(event.position.x);
                    if !brief && let Some((size_x, date_x)) = edges_for_click.get() {
                        if (x - size_x).abs() <= 6.0 {
                            this.col_resizing = Some((ColResizeKind::Size, x, this.size_col_width));
                            cx.notify();
                            return;
                        }
                        if (x - date_x).abs() <= 6.0 {
                            this.col_resizing = Some((ColResizeKind::Date, x, this.date_col_width));
                            cx.notify();
                            return;
                        }
                    }
                    let outcome = this.shell.sort_column(side_for_click, key);
                    this.status = status_text(&outcome);
                    cx.notify();
                },
            ),
        ));
    }
    header
}

/// Полоса вкладок в стиле TC: плотные прямоугольные корешки высотой в строку,
/// без кнопок `×` внутри (закрытие средней кнопкой мыши или через контекстное меню).
fn pane_tabs(
    side: Side,
    shell: &Shell,
    palette: Palette,
    cx: &mut Context<NavigatorRoot>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let tabs = shell.tabs(side);
    let active = tabs.active_index();
    let mut bar = div()
        .id(format!("tabs-{}", side.id()))
        .flex()
        .flex_row()
        .items_center()
        .gap_0()
        .w_full()
        .h(ROW_HEIGHT)
        .bg(palette.chrome)
        .border_b_1()
        .border_color(palette.border)
        .overflow_x_scroll();
    let tab_count = tabs.count();
    for index in 0..tab_count {
        let label = tabs
            .path_at(index)
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .or_else(|| tabs.path_at(index).map(|path| path.display().to_string()))
            .unwrap_or_else(|| "Вкладка".to_string());
        let side_select = side;
        let selected = index == active;
        let button = text_button(format!("tab-{}-{index}", side.id()), label)
            .flex_none()
            .ghost()
            .text_color(if selected {
                palette.text
            } else {
                palette.text_muted
            })
            .tooltip(
                tabs.path_at(index)
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
            )
            .on_click(
                cx.listener(move |this: &mut NavigatorRoot, _, _window, cx| {
                    if this.shell.active() != side_select {
                        this.shell.dispatch_switch(side_select);
                    }
                    let outcome = this.shell.tab_select(side_select, index);
                    this.status = status_text(&outcome);
                    cx.notify();
                }),
            );
        let mut tab_group = div()
            .id(format!("tab-group-{}-{index}", side.id()))
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .h_full()
            .bg(if selected {
                palette.panel
            } else {
                palette.chrome
            })
            .border_r_1()
            .border_color(palette.border)
            .when(selected, |this| {
                this.border_t_1().border_color(palette.accent)
            })
            .on_mouse_up(
                gpui_kit::MouseButton::Right,
                cx.listener(
                    move |this: &mut NavigatorRoot, event: &gpui_kit::MouseUpEvent, _window, cx| {
                        let _ = this.shell.tab_select(side_select, index);
                        this.shell.dispatch_switch(side_select);
                        this.context_menu = Some(ContextMenu {
                            kind: ContextMenuKind::Tab { side: side_select },
                            x: f32::from(event.position.x),
                            y: f32::from(event.position.y),
                            selected: 0,
                        });
                        cx.notify();
                        cx.stop_propagation();
                    },
                ),
            )
            .on_mouse_up(
                gpui_kit::MouseButton::Middle,
                cx.listener(
                    move |this: &mut NavigatorRoot,
                          _event: &gpui_kit::MouseUpEvent,
                          _window,
                          cx| {
                        if this.shell.tabs(side_select).count() > 1 {
                            let _ = this.shell.tab_select(side_select, index);
                            this.shell.dispatch_switch(side_select);
                            let outcome = this
                                .shell
                                .dispatch_main(tn_core::command::Command::CloseTab);
                            this.status = status_text(&outcome);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    },
                ),
            );
        // Замок вкладки: полный `Lock`, частичный `LockKeyhole` — запрет закрытия без запрета ухода.
        match tabs.lock_at(index) {
            1 => {
                tab_group = tab_group.child(
                    div()
                        .flex_none()
                        .pl_1()
                        .text_color(palette.warning)
                        .child(Icon::new(gpui_kit::assets::IconName::Lock)),
                );
            }
            2 => {
                tab_group = tab_group.child(
                    div()
                        .flex_none()
                        .pl_1()
                        .text_color(palette.text_muted)
                        .child(Icon::new(gpui_kit::assets::IconName::LockKeyhole)),
                );
            }
            _ => {}
        }
        tab_group = tab_group.child(button);
        bar = bar.child(tab_group);
    }
    let side_new = side;
    bar.child(
        text_button(format!("tab-new-{}", side.id()), "+")
            .flex_none()
            .ghost()
            .tooltip("Новая вкладка")
            .on_click(
                cx.listener(move |this: &mut NavigatorRoot, _, _window, cx| {
                    this.shell.dispatch_switch(side_new);
                    let outcome = this.shell.dispatch_main(tn_core::command::Command::NewTab);
                    this.status = status_text(&outcome);
                    cx.notify();
                }),
            ),
    )
}

/// Компактный путь в стиле TC (`C:\vibecode\Total-Navigator`): сегменты кликабельны без веб-чипсов и `›`,
/// длинный путь сохраняет корень и хвост, клик по пустому месту переводит в редактирование пути.
fn pane_breadcrumbs(
    side: Side,
    path: &str,
    palette: Palette,
    cx: &mut Context<NavigatorRoot>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let mut current = std::path::PathBuf::new();
    let mut items: Vec<(String, std::path::PathBuf)> = Vec::new();
    for component in std::path::Path::new(path).components() {
        current.push(component.as_os_str());
        match component {
            std::path::Component::RootDir => {
                // На Windows `C:` и `\` — два отдельных компонента; склеиваем в `C:\`,
                // чтобы корень не считался отдельной папкой и не заменялся на `…`.
                if let Some((last_label, last_path)) = items.last_mut() {
                    last_label.push('\\');
                    *last_path = current.clone();
                } else {
                    items.push(("/".to_string(), current.clone()));
                }
            }
            _ => {
                items.push((
                    component.as_os_str().to_string_lossy().into_owned(),
                    current.clone(),
                ));
            }
        }
    }
    if items.len() > 4 {
        let tail_start = items.len() - 2;
        let target = items[tail_start - 1].1.clone();
        items.drain(1..tail_start);
        items.insert(1, ("…".to_string(), target));
    }
    let hover_bg = hover_background(&palette);
    let sep = std::path::MAIN_SEPARATOR_STR;
    let mut bar = div()
        .id(format!("breadcrumbs-bar-{}", side.id()))
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .h_full()
        .min_w(px(0.))
        .overflow_hidden()
        .on_click(
            cx.listener(move |this: &mut NavigatorRoot, _, _window, cx| {
                this.shell.dispatch_switch(side);
                let outcome = this
                    .shell
                    .dispatch_main(tn_core::command::Command::EditPath);
                this.status = status_text(&outcome);
                cx.notify();
                cx.stop_propagation();
            }),
        );
    for (index, (label, target)) in items.into_iter().enumerate() {
        let needs_sep =
            index > 1 || (index == 1 && !path.starts_with('/') && !path.contains(":\\"));
        if needs_sep {
            bar = bar.child(div().flex_none().text_color(palette.text_muted).child(sep));
        }
        let side_for_click = side;
        bar = bar.child(
            div()
                .id(format!("breadcrumb-{}-{index}", side.id()))
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .hover(move |this| this.bg(hover_bg))
                .on_click(
                    cx.listener(move |this: &mut NavigatorRoot, _, _window, cx| {
                        if this.shell.active() != side_for_click {
                            this.shell.dispatch_switch(side_for_click);
                        }
                        let outcome = this.shell.navigate(side_for_click, &target);
                        this.status = status_text(&outcome);
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
                .child(label),
        );
    }
    bar
}

/// Заголовок панели в стиле TC: сплошная строка пути высотой `ROW_HEIGHT` без лишних кнопок,
/// или встроенное поле ввода при `EditPath`.
fn pane_header(
    root: &NavigatorRoot,
    pane: &Pane,
    side: Side,
    palette: Palette,
    summary: &str,
    window: &mut Window,
    cx: &mut Context<NavigatorRoot>,
) -> impl IntoElement {
    let title_color = if pane.active {
        palette.text
    } else {
        palette.text_muted
    };
    let editing_here = pane.active
        && root
            .shell
            .dialog()
            .is_some_and(|dialog| dialog.kind == tn_core::dialog::DialogKind::Path);
    let header_body = if editing_here && let Some(dialog) = root.shell.dialog() {
        let dialog_gen = root.dialog_gen();
        let input_el = inline_path_input(
            dialog,
            dialog_gen,
            palette,
            window,
            cx,
            |this, action, cx| {
                this.apply_dialog_action(action);
                cx.notify();
            },
        );
        let path_bounds = std::rc::Rc::clone(&root.path_input_bounds);
        div()
            .flex_1()
            .min_w(px(0.))
            .on_children_prepainted(move |bounds, _window, _cx| {
                path_bounds.set(bounds.first().map(|b| {
                    (
                        f32::from(b.origin.x),
                        f32::from(b.origin.y + b.size.height),
                        f32::from(b.size.width),
                    )
                }));
            })
            .child(input_el)
            .into_any_element()
    } else {
        pane_breadcrumbs(side, &pane.path, palette, cx).into_any_element()
    };
    let drive_label = std::path::Path::new(&pane.path)
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/".to_string());
    let drive_cmd = match side {
        Side::Left => tn_core::command::Command::DrivesLeft,
        Side::Right => tn_core::command::Command::DrivesRight,
    };
    let drive_tooltip = menu::tooltip(
        menu::title(drive_cmd),
        root.shell.shortcut_label(drive_cmd).as_deref(),
    );
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .h(ROW_HEIGHT)
        .when(!editing_here, |this| this.pr_2())
        .bg(palette.chrome)
        .text_color(title_color)
        // Фокус панели — подчёркивание шапки (`PANE_UNDERLINE`), а не заливка: высота
        // одинакова у обеих панелей, и `Tab` не двигает строки.
        .border_b(PANE_UNDERLINE)
        .border_color(if pane.active {
            pane_header_underline(&palette)
        } else {
            fade(palette.accent, 0.0)
        })
        .children((!editing_here).then(|| {
            text_button(format!("drive-{}", side.id()), drive_label)
                .flex_none()
                .ghost()
                .border_r_1()
                .border_color(palette.border)
                .tooltip(drive_tooltip)
                .on_click(
                    cx.listener(move |this: &mut NavigatorRoot, _, _window, cx| {
                        this.shell.dispatch_switch(side);
                        let outcome = this.shell.open_drives(side);
                        this.status = status_text(&outcome);
                        cx.notify();
                    }),
                )
        }))
        .child(header_body)
        // В шапке остаются только компактные пометки режима (ветка, фильтр, только отмеченные),
        // чтобы не дублировать нижнюю сводку и не обрезать имя текущего каталога.
        .children((!summary.is_empty() && !editing_here).then(|| {
            div()
                .flex_none()
                .text_color(palette.text_muted)
                .child(summary.to_string())
        }))
}

/// Цвет тона строки: лог-уровни и diff — из ролей темы, не из литералов.
/// Модель (`tn_core::highlight`) говорит тон, семейная тема даёт цвета: без этого просмотр лога был
/// бы стеной текста. Оттенок ANSI — так же: `parse_ansi` говорит «красный», тема говорит, каким.
/// Новых цветов не выдумываем — берём роли, которые уже есть, иначе окно пестрело бы мимо темы.
pub(crate) fn ansi_color(palette: Palette, color: tn_core::highlight::AnsiColor) -> Hsla {
    use tn_core::highlight::AnsiColor;
    match color {
        AnsiColor::Black | AnsiColor::BrightBlack => palette.text_muted,
        AnsiColor::Red | AnsiColor::BrightRed => palette.danger,
        AnsiColor::Green | AnsiColor::BrightGreen => palette.success,
        AnsiColor::Yellow | AnsiColor::BrightYellow => palette.warning,
        AnsiColor::Blue | AnsiColor::BrightBlue => palette.folder,
        AnsiColor::Magenta | AnsiColor::BrightMagenta => palette.accent,
        AnsiColor::Cyan | AnsiColor::BrightCyan => palette.mark,
        AnsiColor::White | AnsiColor::BrightWhite => palette.text,
    }
}

pub(crate) fn class_color(palette: Palette, class: tn_core::highlight::LineClass) -> Option<Hsla> {
    use tn_core::highlight::{DiffKind, LineClass, LogLevel};
    match class {
        LineClass::Plain => None,
        LineClass::Log(LogLevel::Error) => Some(palette.danger),
        LineClass::Log(LogLevel::Warn) => Some(palette.warning),
        LineClass::Log(_) => Some(palette.text_muted),
        LineClass::Diff(DiffKind::Add) => Some(palette.success),
        LineClass::Diff(DiffKind::Remove) => Some(palette.danger),
        LineClass::Diff(DiffKind::Hunk) | LineClass::Diff(DiffKind::Meta) => {
            Some(palette.text_muted)
        }
        // Разметка Markdown: заголовок — как имя каталога (это структура),
        // цитата, код и линия — приглушённым.
        LineClass::Heading(_) => Some(palette.folder),
        LineClass::Quote | LineClass::Code | LineClass::Rule => Some(palette.text_muted),
    }
}

/// Прогресс задачи для строки состояния: «copy 2/5 · 40%». Считается по байтам,
/// когда их знает очередь, и по файлам, когда байтов ещё нет (пустые файлы).
fn job_progress_text(shell: &tn_shell::Shell) -> Option<String> {
    let job = shell.current_job()?;
    // Байты, если очередь их знает; иначе файлы (пустые файлы байтов не дают);
    // иначе ноль — деления на ноль здесь быть не может.
    // Как в окне прогресса: байты только пока они двигаются, иначе — файлы.
    let percent = if job.bytes_done > 0 {
        percent_of(job.bytes_done, job.bytes_total).unwrap_or(0)
    } else {
        percent_of(job.files_done as u64, job.files_total as u64).unwrap_or(0)
    };
    Some(format!(
        "{} {}/{} · {}%",
        job.kind, job.files_done, job.files_total, percent
    ))
}

/// Процент сделанного, если работа вообще измерима: `None` вместо деления на ноль.
pub(crate) fn percent_of(done: u64, total: u64) -> Option<u64> {
    (total > 0).then(|| (done.saturating_mul(100) / total).min(100))
}

fn status_text(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Done => String::new(),
        Outcome::Queued(id) => format!("в очередь: задача {id}"),
        Outcome::Question(question) => format!("вопрос: {question}"),
        Outcome::Error(message) => format!("ошибка: {message}"),
        Outcome::Quit => "выход".to_string(),
    }
}

// Окно

/// Заголовок окна: имя каталога и путь — по заголовку видно, где ты, даже если окно свёрнуто в
/// панель задач.
fn window_title(shell: &tn_shell::Shell) -> String {
    let path = shell.pane(shell.active()).location().display().to_string();
    format!("{path} — Total Navigator")
}

#[derive(Clone, Copy)]
enum ColResizeKind {
    Size,
    Date,
}

#[derive(Clone, Copy)]
enum ContextMenuKind {
    Row,
    /// Пустое место панели: меню про каталог, а не про строку под мышью. Состав — только
    /// действия над текущим каталогом, поэтому курсор панели
    /// этот щелчок не двигает.
    PanelEmpty,
    Tab {
        side: Side,
    },
}

#[derive(Clone, Copy)]
struct ContextMenu {
    kind: ContextMenuKind,
    x: f32,
    y: f32,
    selected: usize,
}

/// Корень окна с моделью. Держит `Shell` целиком: окно — единственный владелец состояния,
/// а `tn-tui` остаётся вторым фронтендом той же машины.
pub struct NavigatorRoot {
    shell: Shell,
    focus: gpui_kit::FocusHandle,
    focus_initialized: bool,
    /// Модальный слой был открыт в прошлом кадре: переход «открыт → закрыт» —
    /// явный повод вернуть фокус корню, а не надеяться только на защёлку выше.
    modal_was_open: bool,
    status: String,
    /// Последний выставленный заголовок: `set_window_title` зовётся только при
    /// изменении, чтобы не дёргать окно каждый кадр.
    title: String,
    /// Где начинается список каждой панели: заполняется отрисовкой, читается мышью.
    list_top: [ListTop; 2],
    /// Полосы панелей: трек и место захвата — тот же `ScrollPointer`, что у полос окон
    /// `F3`/`F4`. Один тип на все полосы окна, значит, и ведут они себя одинаково.
    panel_scroll: [crate::windows::ScrollPointer; 2],
    /// Дробная часть прокрутки тачпада отдельно для каждой панели.
    wheel_remainder: [f32; 2],
    /// Прошлый клик: панель, строка и когда. Из пары кликов складывается двойной,
    /// который открывает каталог (в TC и в проводниках это основная привычка).
    last_click: Option<(Side, std::path::PathBuf, usize, Instant)>,
    /// Перетаскивание разделителя панелей; второй быстрый клик возвращает 50/50.
    split_dragging: bool,
    split_last_click: Option<Instant>,
    /// Где по горизонтали начинается каждый раздел меню — записано отрисовкой. Так меню встаёт под
    /// своим пунктом и при клике, и при `F9`: измеренная позиция точнее, чем «запомнить x клика».
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
    /// Запасной якорь: `x` последнего клика по разделу.
    menu_anchor: f32,
    /// Открытые окна просмотра и правки: одно на слой, как `F3`/`F4` в первой
    /// версии. Живут ровно столько, сколько открыт слой в модели.
    viewer_window: Option<gpui_kit::AnyWindowHandle>,
    editor_window: Option<gpui_kit::AnyWindowHandle>,
    /// Платформа отказала в окне: не стучимся в неё каждый кадр. Сбрасывается,
    /// когда слой закрыли, — следующее `F3`/`F4` снова попробует.
    viewer_window_failed: bool,
    editor_window_failed: bool,
    /// Отложенный эффект окон уже поставлен: `render` только замечает
    /// расхождение, а открывает/закрывает окна один `defer` за раз.
    windows_queued: bool,
    /// Окна инструментов: `(id слота, ручка окна)` — по одному
    /// на немодальный слот-инструмент. Живут ровно столько, сколько слот в модели.
    tool_windows: Vec<(u64, gpui_kit::AnyWindowHandle)>,
    /// Слоты, которым платформа отказала в окне: не стучимся каждый кадр.
    /// Запись сбрасывается, когда слот закрыт, — следующее открытие попробует снова.
    tool_windows_failed: Vec<u64>,
    /// Подписка на перехват `Tab`. Держать её обязательно: `Subscription::drop`
    /// отписывает, и выроненная подписка молча возвращает баг «`Tab` не работает».
    _tab_interceptor: gpui_kit::Subscription,
    /// Подписка на активность окна: заголовок темы различает активное и неактивное
    /// окно, но кадр сам по себе при смене фокуса не приходит. Ставится из
    /// `tn-app` после создания корня — там есть окно.
    _activation: Option<gpui_kit::Subscription>,
    /// Подписка на смену темы ОС (`gpui_kit_theme::watch`): живёт в корне,
    /// потому что выбор темы меняется в меню — подписка со старым выбором
    /// перекрыла бы ручной выбор при следующем сигнале системы.
    theme_watch: Option<gpui_kit::Subscription>,
    /// Тема, применённая сейчас: смена в модели видна по расхождению с ней.
    theme_applied: Option<String>,
    /// Отложенное применение темы уже поставлено (`defer` за раз).
    theme_queued: bool,
    /// Ручка главного окна: через неё отложенное применение ставит тему
    /// с окном (подписка и полоса заголовка требуют окно). Ставит `tn-app`.
    main_window: Option<gpui_kit::AnyWindowHandle>,
    /// Сколько раз `Tab` пришёл перехватом. Нужно тесту окна: без счётчика нельзя
    /// отличить работающий перехват от случайного попадания в `on_key_down` —
    /// именно эта разница и держала баг живым при зелёном тесте.
    tabs_intercepted: u32,
    /// `Tick::more` прошлого отложенного тика: по нему кадр просит следующий, не
    /// трогая очередь сам (`render` не меняет модель, `AGENTS.md` §5.3).
    tick_more: bool,
    /// Поколение диалога: инкрементируется при каждом новом открытии `Shell::dialog`,
    /// чтобы `window.use_keyed_state` не переиспользовал старый фокус и выделение.
    dialog_gen: std::cell::Cell<u64>,
    dialog_open_seen: std::cell::Cell<bool>,
    /// Кэш автодополнения пути в шапке: `(введённый текст, подходящие каталоги)`.
    path_comp_cache: std::cell::RefCell<(String, Vec<std::path::PathBuf>)>,
    path_comp_index: std::cell::Cell<Option<usize>>,
    path_input_bounds: std::rc::Rc<std::cell::Cell<Option<(f32, f32, f32)>>>,
    size_col_width: f32,
    date_col_width: f32,
    col_resizing: Option<(ColResizeKind, f32, f32)>,
    col_edges: [std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>; 2],
    context_menu: Option<ContextMenu>,
}

impl NavigatorRoot {
    pub fn new(shell: Shell, cx: &mut Context<Self>) -> Self {
        // `Tab` перехватывается **до привязок**, а не в `on_key_down`.
        // `Root` из `gpui-base` вешает `tab`/`shift-tab` на переход фокуса, и событие, которое разобрала
        // привязка, до обработчика клавиш не доходит: `Tab` не переключал панели, хотя headless-тест окна
        // (там привязок `Root` нет) его видел. Перехват идёт раньше привязок и гасит событие; что значит
        // `Tab`, по-прежнему решает `tn_shell::press`.
        let weak = cx.weak_entity();
        let tab_interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            let modifiers = event.keystroke.modifiers;
            let key_lower = event.keystroke.key.trim().to_lowercase();
            let (in_main_window, context_menu_open) = weak
                .update(cx, |this: &mut Self, cx| {
                    let in_main = this.focus.contains_focused(window, cx);
                    if in_main {
                        this.shell
                            .set_dialog_focused(!this.focus.is_focused(window));
                    }
                    (in_main, this.context_menu.is_some())
                })
                .unwrap_or((false, false));
            if !in_main_window {
                return;
            }
            // Контекстное меню получает клавиши в on_key_down; не перехватываем Tab,
            // стрелки формы пути или переключение панели под открытым меню.
            if context_menu_open {
                return;
            }
            let path_nav = !modifiers.control
                && !modifiers.alt
                && !modifiers.platform
                && matches!(
                    key_lower.as_str(),
                    "tab" | "up" | "arrowup" | "down" | "arrowdown" | "enter"
                );
            if path_nav {
                let handled_path = weak
                    .update(cx, |this: &mut Self, cx| {
                        let Some(dialog) = this.shell.dialog() else {
                            return false;
                        };
                        if dialog.kind != tn_core::dialog::DialogKind::Path {
                            return false;
                        }
                        let completions = this.path_completions(&dialog.text, cx);
                        if completions.is_empty() {
                            return false;
                        }
                        match key_lower.as_str() {
                            "down" | "arrowdown" => {
                                let next = match this.path_comp_index.get() {
                                    Some(i) => (i + 1).min(completions.len() - 1),
                                    None => 0,
                                };
                                this.path_comp_index.set(Some(next));
                                cx.notify();
                                true
                            }
                            "up" | "arrowup" => {
                                let next = match this.path_comp_index.get() {
                                    Some(i) => i.saturating_sub(1),
                                    None => completions.len() - 1,
                                };
                                this.path_comp_index.set(Some(next));
                                cx.notify();
                                true
                            }
                            "enter" => {
                                let Some(idx) = this.path_comp_index.get() else {
                                    return false;
                                };
                                let fill = format!(
                                    "{}{}",
                                    completions[idx.min(completions.len() - 1)].display(),
                                    std::path::MAIN_SEPARATOR
                                );
                                let caret = fill.len();
                                this.apply_dialog_action(DialogAction::InputChanged {
                                    target: DialogInputTarget::Text,
                                    text: fill,
                                    caret,
                                    selection: None,
                                });
                                this.apply_dialog_action(DialogAction::Accept);
                                cx.notify();
                                true
                            }
                            "tab" => {
                                let idx = this
                                    .path_comp_index
                                    .get()
                                    .unwrap_or(0)
                                    .min(completions.len() - 1);
                                let fill = format!(
                                    "{}{}",
                                    completions[idx].display(),
                                    std::path::MAIN_SEPARATOR
                                );
                                let caret = fill.len();
                                this.apply_dialog_action(DialogAction::InputChanged {
                                    target: DialogInputTarget::Text,
                                    text: fill,
                                    caret,
                                    selection: None,
                                });
                                cx.notify();
                                true
                            }
                            _ => false,
                        }
                    })
                    .unwrap_or(false);
                if handled_path {
                    cx.stop_propagation();
                    return;
                }
            }
            // `Tab` в форме/свойствах принадлежит модели, а не `Root`: иначе фокус
            // уезжает на кнопку шапки вместо следующего поля.
            if key_lower == "tab" && !modifiers.control && !modifiers.alt && !modifiers.platform {
                let input_focused = window.has_focused_input(cx);
                let handled = weak
                    .update(cx, |this: &mut Self, cx| {
                        if this.shell.dialog_owner() != tn_shell::DialogOwner::Main {
                            return false;
                        }
                        let Some(dialog) = this.shell.dialog() else {
                            return false;
                        };
                        let form = dialog.is_form()
                            || dialog.kind == tn_core::dialog::DialogKind::Properties;
                        if !form || !input_focused {
                            return false;
                        }
                        let text = if modifiers.shift { "shift-tab" } else { "tab" };
                        let outcome = this.shell.press_main(text);
                        this.status = status_text(&outcome);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if handled {
                    cx.stop_propagation();
                    return;
                }
            }
            if !crate::input::is_pane_switch(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
                modifiers.platform,
            ) {
                return;
            }
            let handled = weak
                .update(cx, |this: &mut Self, cx| {
                    // Перехват относится только к окну панелей, а не к F3/F4 или кнопке.
                    if !this.focus.is_focused(window) {
                        return false;
                    }
                    if debug_input() {
                        eprintln!("tn: клавиша tab (перехват)");
                    }
                    this.tabs_intercepted += 1;
                    let outcome = this.shell.press_main("tab");
                    this.status = status_text(&outcome);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });
        Self {
            shell,
            focus: cx.focus_handle(),
            focus_initialized: false,
            modal_was_open: false,
            status: String::new(),
            title: String::new(),
            list_top: [
                std::rc::Rc::new(std::cell::Cell::new(None)),
                std::rc::Rc::new(std::cell::Cell::new(None)),
            ],
            panel_scroll: [
                crate::windows::ScrollPointer::default(),
                crate::windows::ScrollPointer::default(),
            ],
            wheel_remainder: [0.0; 2],
            last_click: None,
            split_dragging: false,
            split_last_click: None,
            section_x: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            menu_anchor: 0.0,
            viewer_window: None,
            editor_window: None,
            viewer_window_failed: false,
            editor_window_failed: false,
            windows_queued: false,
            tool_windows: Vec::new(),
            tool_windows_failed: Vec::new(),
            tick_more: false,
            dialog_gen: std::cell::Cell::new(0),
            dialog_open_seen: std::cell::Cell::new(false),
            path_comp_cache: std::cell::RefCell::new((String::new(), Vec::new())),
            path_comp_index: std::cell::Cell::new(None),
            path_input_bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            size_col_width: 80.0,
            date_col_width: 118.0,
            col_resizing: None,
            col_edges: [
                std::rc::Rc::new(std::cell::Cell::new(None)),
                std::rc::Rc::new(std::cell::Cell::new(None)),
            ],
            context_menu: None,
            _tab_interceptor: tab_interceptor,
            _activation: None,
            theme_watch: None,
            theme_applied: None,
            theme_queued: false,
            main_window: None,
            tabs_intercepted: 0,
        }
    }

    /// Следит за активностью окна: полоса заголовка перерисовывается, когда окно
    /// получает или теряет фокус, а не только при следующем действии.
    pub fn watch_window_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._activation = Some(cx.observe_window_activation(window, |_, _, cx| {
            cx.notify();
        }));
    }

    /// Ручка главного окна от `tn-app`: отложенная смена темы идёт через неё.
    pub fn set_main_window_handle(&mut self, handle: gpui_kit::AnyWindowHandle) {
        self.main_window = Some(handle);
    }

    /// Подписка на смену темы ОС от `tn-app`: корень владеет ею, чтобы смена
    /// выбора в меню могла её перекрыть (`apply_theme`).
    pub fn set_theme_watch(&mut self, subscription: gpui_kit::Subscription) {
        self.theme_watch = Some(subscription);
    }

    /// Сколько `Tab` прошло перехватом. По этому числу тест окна понимает, что
    /// клавиша действительно ловится до привязок фокуса, а не «просто повезло».
    pub fn tabs_intercepted(&self) -> u32 {
        self.tabs_intercepted
    }

    pub fn shell(&self) -> &Shell {
        &self.shell
    }

    /// Панель, в которой сейчас рисуется быстрый просмотр. `None` — просмотр выключен.
    /// Нужно и рендеру, и тесту окна: третьей колонки у него нет.
    pub fn quick_pane(&self) -> Option<Side> {
        self.shell
            .quick_is_on()
            .then(|| crate::view::quick_pane(self.shell.active()))
    }

    /// Прокрутить очередь и чтение каталогов тем же путём, что кадр окна. Нужно тестам окна: они ходят
    /// по диску как живое окно и не должны зависеть от расписания кадров.
    pub fn drain(&mut self) -> bool {
        self.shell.tick_budgeted(tn_shell::FRAME_BUDGET).more
    }

    /// Панель быстрого просмотра (`Ctrl+Q`): заголовок, подпись и первые строки. Ничего не читает —
    /// содержимое уже пришло из очереди задач (`tn-shell`), поэтому кадр не ждёт диска.
    fn quick_element(&self, palette: Palette) -> gpui_kit::AnyElement {
        let (title, note, lines) = match self.shell.quick_view() {
            Some(view) => (view.title(), view.note.clone(), view.lines.clone()),
            None => ("Быстрый просмотр".to_string(), "…".to_string(), Vec::new()),
        };
        let mut column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .p_1()
            .gap_1()
            .bg(palette.content)
            .child(div().flex_none().text_color(palette.accent).child(title))
            .child(
                div()
                    .flex_none()
                    .text_color(fade(palette.text_muted, DIM_OPACITY))
                    .child(note),
            );
        for line in lines {
            column = column.child(
                div()
                    .flex_none()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(palette.text)
                    .child(line),
            );
        }
        column.into_any_element()
    }

    fn tree_scroll_metrics(&self, side: Side, rows_visible: usize) -> (usize, usize) {
        let rows = self.shell.pane(side).directory_tree().visible_rows();
        let selected = rows.iter().position(|row| row.selected).unwrap_or(0);
        let first = selected
            .saturating_sub(rows_visible / 2)
            .min(rows.len().saturating_sub(rows_visible));
        (rows.len(), first)
    }

    /// Полоса прокрутки панели: ползунок по доле хода, клик по треку — прыжок на место,
    /// протяжка тянет ползунок. Геометрию считает `ScrollTrack` (одна арифметика с окнами
    /// `F3`/`F4`), а верхнюю строку ставит модель (`panel_scroll_fraction`) — окно не решает,
    /// куда поедет список, и курсор модель подтягивает в окно сама.
    ///
    /// Полоса живёт **рядом** с панелью, а не поверх неё: иначе клик по полосе доходил бы и
    /// до панели и ставил бы курсор на строку под мышью.
    fn panel_scroll_bar(
        &self,
        side: Side,
        visible_rows: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let index = match side {
            Side::Left => 0,
            Side::Right => 1,
        };
        let rows_visible = visible_rows.max(1);
        let (total, first) = if self.shell.pane(side).tree_mode() {
            self.tree_scroll_metrics(side, rows_visible)
        } else {
            let model = pane_of(&self.shell.snapshot(side));
            (model.rows.len(), model.window(rows_visible).start)
        };
        // Метка «список длиннее окна»: без неё полоса — просто серый столбик.
        let needed = total > rows_visible;
        let measured = std::rc::Rc::clone(&self.panel_scroll[index].bounds);
        let height = self.panel_scroll[index]
            .bounds
            .get()
            .map(|(_, height)| height)
            .unwrap_or(0.0);
        let thumb = needed
            .then(|| {
                tn_core::textwin::ScrollTrack::new(f64::from(height), total, rows_visible, first)
            })
            .flatten();
        let weak = cx.weak_entity();
        let mut bar = div()
            // `id` — **после** `on_children_prepainted`: `id` превращает `Div` в `Stateful`, а у
            // `Stateful` этого метода нет (`gpui-kit` 0.12) — на этом и спотыкалась сборка.
            .flex()
            .flex_col()
            .flex_none()
            .w(px(PANEL_SCROLLBAR_WIDTH))
            // Высоту полоса берёт у ряда (`align-items: stretch`) — своей `h_full()` не
            // просит: иначе она тянула бы раскладку и спорила с правилом полосы меню.
            .self_stretch()
            // Полоса видна только когда список длиннее окна; иначе она сливается с фоном списка,
            // но место остаётся — панели не прыгают на её ширину.
            .bg(if needed {
                fade(palette.border, 0.5)
            } else {
                palette.content
            })
            .on_children_prepainted(move |bounds, _window, cx| {
                let next = bounds
                    .first()
                    .map(|bounds| (f32::from(bounds.origin.y), f32::from(bounds.size.height)));
                let old = measured.get();
                measured.set(next);
                // Высота трека меняется при изменении размера окна: ползунок пересчитывается
                // следующим кадром, а не в отрисовке (править модель в `render` нельзя).
                if old.map(|(_, height)| height) != next.map(|(_, height)| height) {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |_this, cx| cx.notify());
                    });
                }
            })
            .id(format!("panel-scrollbar-{index}"));
        let track_inner = div()
            .relative()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .children(thumb.map(|track| {
                div()
                    .absolute()
                    .right(px(2.))
                    .top(px(track.thumb_top as f32))
                    .w(px(6.))
                    .h(px(track.thumb_height as f32))
                    .rounded(px(gpui_kit_theme::RADIUS_CONTROL))
                    .bg(palette.text_muted)
            }));
        if !needed {
            // Ширину не сбрасываем: место под полосу зарезервировано всегда (см. выше),
            // иначе список прыгал бы на её ширину при пересечении порога `needed`.
            return bar.child(track_inner).opacity(0.0);
        }
        bar = bar
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(
                    move |this: &mut Self, event: &gpui_kit::MouseDownEvent, _window, cx| {
                        this.panel_scroll[index].grab.set(None);
                        let Some((height, total, visible, first)) =
                            this.panel_geometry(side, visible_rows)
                        else {
                            return;
                        };
                        let Some(track) =
                            tn_core::textwin::ScrollTrack::new(height, total, visible, first)
                        else {
                            return;
                        };
                        let Some((top, _)) = this.panel_scroll[index].bounds.get() else {
                            return;
                        };
                        let y = f64::from(f32::from(event.position.y) - top);
                        let Some(grab) = track.grab_offset(y) else {
                            return;
                        };
                        this.panel_scroll[index].grab.set(Some(grab));
                        if let Some(fraction) = track.fraction(y, grab) {
                            this.shell.panel_scroll_fraction_with_rows(
                                side,
                                fraction,
                                visible_rows,
                            );
                            cx.notify();
                        }
                    },
                ),
            )
            .on_mouse_move(cx.listener(
                move |this: &mut Self, event: &gpui_kit::MouseMoveEvent, _window, cx| {
                    if event.pressed_button != Some(gpui_kit::MouseButton::Left) {
                        this.panel_scroll[index].grab.set(None);
                        return;
                    }
                    let Some(grab) = this.panel_scroll[index].grab.get() else {
                        return;
                    };
                    let Some((height, total, visible, first)) =
                        this.panel_geometry(side, visible_rows)
                    else {
                        return;
                    };
                    let Some(track) =
                        tn_core::textwin::ScrollTrack::new(height, total, visible, first)
                    else {
                        return;
                    };
                    let Some((top, _)) = this.panel_scroll[index].bounds.get() else {
                        return;
                    };
                    let y = f64::from(f32::from(event.position.y) - top);
                    if let Some(fraction) = track.fraction(y, grab) {
                        this.shell
                            .panel_scroll_fraction_with_rows(side, fraction, visible_rows);
                        cx.notify();
                    }
                },
            ))
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this: &mut Self, _, _window, cx| {
                    this.panel_scroll[index].grab.set(None);
                    cx.notify();
                }),
            )
            .child(track_inner);
        bar
    }

    /// Геометрия трека панели по текущему состоянию модели: `(высота, всего, видимых, верх)`.
    /// Спрашивается и отрисовкой, и мышью — поэтому список и ползунок не расходятся.
    fn panel_geometry(
        &self,
        side: Side,
        visible_rows: usize,
    ) -> Option<(f64, usize, usize, usize)> {
        let index = match side {
            Side::Left => 0,
            Side::Right => 1,
        };
        let (_, height) = self.panel_scroll[index].bounds.get()?;
        let visible = visible_rows.max(1);
        let pane = self.shell.pane(side);
        if pane.tree_mode() {
            let (total, first) = self.tree_scroll_metrics(side, visible);
            Some((f64::from(height), total, visible, first))
        } else {
            let model = pane_of(&self.shell.snapshot(side));
            Some((
                f64::from(height),
                model.rows.len(),
                visible,
                model.window(visible).start,
            ))
        }
    }

    /// Панель как элемент: клик по строке ставит курсор, клик по пустому месту делает панель активной.
    /// Номер строки считается той же формулой (`input::click_row`), что и попадание мыши: окно знает
    /// своё начало, поэтому строка под мышью и строка под курсором — одна и та же.
    fn pane_element(
        &self,
        side: Side,
        rows_visible: usize,
        pane_width: f32,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let model = pane_of(&self.shell.snapshot(side));
        let window_range = model.window(rows_visible);
        let row_height = panel_row_px(window);
        let tree_mode = self.shell.pane(side).tree_mode();
        let tree_rows = if tree_mode {
            self.shell.pane(side).directory_tree().visible_rows()
        } else {
            Vec::new()
        };
        let (first_visible, visible_len, total) = if tree_mode {
            let selected = tree_rows.iter().position(|row| row.selected).unwrap_or(0);
            let start = selected
                .saturating_sub(rows_visible / 2)
                .min(tree_rows.len().saturating_sub(rows_visible));
            (
                start,
                rows_visible.min(tree_rows.len().saturating_sub(start)),
                tree_rows.len(),
            )
        } else {
            (window_range.start, window_range.len(), model.rows.len())
        };
        // Быстрый просмотр живёт в неактивной панели: активная остаётся списком,
        // а третьей колонки нет.
        let quick_here =
            self.shell.quick_is_on() && side == crate::view::quick_pane(self.shell.active());
        let filter = self.shell.pane(side).filter().to_string();
        let (shown, total_count) = self.shell.pane(side).counts();

        let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
        if !quick_here {
            if tree_mode {
                for (index, row) in tree_rows
                    .iter()
                    .enumerate()
                    .skip(first_visible)
                    .take(visible_len)
                {
                    let selected = row.selected;
                    let expandable = row.expandable;
                    let path = row.path.clone();
                    let side_for_toggle = side;
                    let tree_look = RowLook {
                        cursor: selected,
                        marked: false,
                        hover: false,
                        active: model.active,
                    };
                    let mut line = div()
                        .id(format!("{side:?}-tree-row-{index}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .w_full()
                        .h(px(row_height))
                        .px_1();
                    if selected {
                        line = line.bg(list::row_background(tree_look, &palette));
                    } else {
                        let hover = list::row_background(
                            RowLook {
                                hover: true,
                                ..tree_look
                            },
                            &palette,
                        );
                        line = line.hover(move |this| this.bg(hover));
                    }
                    let twisty = if !expandable {
                        " "
                    } else if row.expanded {
                        "▾"
                    } else {
                        "▸"
                    };
                    let label = row
                        .path
                        .file_name()
                        .unwrap_or(row.path.as_os_str())
                        .to_string_lossy()
                        .into_owned();
                    let toggle_path = path.clone();
                    let toggle_color = if selected {
                        list::row_foreground(tree_look, &palette)
                    } else if expandable {
                        palette.accent
                    } else {
                        palette.text_muted
                    };
                    let label_color = if selected {
                        list::row_foreground(tree_look, &palette)
                    } else if row.current {
                        palette.accent
                    } else {
                        palette.text
                    };
                    let toggle = div()
                        .flex_none()
                        .w(px(20.))
                        .h(px(row_height))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(toggle_color)
                        .child(twisty)
                        .on_mouse_down(
                            gpui_kit::MouseButton::Left,
                            cx.listener(move |this: &mut Self, _, _window, cx| {
                                if expandable {
                                    let outcome =
                                        this.shell.tree_toggle_node(side_for_toggle, &toggle_path);
                                    this.status = status_text(&outcome);
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }),
                        );
                    rows.push(
                        line.child(div().flex_none().w(px((row.depth as f32 * 14.0).min(280.))))
                            .child(toggle)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_color(label_color)
                                    .child(label),
                            )
                            .into_any_element(),
                    );
                }
                if tree_rows.is_empty() {
                    rows.push(
                        div()
                            .px_2()
                            .py_1()
                            .text_color(palette.text_muted)
                            .child("дерево пусто")
                            .into_any_element(),
                    );
                }
            } else {
                for offset in 0..visible_len {
                    // Идентификатор строки по индексу, а не месту экрана.
                    let file = first_visible + offset;
                    rows.push(row_element(
                        palette,
                        &model.rows[window_range.start + offset],
                        model.active,
                        model.brief,
                        model.thumbnails,
                        self.size_col_width,
                        self.date_col_width,
                        row_height,
                        format!("{side:?}-row-{file}"),
                    ));
                }
                if model.rows.is_empty() {
                    rows.push(
                        div()
                            .px_2()
                            .py_1()
                            .text_color(fade(palette.text_muted, DIM_OPACITY))
                            .child("каталог пуст")
                            .into_any_element(),
                    );
                }
            }
        }

        let index = match side {
            Side::Left => 0,
            Side::Right => 1,
        };
        let top = std::rc::Rc::clone(&self.list_top[index]);
        let list_top = std::rc::Rc::clone(&self.list_top[index]);
        let content = if quick_here {
            self.quick_element(palette)
        } else {
            div()
                .flex()
                .flex_col()
                // Свои границы знает только отрисовка: запоминаем верх первой
                // строки, чтобы клик считался от него, а не от окна.
                .on_children_prepainted(move |bounds, _window, _cx| {
                    list_top.set(bounds.first().map(|bounds| bounds.origin.y));
                })
                .children(rows)
                .into_any_element()
        };

        let filter_bar = if !filter.is_empty() && !tree_mode {
            let label = format!("Фильтр: {filter} · показано {shown} из {total_count}");
            let side_for_clear = side;
            Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(row_height))
                    .px_1()
                    .bg(palette.chrome)
                    .text_color(palette.text_muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label),
                    )
                    .child(
                        icon_button(format!("filter-clear-{}", side.id()), IconName::Close)
                            .ghost()
                            .tooltip("Сбросить фильтр")
                            .on_click(cx.listener(move |this: &mut Self, _, _window, cx| {
                                let outcome = this.shell.clear_filter(side_for_clear);
                                this.status = status_text(&outcome);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let top_right = std::rc::Rc::clone(&self.list_top[index]);
        let tree_rows_right = tree_rows.clone();
        let list_box = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .self_stretch()
            .overflow_hidden()
            // Фон списка — всегда `content`, как у таблицы: активная и неактивная панели
            // одинаковые, фокус показывает только подчёркивание шапки.
            .bg(palette.content)
            .on_mouse_up(
                gpui_kit::MouseButton::Right,
                cx.listener(
                    move |this: &mut Self, event: &gpui_kit::MouseUpEvent, _w, cx| {
                        if this.shell.active() != side {
                            this.shell.dispatch_switch(side);
                        }
                        // Щелчок по строке — меню этой строки (курсор ставится на неё). Щелчок мимо
                        // строки (ниже последней, по пустому месту) и щелчок в быстром просмотре —
                        // меню каталога: строки под мышью нет, и двигать курсор нечем и незачем.
                        let mut on_row = false;
                        if !quick_here && let Some(list_top) = top_right.get() {
                            let y = f32::from(event.position.y - list_top);
                            if y >= 0.0
                                && let Some(row) = crate::input::click_row(
                                    y,
                                    row_height,
                                    first_visible,
                                    rows_visible,
                                    total,
                                )
                            {
                                on_row = true;
                                if tree_mode {
                                    if let Some(tree_row) = tree_rows_right.get(row) {
                                        let outcome = this.shell.tree_select(side, &tree_row.path);
                                        this.status = status_text(&outcome);
                                    }
                                } else {
                                    let _ = this.shell.click_at(side, row + 1);
                                }
                                this.context_menu = Some(ContextMenu {
                                    kind: ContextMenuKind::Row,
                                    x: f32::from(event.position.x),
                                    y: f32::from(event.position.y),
                                    selected: 0,
                                });
                            }
                        }
                        if !on_row {
                            this.context_menu = Some(ContextMenu {
                                kind: ContextMenuKind::PanelEmpty,
                                x: f32::from(event.position.x),
                                y: f32::from(event.position.y),
                                selected: 0,
                            });
                        }
                        cx.notify();
                    },
                ),
            )
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(
                    move |this: &mut Self, event: &gpui_kit::MouseDownEvent, _w, cx| {
                        if this.shell.active() != side {
                            this.shell.dispatch_switch(side);
                        }
                        // В панели быстрого просмотра нет списка: клик только делает
                        // её активной, строку под мышью искать негде.
                        if quick_here {
                            this.status.clear();
                            cx.notify();
                            return;
                        }
                        // Строка под мышью: от верха списка, который записала
                        // отрисовка, шагами по высоте строки. Клик по заголовку
                        // панели строку не двигает — там списка ещё нет.
                        let Some(list_top) = top.get() else {
                            cx.notify();
                            return;
                        };
                        let y = f32::from(event.position.y - list_top);
                        if y < 0.0 {
                            this.status.clear();
                            cx.notify();
                            return;
                        }
                        let Some(row) = crate::input::click_row(
                            y,
                            row_height,
                            first_visible,
                            rows_visible,
                            total,
                        ) else {
                            cx.notify();
                            return;
                        };
                        if debug_input() {
                            eprintln!(
                                "tn: клик {side:?} x={} y={} -> строка {}",
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                row + 1
                            );
                        }
                        // `click_row` считает с нуля, протокол — с единицы.
                        let (outcome, allow_double_click) = if tree_mode {
                            match tree_rows.get(row) {
                                Some(tree_row) => {
                                    (this.shell.tree_select(side, &tree_row.path), true)
                                }
                                None => (Outcome::Error("tree-row-not-visible".to_string()), false),
                            }
                        } else {
                            click_row_with_modifiers(
                                &mut this.shell,
                                side,
                                row + 1,
                                event.modifiers,
                            )
                        };
                        this.status = status_text(&outcome);
                        if !allow_double_click {
                            this.last_click = None;
                            cx.notify();
                            return;
                        }
                        // Сверяем не только индекс, но и путь: после фонового перечитывания на той же
                        // строке может стоять уже другой файл.
                        let clicked_path = if tree_mode {
                            tree_rows.get(row).map(|entry| entry.path.clone())
                        } else {
                            this.shell
                                .pane(side)
                                .rows()
                                .get(row)
                                .map(|entry| entry.path().to_path_buf())
                        };
                        let now = Instant::now();
                        let previous = this.last_click.as_ref().and_then(
                            |(last_side, last_path, last_row, at)| {
                                (*last_side == side && Some(last_path) == clicked_path.as_ref())
                                    .then(|| {
                                        (*last_row, now.duration_since(*at).as_millis() as u64)
                                    })
                            },
                        );
                        let previous_row = previous.map(|(last_row, _)| last_row);
                        let elapsed = previous.map_or(u64::MAX, |(_, elapsed)| elapsed);
                        if clicked_path.is_some()
                            && crate::input::is_double_click(previous_row, row, elapsed)
                        {
                            this.last_click = None;
                            let opened = this.shell.press_main("enter");
                            this.status = status_text(&opened);
                        } else if let Some(path) = clicked_path {
                            this.last_click = Some((side, path, row, now));
                        } else {
                            this.last_click = None;
                        }
                        cx.notify();
                    },
                ),
            )
            .child(content)
            // Колесо идёт тем же путём, что `wheel down 3` в протоколе: считает
            // строки панель, а не вьюха, поэтому окно у TUI и окна одно и то же.
            .on_scroll(cx.listener(
                move |this: &mut Self, event: &gpui_kit::ScrollEvent, _window, cx| {
                    let rows =
                        wheel_rows_accumulated(event, row_height, &mut this.wheel_remainder[index]);
                    if debug_input() {
                        eprintln!(
                            "tn: колесо {side:?} дельта={:?} -> строк {}",
                            event.delta, rows
                        );
                    }
                    if rows == 0 {
                        return;
                    }
                    if this.shell.active() != side {
                        this.shell.dispatch_switch(side);
                    }
                    this.shell.scroll(rows);
                    cx.notify();
                },
            ));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(pane_width))
            .self_stretch()
            .min_w(px(0.))
            .overflow_hidden()
            .bg(palette.content)
            .child(pane_tabs(side, &self.shell, palette, cx))
            .child(pane_header(
                self,
                &model,
                side,
                palette,
                &header_summary(&self.shell, side),
                window,
                cx,
            ))
            .when(!tree_mode, |this| {
                this.child(pane_columns(
                    side,
                    &self.shell,
                    model.brief,
                    self.size_col_width,
                    self.date_col_width,
                    row_height,
                    std::rc::Rc::clone(&self.col_edges[index]),
                    palette,
                    cx,
                ))
            })
            .children(filter_bar)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(list_box)
                    .child(self.panel_scroll_bar(side, rows_visible, palette, cx)),
            )
    }

    /// Любое действие мыши в диалоге идёт через модель (`tn-shell`), без второго состояния во вьюхе.
    pub(crate) fn apply_dialog_action(&mut self, action: DialogAction) {
        let outcome = match action {
            DialogAction::InputChanged {
                target,
                text,
                caret,
                selection,
            } => match target {
                DialogInputTarget::Text => self.shell.dialog_input_changed(text, caret, selection),
                DialogInputTarget::FormField(index) => self
                    .shell
                    .dialog_field_changed(index, text, caret, selection),
                DialogInputTarget::DateRow { index, id } => {
                    let _ = self.shell.dialog_focus_row(index);
                    self.shell.dialog_date_changed(&id, &text)
                }
            },
            DialogAction::InputFocused(target) => match target {
                DialogInputTarget::Text => Outcome::Done,
                DialogInputTarget::FormField(index) => self.shell.dialog_focus_field(index),
                DialogInputTarget::DateRow { index, .. } => self.shell.dialog_focus_row(index),
            },
            DialogAction::Accept => self.shell.dialog_accept(),
            DialogAction::Choose(choice) => self.shell.dialog_choose(choice),
            DialogAction::Cancel => self.shell.dialog_cancel(),
            DialogAction::FocusField(index) => self.shell.dialog_focus_field(index),
            DialogAction::FocusRow(index) => self.shell.dialog_focus_row(index),
            DialogAction::ToggleRow(index) => self.shell.dialog_toggle_row_at(index),
            DialogAction::DateNow(id) => self.shell.dialog_set_date(&id, "now"),
            DialogAction::PickAccept(index) => {
                self.shell.dialog_pick_to(index);
                self.shell.dialog_accept()
            }
        };
        self.status = status_text(&outcome);
    }

    /// Действие из окна инструмента: сначала его слот становится верхним (окно в
    /// фокусе), иначе действие ушло бы верхнему диалогу. Модальный слот выше
    /// не пускает — действие отбрасывается, окно перерисуется из модели.
    pub(crate) fn apply_tool_dialog_action(&mut self, slot_id: u64, action: DialogAction) {
        if self.focus_tool_slot(slot_id) {
            self.apply_dialog_action(action);
        }
    }

    pub(crate) fn focus_tool_slot(&mut self, slot_id: u64) -> bool {
        matches!(self.shell.dialog_focus_slot(slot_id), Outcome::Done)
    }

    pub(crate) fn close_tool_slot(&mut self, slot_id: u64) {
        let outcome = self.shell.dialog_cancel_slot(slot_id);
        self.status = status_text(&outcome);
    }

    /// Наведение на строку выпадающего меню главного окна: выбор ставит модель.
    pub(crate) fn menu_hover_main(&mut self, item: usize) {
        // Всегда передаём наведение в модель: меню открывается с курсором на «Тема»,
        // и проверка «строка уже выбрана» глушила бы открытие подменю по наведению.
        // `menu_select` сам идемпотентен.
        let _ = self.shell.menu_select(item);
    }

    /// Запуск строки выпадающего меню главного окна.
    pub(crate) fn menu_run_main_item(&mut self, item: usize) {
        let _ = self.shell.menu_select(item);
        let outcome = self.shell.menu_run_main();
        self.status = status_text(&outcome);
    }

    /// Тулбар с кнопками-иконками из `gpui-kit` под строкой меню.
    fn toolbar(&self, palette: Palette, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        use tn_core::command::Command;
        const BUTTONS: &[(u8, Command, IconName)] = &[
            (0, Command::Refresh, IconName::RotateCw),
            (0, Command::HistoryBack, IconName::ArrowLeft),
            (0, Command::HistoryForward, IconName::ArrowRight),
            (1, Command::KeySettings, IconName::Settings),
            (1, Command::MarkAll, IconName::Check),
            (1, Command::MassRename, IconName::FileText),
            (1, Command::Attributes, IconName::Info),
            (2, Command::ToggleHidden, IconName::Eye),
            (2, Command::SearchFiles, IconName::Search),
            (2, Command::CompareByContent, IconName::Replace),
            (2, Command::QuickView, IconName::PanelRight),
        ];
        let pane = self.shell.pane(self.shell.active());
        let can_back = pane.history_index() > 0;
        let can_forward = pane.history_index() + 1 < pane.history().len();
        let show_hidden = pane.show_hidden();
        let quick_view = self.shell.quick_view().is_some();

        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(px(toolbar_px(window)))
            .px_2()
            .gap_1()
            .bg(palette.chrome)
            // Верхнюю линию рисует сама полоса заголовка из общей темы: своя
            // линия здесь давала бы две подряд и расходилась бы с другими окнами.
            .border_b_1()
            .border_color(palette.border);

        let mut prev_group: Option<u8> = None;
        for (index, (group, command, icon)) in BUTTONS.iter().enumerate() {
            if let Some(prev) = prev_group
                && prev != *group
            {
                bar = bar.child(div().w(px(1.)).h(px(20.)).mx_1().bg(palette.border));
            }
            prev_group = Some(*group);
            let command = *command;
            let enabled = match command {
                Command::HistoryBack => can_back,
                Command::HistoryForward => can_forward,
                _ => true,
            };
            let toggled = match command {
                Command::ToggleHidden => show_hidden,
                Command::QuickView => quick_view,
                _ => false,
            };
            // Подсказка собирается на каждый кадр из **живой** карты клавиш: переназначение в
            // `Ctrl+Shift+K` меняет текст без перезапуска. Название — `menu::title`, клавиша —
            // `KeyMap::primary_label` через дверь `Shell::shortcut_label`; нет клавиши — нет хвоста.
            let tooltip = menu::tooltip(
                menu::title(command),
                self.shell.shortcut_label(command).as_deref(),
            );
            let mut button = toggle_look(
                icon_button(format!("toolbar-{index}"), icon.clone()),
                toggled,
            )
            .disabled(!enabled)
            .tooltip(tooltip);
            if enabled {
                button = button.on_click(cx.listener(move |this: &mut Self, _, _w, cx| {
                    let outcome = this.shell.dispatch_main(command);
                    this.status = status_text(&outcome);
                    cx.notify();
                }));
            }
            bar = bar.child(button);
        }
        bar
    }

    ///
    /// Разделы идут слева подряд: полоса живёт в заголовке окна, а справа стоят
    /// кнопки окна, поэтому «Справка» больше не прижимается к правому краю.
    fn menu_bar(&self, palette: Palette, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let sections: Vec<(&'static str, &'static str)> = menu::SECTIONS
            .iter()
            .map(|section| (section.id, section.title))
            .collect();
        let open = self.shell.menu().map(|state| state.section);
        // Полоса живёт в заголовке окна: высота и цвет текста — роли заголовка,
        // «Справка» не прижимается вправо (там кнопки окна).
        let text = title_bar_look(&palette, window.is_window_active()).foreground;
        menu_bar(
            &sections,
            open,
            true,
            text,
            palette,
            std::rc::Rc::clone(&self.section_x),
            cx,
            |this, index, click_x, cx| {
                // Якорь меню — то место, где нажали раздел (запасной путь до первого кадра).
                this.menu_anchor = click_x;
                // Повторный клик по открытому разделу закрывает меню — как F10.
                let outcome = if this.shell.menu().map(|state| state.section) == Some(index) {
                    this.shell.menu_close()
                } else {
                    this.shell.menu_open_at(index)
                };
                this.status = status_text(&outcome);
                cx.notify();
            },
            |this, index, cx| {
                if let Some(state) = this.shell.menu()
                    && state.section != index
                {
                    let _ = this.shell.menu_open_at(index);
                    cx.notify();
                }
            },
        )
    }

    fn path_completions(&self, input: &str, cx: &mut Context<Self>) -> Vec<std::path::PathBuf> {
        {
            let mut cache = self.path_comp_cache.borrow_mut();
            if cache.0 == input {
                return cache.1.clone();
            }
            cache.0 = input.to_string();
            cache.1.clear();
        }
        self.path_comp_index.set(None);
        if input.trim().is_empty() {
            return Vec::new();
        }

        // Перечисление каталога может ждать сетевую ФС: начать worker, отрисовать пустые
        // подсказки, а результат применить только к тому тексту, для которого его считали.
        let input = input.to_string();
        cx.spawn(async move |this, cx| {
            let query = input.clone();
            let results = cx
                .background_executor()
                .spawn(async move { Self::scan_path_completions(&query) })
                .await;
            let _ = this.update(cx, |root, cx| {
                let mut cache = root.path_comp_cache.borrow_mut();
                if cache.0 == input {
                    cache.1 = results;
                    drop(cache);
                    root.path_comp_index.set(None);
                    cx.notify();
                }
            });
        })
        .detach();
        Vec::new()
    }

    /// Подсказки пути — каталоги, начинающиеся с набранного имени.
    ///
    /// Сама логика — в модели (`Shell::path_completions`): окно не ходит
    /// в `std::fs` за спиной `tn-fs` (`AGENTS.md` §5.4). Функция лишь остаётся
    /// статической дверью для фонового исполнителя (`path_completions`).
    fn scan_path_completions(input: &str) -> Vec<std::path::PathBuf> {
        tn_shell::path_completions(input, 8)
    }

    fn context_menu_commands(&self, kind: ContextMenuKind) -> Vec<tn_core::command::Command> {
        match kind {
            ContextMenuKind::Row => vec![
                tn_core::command::Command::View,
                tn_core::command::Command::Edit,
                tn_core::command::Command::Copy,
                tn_core::command::Command::Move,
                tn_core::command::Command::Rename,
                tn_core::command::Command::Delete,
                tn_core::command::Command::ClipboardNames,
                tn_core::command::Command::Attributes,
            ],
            // Пустое место панели что делает каталог, а не файл.
            // Новых команд не заводим — все четыре уже есть в карте клавиш и меню-баре.
            ContextMenuKind::PanelEmpty => vec![
                tn_core::command::Command::CreateDir,
                tn_core::command::Command::CreateFile,
                tn_core::command::Command::Paste,
                tn_core::command::Command::Refresh,
            ],
            ContextMenuKind::Tab { side } => {
                let mut list = vec![
                    tn_core::command::Command::NewTab,
                    tn_core::command::Command::LockTab,
                ];
                if self.shell.tabs(side).count() > 1 {
                    list.push(tn_core::command::Command::CloseTab);
                }
                list
            }
        }
    }

    /// Выпадающее меню разделов главного окна: слой в этом же окне, как у `F3`/`F4`.
    /// Высота больше окна — прокрутка. Строки и выбор — из модели; подложка под полосой
    /// разделов закрывает меню кликом мимо.
    fn main_menu_panel(
        &self,
        palette: Palette,
        viewport_width: f32,
        viewport_height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Div> {
        let menu = self.shell.menu()?;
        let lines = self.shell.menu_view();
        let submenu_lines = self.shell.menu_submenu_view();
        let parent_row = self.shell.theme_submenu_parent().and_then(|parent| {
            lines
                .iter()
                .filter(|line| !line.header)
                .position(|line| line.item == Some(parent))
        });
        let longest = lines
            .iter()
            .filter(|line| !line.header)
            .map(|line| {
                line.title.chars().count()
                    + line
                        .key
                        .as_ref()
                        .map(|key| key.chars().count() + 2)
                        .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        let anchor = self
            .section_x
            .borrow()
            .iter()
            .find(|(slot, _)| *slot == menu.section)
            .map(|(_, x)| *x)
            .unwrap_or(self.menu_anchor)
            .min((viewport_width - MENU_MIN_WIDTH).max(0.0));
        let top = f32::from(TITLE_BAR_HEIGHT) - 5.0;
        let max_h = (viewport_height - top - 8.0).max(0.0);
        let row_height = dropdown_row_px(f32::from(window.rem_size()));
        // Подменю садится по реальной высоте строк выше «Тема», а не по их числу:
        // разделитель занимает 5 px, и при сдвиге курсор на пути к подменю задевает
        // соседний пункт, а тот закрывает подменю.
        let parent_offset = parent_row.map(|row| {
            lines
                .iter()
                .filter(|line| !line.header)
                .take(row)
                .map(|line| crate::dropdown::line_height(line, row_height))
                .sum::<f32>()
        });
        let need_scroll = dropdown_height(&lines, row_height) > max_h;
        let menu_el = dropdown(
            lines,
            anchor,
            top,
            palette,
            None,
            cx,
            |this: &mut Self, item, cx| {
                this.menu_hover_main(item);
                cx.notify();
            },
            |this: &mut Self, item, _window, cx| {
                this.menu_run_main_item(item);
                cx.notify();
            },
        );
        let content: gpui_kit::AnyElement = if need_scroll {
            menu_el
                .h(px(max_h))
                .max_h(px(max_h))
                .overflow_y_scrollbar()
                .into_any_element()
        } else {
            menu_el.into_any_element()
        };
        let on_close = |this: &mut Self, cx: &mut Context<Self>| {
            if this.shell.menu().is_some() {
                let outcome = this.shell.menu_close();
                this.status = status_text(&outcome);
            }
            cx.notify();
        };
        if submenu_lines.is_empty() {
            return Some(dropdown_layer(
                0.0,
                f32::from(TITLE_BAR_HEIGHT),
                content,
                cx,
                on_close,
            ));
        }
        // Вложенный список темы: рядом со строкой «Тема», чуть внахлёст на рамку
        // главного списка, чтобы мышь не теряла меню на щели между ними. Ширина
        // главного списка — по самой длинной строке, как рисует `dropdown`.
        let fly_top = top + 3.0 + parent_offset.unwrap_or(0.0);
        let fly_widest = submenu_lines
            .iter()
            .map(|line| line.title.chars().count())
            .max()
            .unwrap_or(0);
        let fly_width = MENU_MIN_WIDTH.max(fly_widest as f32 * 7.0 + 48.0);
        let fly_left = (anchor + MENU_MIN_WIDTH.max(longest as f32 * 7.0 + 48.0) - 2.0)
            .min((viewport_width - fly_width - 4.0).max(0.0));
        let fly_el = dropdown(
            submenu_lines,
            fly_left,
            fly_top,
            palette,
            None,
            cx,
            |this: &mut Self, item, cx| {
                this.menu_hover_main(item);
                cx.notify();
            },
            |this: &mut Self, item, _window, cx| {
                this.menu_run_main_item(item);
                cx.notify();
            },
        );
        let both = div().absolute().inset_0().child(content).child(fly_el);
        Some(dropdown_layer(
            0.0,
            f32::from(TITLE_BAR_HEIGHT),
            both,
            cx,
            on_close,
        ))
    }

    fn context_menu_panel(
        &self,
        palette: Palette,
        viewport_width: f32,
        viewport_height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Div> {
        let menu = self.context_menu?;
        let commands = self.context_menu_commands(menu.kind);
        let lines: Vec<menu::MenuLine> = commands
            .iter()
            .enumerate()
            .map(|(index, &cmd)| {
                let title = match (menu.kind, cmd) {
                    (ContextMenuKind::Tab { side }, tn_core::command::Command::LockTab) => {
                        match self.shell.tabs(side).active_lock() {
                            1 => "Разблокировать вкладку",
                            2 => "Заменить частичную блокировку полной",
                            _ => "Заблокировать вкладку",
                        }
                    }
                    _ => menu::title(cmd),
                }
                .to_string();
                menu::MenuLine {
                    text: title.clone(),
                    title,
                    key: self.shell.shortcut_label(cmd),
                    missing: false,
                    marked: false,
                    selected: index == menu.selected,
                    header: false,
                    selectable: true,
                    item: Some(index),
                }
            })
            .collect();
        let anchor_x = menu.x.min((viewport_width - MENU_MIN_WIDTH).max(0.0));
        // Высота попапа — по его строкам (`dropdown_height` считает разделитель ниже строки),
        // а не прикидкой «строки × высота строки»: прикидка занижала высоту, и низ меню
        // уезжал под нижнюю полосу окна. Строка выпадашки плотнее панельной (`dropdown_row_px`).
        let row_height = crate::dropdown::dropdown_row_px(f32::from(window.rem_size()));
        let height = crate::dropdown::dropdown_height(&lines, row_height);
        let max_height = (viewport_height - 16.0).max(0.0);
        // Место под мышью есть — меню идёт вниз, как в Windows; нет — вверх от щелчка, чтобы
        // сводки и полоса клавиш не резали последний пункт.
        let anchor_y = if menu.y + height <= viewport_height - 8.0 {
            menu.y
        } else if menu.y - height >= 8.0 {
            menu.y - height
        } else {
            (viewport_height - height.min(max_height) - 8.0).max(0.0)
        };
        let menu_el = dropdown(
            lines,
            anchor_x,
            anchor_y,
            palette,
            None,
            cx,
            |this, item, cx| {
                if let Some(cm) = this.context_menu.as_mut()
                    && cm.selected != item
                {
                    cm.selected = item;
                    cx.notify();
                }
            },
            move |this, item, _window, cx| {
                this.context_menu = None;
                if let Some(&cmd) = commands.get(item) {
                    let outcome = this.shell.dispatch_main(cmd);
                    this.status = status_text(&outcome);
                }
                cx.notify();
            },
        );
        // Прокрутка — только когда меню правда не влезает в окно. Раньше `.overflow_y_scrollbar()`
        // стоял всегда, а обёртка прокрутки растягивала попап до низа окна: человек увидел
        // «меню тянутся до низа» на меню из четырёх пунктов.
        let content: gpui_kit::AnyElement = if height > max_height {
            menu_el
                .h(px(max_height))
                .max_h(px(max_height))
                .overflow_y_scrollbar()
                .into_any_element()
        } else {
            menu_el.into_any_element()
        };
        Some(dropdown_layer(0.0, 0.0, content, cx, |this, cx| {
            this.context_menu = None;
            cx.notify();
        }))
    }

    pub(crate) fn dialog_gen(&self) -> u64 {
        let open = self.shell.dialog().is_some();
        if open && !self.dialog_open_seen.get() {
            self.dialog_gen.set(self.dialog_gen.get().wrapping_add(1));
        }
        self.dialog_open_seen.set(open);
        self.dialog_gen.get()
    }

    /// Диалог главного окна: рисуется общим модулем `dialog` из компонентов `gpui-kit` и темы.
    /// Если открыто отдельное окно `F3`/`F4`, диалог рисуется поверх него, а не за его спиной.
    /// `DialogKind::Path` рисуется прямо в шапке активной панели (`pane_header`).
    fn dialog_panel(
        &self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
        // Диалог принадлежит тому окну, которое его открыло. Дочернего окна уже нет —
        // значит, владельца больше нет и карточка возвращается в главное окно.
        let owner_here = match self.shell.dialog_owner() {
            tn_shell::DialogOwner::Main => true,
            tn_shell::DialogOwner::Window(tn_core::winmenu::WindowKind::Viewer) => {
                self.viewer_window.is_none()
            }
            tn_shell::DialogOwner::Window(tn_core::winmenu::WindowKind::Editor) => {
                self.editor_window.is_none()
            }
        };
        if !owner_here {
            if self.shell.dialog().is_none() {
                self.dialog_open_seen.set(false);
            }
            return None;
        }
        let dialog = self.shell.dialog()?;
        if dialog.kind == tn_core::dialog::DialogKind::Path || dialog.is_tool_window() {
            // `Path` рисуется в шапке панели, инструмент — своим окном ОС (шаг 3).
            let _ = self.dialog_gen();
            return None;
        }
        let dialog_gen = self.dialog_gen();
        Some(dialog_layer(
            dialog,
            dialog_gen,
            palette,
            window,
            cx,
            false,
            |this, action, cx| {
                this.apply_dialog_action(action);
                cx.notify();
            },
        ))
    }

    /// Клик по HEX-палитре в окне правки: та же команда, что у протокола.
    pub(crate) fn pick_color(&mut self, index: usize) {
        let outcome = self.shell.editor_pick_color(index);
        self.status = status_text(&outcome);
    }

    /// `Ctrl+Shift+A` в окне просмотра: ANSI-цвета или вырезанные коды.
    pub(crate) fn viewer_toggle_ansi(&mut self) {
        let outcome = self.shell.viewer_toggle_ansi();
        self.status = status_text(&outcome);
    }

    /// `Ctrl+Shift+M` и кнопка «Исходник»: разметка Markdown ↔ исходный текст.
    pub(crate) fn viewer_toggle_raw(&mut self) {
        let outcome = self.shell.viewer_toggle_raw();
        self.status = status_text(&outcome);
    }

    /// `F5` и кнопка «Перечитать» в баннере просмотра.
    pub(crate) fn viewer_reload(&mut self) {
        let outcome = self.shell.viewer_reload();
        self.status = status_text(&outcome);
    }

    /// Строка поиска в окне просмотра: запрос целиком, а не по букве. Модель ищет так же, как протокол
    /// (`viewer_search`): одна дверь — один результат, иначе окно и `search` расходились бы в найденном.
    pub(crate) fn viewer_search(&mut self, query: &str) {
        let outcome = self.shell.viewer_search(query);
        self.status = status_text(&outcome);
    }

    /// `F3`/`Shift+F3` в строке поиска: следующее и предыдущее совпадение.
    /// Бумага окон `F3`/`F4` — по кругу (`Ctrl+Shift+D`, кнопка шапки, `view paper`).
    pub(crate) fn cycle_text_paper(&mut self) {
        let outcome = self.shell.cycle_text_paper();
        self.status = status_text(&outcome);
    }

    /// Режим чтения (`F11`, кнопка шапки, `view reading`).
    pub(crate) fn toggle_reading_mode(&mut self) {
        let outcome = self.shell.toggle_reading_mode();
        self.status = status_text(&outcome);
    }

    /// Поиск в окне правки — той же дверью, что у протокола (`editor search`):
    /// Полоса в окне и команда считают одно и то же (I16).
    pub(crate) fn editor_search(&mut self, query: &str) {
        let outcome = self.shell.editor_search(query);
        self.status = status_text(&outcome);
    }

    /// `F3`/`Shift+F3` из полосы поиска правки: следующее и предыдущее совпадение.
    pub(crate) fn editor_next_match(&mut self, delta: isize) {
        let outcome = self.shell.editor_next_match(delta);
        self.status = status_text(&outcome);
    }

    pub(crate) fn viewer_next_match(&mut self, delta: isize) {
        let outcome = self.shell.viewer_next_match(delta);
        self.status = status_text(&outcome);
    }

    /// Кодировка по кругу: заменяет выпадающий список первой версии —
    /// у нас его нет, а функция остаётся и идёт тем же путём, что протокол.
    pub(crate) fn editor_cycle_encoding(&mut self) {
        let outcome = self.shell.editor_cycle_encoding();
        self.status = status_text(&outcome);
    }

    /// Клик по концам строк: `LF` ↔ `CRLF`, как в статусе окна первой версии.
    pub(crate) fn editor_toggle_line_ending(&mut self) {
        let outcome = self.shell.editor_toggle_line_ending();
        self.status = status_text(&outcome);
    }

    pub(crate) fn editor_toolbar_press(&mut self, id: &str) {
        let outcome = self.shell.editor_toolbar_press(id);
        self.status = status_text(&outcome);
    }

    /// Кегль текста в окнах `F3`/`F4`: шаг считает модель, окно просит. Одна дверь для `Ctrl+=`/`Ctrl+-`,
    /// `Ctrl+колесо` и протокола `zoom_in`: иначе колесо меняло бы кегль только нарисованного, а `state` молчал.
    pub(crate) fn zoom_by(&mut self, delta: isize) {
        let outcome = self.shell.zoom_by(delta);
        self.status = status_text(&outcome);
    }

    /// Перенос длинных строк: `Alt+Z` и кнопка «перенос» в шапке обоих окон.
    pub(crate) fn wrap_toggle(&mut self) {
        let outcome = self.shell.wrap_toggle();
        self.status = status_text(&outcome);
    }

    /// Переключатель «только чтение» в шапке окна правки.
    pub(crate) fn editor_toggle_read_only(&mut self) {
        let outcome = self.shell.editor_toggle_read_only();
        self.status = status_text(&outcome);
    }

    /// Колесо в окне правки: окно едет, каретка стоит — та же модель, что у
    /// протокола `editor scroll`.
    pub(crate) fn editor_scroll(&mut self, rows: isize) {
        let outcome = self.shell.editor_scroll(rows);
        self.status = status_text(&outcome);
    }

    /// Позиция ползунка правки переводится в верх окна в модели.
    pub(crate) fn editor_scroll_fraction(&mut self, fraction: f64) {
        let outcome = self.shell.editor_scroll_fraction(fraction);
        self.status = status_text(&outcome);
    }

    /// Клик по тексту — каретка на строку и колонку, обе с нуля — теперь идёт
    /// дверью `editor_pointer_click`: клик ставит и якорь, иначе мышью не выделить.
    /// Число кликов (один, два, три) решает модель: каретка, слово или строка (`F4-11`).
    pub(crate) fn editor_pointer_click(&mut self, row: usize, col: usize, clicks: usize) {
        let outcome = self.shell.editor_pointer_click(row, col, clicks);
        self.status = status_text(&outcome);
    }

    /// Клик мышью в тексте просмотра (`F3`): та же дверь, что у правки, — каретка, слово
    /// или строка. Окно присылает число кликов и колонку, решение — в модели.
    pub(crate) fn viewer_pointer_click(&mut self, row: usize, col: usize, clicks: usize) {
        let outcome = self.shell.viewer_pointer_click(row, col, clicks);
        self.status = status_text(&outcome);
    }

    /// Протяжка мышью в просмотре: выделение от якоря до точки под курсором.
    pub(crate) fn viewer_pointer_drag(&mut self, row: usize, col: usize) {
        let outcome = self.shell.viewer_pointer_drag(row, col);
        self.status = status_text(&outcome);
    }

    /// Протяжка мышью: каретка за курсором, якорь на месте нажатия.
    pub(crate) fn editor_pointer_drag(&mut self, row: usize, col: usize) {
        let outcome = self.shell.editor_pointer_drag(row, col);
        self.status = status_text(&outcome);
    }

    /// Протяжка мышью вышла за верх или низ окна: Окно сообщает только
    /// край (`-1` вверх, `1` вниз), строку прокручивает и выделение продолжает модель.
    pub(crate) fn viewer_auto_scroll(&mut self, direction: isize) {
        let outcome = self.shell.viewer_auto_scroll(direction);
        self.status = status_text(&outcome);
    }

    /// То же для окна правки.
    pub(crate) fn editor_auto_scroll(&mut self, direction: isize) {
        let outcome = self.shell.editor_auto_scroll(direction);
        self.status = status_text(&outcome);
    }

    /// Кнопка отпущена: протяжка кончилась. Без этого модель считала бы её живой и
    /// прокручивала окно на каждом движении мыши без кнопки.
    pub(crate) fn text_drag_end(&mut self) {
        self.shell.text_drag_end();
    }

    /// Колонка оглавления в просмотре: кнопка в шапке. Флаг — модели, поэтому протокол
    /// (`view outline-column`) и кнопка ставят одно и то же (I16).
    pub(crate) fn viewer_outline_toggle(&mut self) {
        let outcome = self.shell.toggle_outline_column();
        self.status = status_text(&outcome);
    }

    /// Клик по заголовку в колонке оглавления: ведём окно на его строку. Дверь модели
    /// та же, что у `view goto <строка>`; номер строки в колонке уже с единицы.
    pub(crate) fn viewer_goto_line(&mut self, line: usize) {
        let outcome = self.shell.viewer_goto_line(line);
        self.status = status_text(&outcome);
    }

    /// `F5` (`force = false`) и кнопка «Перечитать» в баннере (`force = true`).
    pub(crate) fn editor_reload(&mut self, force: bool) {
        let outcome = if force {
            self.shell.editor_reload_force()
        } else {
            self.shell.editor_reload()
        };
        self.status = status_text(&outcome);
    }

    /// Перезапись после явного подтверждения из баннера об изменении файла снаружи.
    pub(crate) fn editor_overwrite(&mut self) {
        let outcome = self.shell.editor_overwrite();
        self.status = status_text(&outcome);
    }

    /// «Игнорировать» в баннере: метка принята, буфер остаётся наш.
    pub(crate) fn editor_ignore_external_change(&mut self) {
        let outcome = self.shell.editor_ignore_external_change();
        self.status = status_text(&outcome);
    }

    /// Клик по названию раздела меню окна: раскрыть его. Открытый раздел — состояние модели (I16),
    /// поэтому `editor menu open 2` из протокола делает то же, что клик, и проверяется без сборки окна.
    pub(crate) fn window_menu_open(&mut self, kind: tn_core::winmenu::WindowKind, index: usize) {
        let outcome = self.shell.window_menu_open_section(kind, index);
        self.status = status_text(&outcome);
    }

    /// Свернуть раскрывашку меню окна: повторный клик по разделу (то же, что `Esc`/`F10`).
    pub(crate) fn window_menu_close(&mut self, kind: tn_core::winmenu::WindowKind) {
        let outcome = self.shell.window_menu_close(kind);
        self.status = status_text(&outcome);
    }

    /// Мышь наведена на строку раскрывашки: курсор на неё.
    pub(crate) fn window_menu_select(&mut self, kind: tn_core::winmenu::WindowKind, index: usize) {
        let outcome = self.shell.window_menu_select(kind, index);
        self.status = status_text(&outcome);
    }

    /// Клик по строке раскрывашки: пункт открытого раздела, меню сворачивается.
    pub(crate) fn window_menu_run(&mut self, kind: tn_core::winmenu::WindowKind, index: usize) {
        let section = tn_core::winmenu::menus(kind)[self.shell.window_menu_section(kind)].id;
        self.window_menu_choose(kind, section, index);
    }

    /// Пункт меню под заголовком окна правки или просмотра.
    /// Идёт той же дверью, что протокол: пункт `Сохранить` жмёт `f2`, «Сортировать строки» — дверь
    /// `transform sort`. Меню и карта клавиш не разъезжаются: переназначили клавишу — пункт поехал за ней.
    pub(crate) fn window_menu_choose(
        &mut self,
        kind: tn_core::winmenu::WindowKind,
        section: &str,
        index: usize,
    ) {
        let outcome = self.shell.window_menu_choose(kind, section, index);
        self.status = status_text(&outcome);
    }

    /// Фокус диалога сообщает окно `F3`/`F4` перед своей клавишей: один флаг на
    /// оболочку, а фактический фокус у каждого окна свой.
    pub(crate) fn set_dialog_focused(&mut self, focused: bool) {
        self.shell.set_dialog_focused(focused);
    }

    /// Нажатие из другого окна: тот же путь, что у главного окна и протокола.
    pub(crate) fn send_key(&mut self, text: &str) -> String {
        let outcome = self.shell.press_main(text);
        self.status = status_text(&outcome);
        self.status.clone()
    }

    /// Нажатие в конкретном окне: клавиша не уходит в окно под ним.
    pub(crate) fn send_key_in(&mut self, kind: tn_core::winmenu::WindowKind, text: &str) -> String {
        let outcome = self.shell.press_in(kind, text);
        self.status = status_text(&outcome);
        self.status.clone()
    }

    /// Колесо в окне просмотра: строки двигает та же модель, что у протокола.
    pub(crate) fn scroll_viewer(&mut self, rows: isize) {
        let outcome = self.shell.viewer_scroll(rows);
        self.status = status_text(&outcome);
    }

    /// Позиция ползунка просмотра переводится в верх окна в модели.
    pub(crate) fn viewer_scroll_fraction(&mut self, fraction: f64) {
        let outcome = self.shell.viewer_scroll_fraction(fraction);
        self.status = status_text(&outcome);
    }

    /// Отдельное окно сообщает, сколько строк текста помещается: прокрутка
    /// считает по нему, а не по высоте главного окна.
    pub(crate) fn set_viewer_rows(&mut self, rows: usize) {
        self.shell.set_viewer_rows(Some(rows));
    }

    /// Реальная ширина поля просмотра в символах для переноса и таблиц.
    pub(crate) fn set_viewer_cols(&mut self, cols: usize) {
        self.shell
            .set_text_cols(tn_core::winmenu::WindowKind::Viewer, Some(cols));
    }

    /// Высота окна правки — своя, не общая с просмотром (`text_rows[2]`).
    pub(crate) fn set_editor_rows(&mut self, rows: usize) {
        self.shell
            .set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(rows));
    }

    /// Сколько строк сейчас считается видимыми в окне правки.
    pub(crate) fn editor_capacity(&self) -> usize {
        self.shell
            .text_capacity(tn_core::winmenu::WindowKind::Editor)
    }

    /// Крестик окна просмотра закрывает сам просмотр, а не верхний слой главного
    /// окна (меню/диалог), который случайно оказался открыт.
    /// «Остановить» из окна прогресса в F3/F4: та же отмена, что кнопка главного окна.
    pub(crate) fn cancel_job_from_window(&mut self, id: u64, cx: &mut Context<Self>) {
        let outcome = self.shell.cancel_job(id);
        self.status = status_text(&outcome);
        cx.notify();
    }

    pub(crate) fn close_viewer(&mut self) {
        let _ = self.shell.viewer_close();
    }

    /// Крестик окна правки.
    /// Грязный буфер не теряем молча: модель отвечает вопросом «Сохранить изменения?», и вопрос
    /// показывается в главном окне (`dialog_panel`); пока ответа нет, окно правки остаётся. Чистый
    /// буфер закрываем вместе с его диалогом (палитра HEX), чтобы не остался «висяк».
    pub(crate) fn close_editor(&mut self) -> bool {
        let outcome = self.shell.editor_close();
        if matches!(outcome, Outcome::Question(_)) {
            return false;
        }
        if self.shell.dialog().is_some() {
            let _ = self.shell.dialog_cancel();
        }
        self.shell.editor().is_none()
    }

    /// Тема из модели: стартовую тему и подписку на ОС поставил `tn-app`
    /// (`set_theme_watch`), здесь только замечаем смену выбора в меню и
    /// применяем её отложенно (`apply_theme`), как окна: внутри кадра тему
    /// не трогаем.
    fn sync_theme(&mut self, _window: &Window, cx: &mut Context<Self>) {
        let current = self.shell.theme_id().to_string();
        if self.theme_applied.is_none() {
            // Первое касание: стартовую тему уже поставил `tn-app` по тому же
            // выбору модели, а подписку на ОС держит ручка главного окна
            // (`set_main_window_handle`): здесь только запоминаем, что применено.
            self.theme_applied = Some(current);
            return;
        }
        if self.theme_applied.as_deref() == Some(current.as_str()) || self.theme_queued {
            return;
        }
        self.theme_queued = true;
        let root = cx.entity();
        cx.defer(move |cx| apply_theme(&root, cx));
    }

    /// Окна `F3`/`F4` живут ровно столько, сколько открыты слои в модели.
    /// Здесь **ничего не открываем и не закрываем**: `render` не обновляет модель, иначе закрытие окна
    /// из его же `on_window_should_close` снова входит в `NavigatorRoot` и паника «cannot update … while
    /// it is already being updated» неизбежна. Расхождение замечается, эффект ставится одним `defer`.
    fn sync_windows(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sync_theme(window, cx);
        if self.shell.viewer().is_none() {
            self.viewer_window_failed = false;
        }
        if self.shell.editor().is_none() {
            self.editor_window_failed = false;
        }
        let viewer_matches = match (self.shell.viewer().is_some(), self.viewer_window.is_some()) {
            (true, true) | (false, false) => true,
            // Окно уже пытались открыть и платформа отказала: не зацикливаемся.
            (true, false) => self.viewer_window_failed,
            (false, true) => false,
        };
        let editor_matches = match (self.shell.editor().is_some(), self.editor_window.is_some()) {
            (true, true) | (false, false) => true,
            (true, false) => self.editor_window_failed,
            (false, true) => false,
        };
        let desired_tools: Vec<u64> = self
            .shell
            .tool_dialogs()
            .into_iter()
            .map(|(id, _title)| id)
            .collect();
        self.tool_windows_failed
            .retain(|id| desired_tools.contains(id));
        let tools_match = desired_tools.iter().all(|id| {
            self.tool_windows.iter().any(|(open_id, _)| open_id == id)
                || self.tool_windows_failed.contains(id)
        }) && self
            .tool_windows
            .iter()
            .all(|(open_id, _)| desired_tools.contains(open_id));
        if (viewer_matches && editor_matches && tools_match) || self.windows_queued {
            return;
        }
        self.windows_queued = true;
        if std::env::var_os("TN_AUTOKEY").is_some() {
            eprintln!("tn: sync_windows queue apply");
        }
        let parent = crate::windows::ParentWindow::of(window, cx);
        let root = cx.entity();
        cx.defer(move |cx| apply_windows(&root, parent, cx));
    }

    pub fn handle_press(&mut self, keystroke: &Keystroke) -> Option<String> {
        let modifiers = keystroke.modifiers;
        let text_entry = (self.shell.dialog().is_some()
            || self.shell.palette().is_some()
            || self
                .shell
                .keys_screen()
                .is_some_and(|screen| !screen.capturing))
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.platform;
        let text = layered_key_text(
            Press::new(
                &keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
            ),
            modifiers.platform,
            keystroke.key_char.as_deref(),
            text_entry,
        )?;
        if debug_input() {
            eprintln!("tn: клавиша {text}");
        }
        let outcome = self.shell.press_main(&text);
        self.status = status_text(&outcome);
        Some(text)
    }
}

/// Применить тему из модели вне кадра: окно — через ручку главного окна,
/// подписка на ОС пересоздаётся с новым выбором, иначе старая перекрыла бы
/// ручной выбор при следующей смене системной темы.
fn apply_theme(root: &gpui_kit::Entity<NavigatorRoot>, cx: &mut gpui_kit::App) {
    let (id, theme_path, handle) = {
        let this = root.read(cx);
        (
            this.shell.theme_id().to_string(),
            this.shell.theme_path().to_path_buf(),
            this.main_window,
        )
    };
    let preference = gpui_kit_theme::ThemePreference::from_id_or_default(&id);
    let documents = match gpui_kit_theme::ThemeDocuments::load_with_optional_overlay(&theme_path)
        .or_else(|_| gpui_kit_theme::embedded_documents())
    {
        Ok(documents) => documents,
        Err(_) => {
            // Документы кита не читаются: помечаем тему применённой, иначе
            // каждый кадр заново ставил бы отложенную попытку.
            root.update(cx, move |this, cx| {
                this.theme_applied = Some(id.clone());
                this.theme_queued = false;
                cx.notify();
            });
            return;
        }
    };
    let overrides = gpui_kit_theme::Overrides::default();
    let mut new_watch = None;
    if let Some(handle) = handle {
        let watch_documents = documents.clone();
        new_watch = handle
            .update(cx, move |_, window, cx| {
                let _ = gpui_kit_theme::apply(preference, &documents, &overrides, Some(window), cx);
                gpui_kit_theme::watch(preference, watch_documents, overrides, window, cx)
            })
            .ok();
    } else {
        let _ = gpui_kit_theme::apply(preference, &documents, &overrides, None, cx);
    }
    root.update(cx, |this, cx| {
        if new_watch.is_some() {
            this.theme_watch = new_watch;
        }
        this.theme_applied = Some(id);
        this.theme_queued = false;
        cx.notify();
    });
}

/// Открыть/закрыть окна `F3`/`F4` **вне** `NavigatorRoot::update`.
/// Внутри обновления модели нельзя ни открывать окно (`gpui_kit::open_window` сразу рисует его, а
/// рендер читает `NavigatorRoot`), ни закрывать (сторож окна может обновить модель). Поэтому решаем
/// по снимку, делаем окна с `App`, и только потом складываем ручки и флаги обратно в модель.
fn apply_windows(
    root: &gpui_kit::Entity<NavigatorRoot>,
    parent: crate::windows::ParentWindow,
    cx: &mut gpui_kit::App,
) {
    if std::env::var_os("TN_AUTOKEY").is_some() {
        eprintln!("tn: apply_windows enter");
    }

    let (
        viewer_open,
        editor_open,
        mut viewer_window,
        mut editor_window,
        mut viewer_failed,
        mut editor_failed,
        mut tool_windows,
        mut tool_failed,
        desired_tools,
    ) = {
        let this = root.read(cx);
        (
            this.shell.viewer().is_some(),
            this.shell.editor().is_some(),
            this.viewer_window,
            this.editor_window,
            this.viewer_window_failed,
            this.editor_window_failed,
            this.tool_windows.clone(),
            this.tool_windows_failed.clone(),
            this.shell.tool_dialogs(),
        )
    };
    let mut status: Option<String> = None;
    if !viewer_open {
        viewer_failed = false;
        if let Some(handle) = viewer_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    } else if viewer_window.is_none() && !viewer_failed {
        // Окно просмотра открывается с кареткой: человек ждал в `F3` курсор, а не только
        // колесо. Дверь модели `viewer_set_cursor(true)` ставит состояние, а не переключает
        // его (нажатие `F6` могло быть съедено верхним слоем, и человек оставался без
        // курсора, ничего об этом не зная); картинке каретка не положена — дверь ответит
        // отказом, и это не ошибка открытия, поэтому ответ не пишется в строку состояния.
        root.update(cx, |this, cx| {
            let _ = this.shell.viewer_set_cursor(true);
            cx.notify();
        });
        viewer_window = crate::windows::open_viewer(cx, root.clone(), parent);
        eprintln!(
            "tn: apply_windows viewer opened = {:?}",
            viewer_window.is_some()
        );
        if viewer_window.is_none() {
            viewer_failed = true;
            status = Some("окно просмотра не открылось".to_string());
        }
    }
    if !editor_open {
        editor_failed = false;
        if let Some(handle) = editor_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    } else if editor_window.is_none() && !editor_failed {
        editor_window = crate::windows::open_editor(cx, root.clone(), parent);
        if editor_window.is_none() {
            editor_failed = true;
            status = Some("окно правки не открылось".to_string());
        }
    }
    // Окна инструментов: недостающие открыть, лишние (слот уже закрыт) убрать.
    tool_windows.retain(|(id, handle)| {
        if desired_tools.iter().any(|(desired_id, _)| desired_id == id) {
            true
        } else {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            false
        }
    });
    for (id, title) in &desired_tools {
        let have = tool_windows.iter().any(|(open_id, _)| open_id == id);
        if !have && !tool_failed.contains(id) {
            match crate::windows::open_tool(cx, root.clone(), parent, *id, title) {
                Some(handle) => tool_windows.push((*id, handle)),
                None => {
                    tool_failed.push(*id);
                    status = Some("окно инструмента не открылось".to_string());
                }
            }
        }
    }
    root.update(cx, move |this, cx| {
        this.viewer_window = viewer_window;
        this.editor_window = editor_window;
        this.viewer_window_failed = viewer_failed;
        this.editor_window_failed = editor_failed;
        this.tool_windows = tool_windows;
        this.tool_windows_failed = tool_failed;
        if let Some(status) = status {
            this.status = status;
        }
        this.windows_queued = false;
        cx.notify();
    });
}

impl Render for NavigatorRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shell.has_quit() {
            // Команда меню и клавиатуры оставляет запрос в модели. Выполняем его вне render и
            // вне обновления корня: закрытие приложения может закрыть и дочерние окна.
            let root = cx.entity();
            cx.defer(move |cx| {
                let quit = root.update(cx, |this, cx| {
                    if !this.shell.take_quit() {
                        return false;
                    }
                    let reason = crate::input::quit_block_reason(
                        this.shell.dialog().is_some(),
                        this.shell.editor().is_some_and(|editor| editor.is_dirty()),
                        this.shell.open_jobs(),
                    );
                    if let Some(reason) = reason {
                        this.status = format!("выход: {reason}");
                        cx.notify();
                        false
                    } else {
                        true
                    }
                });
                if quit {
                    cx.quit();
                }
            });
        }

        // Первый фокус можно повторить при открытии окна. Когда он уже был получен,
        // кнопка модального слоя не должна терять его на каждом кадре.
        let modal_open = self.shell.dialog().is_some()
            || self.shell.palette().is_some()
            || self.shell.keys_screen().is_some();
        let properties_on_non_date = self.shell.dialog_owner() == tn_shell::DialogOwner::Main
            && self.shell.dialog().is_some_and(|dialog| {
                dialog.kind == tn_core::dialog::DialogKind::Properties
                    && !matches!(
                        dialog.rows().get(dialog.row_cursor()).map(|r| &r.value),
                        Some(tn_core::dialog::RowValue::Date { .. })
                    )
            })
            && window.has_focused_input(cx);
        let dialog_closed = self.modal_was_open && !modal_open;
        self.modal_was_open = modal_open;
        if dialog_closed
            || properties_on_non_date
            || crate::input::should_focus_root(
                self.focus.is_focused(window),
                self.focus_initialized,
                modal_open,
            )
        {
            window.focus(&self.focus, cx);
        }
        self.focus_initialized |= self.focus.is_focused(window);
        // Очередь, чтение каталогов и высоту окна двигает **не** кадр: `render` ничего не меняет в модели
        // (`AGENTS.md` §5.3, I16), иначе одна и та же перерисовка делала бы разное. Тик ставится всегда —
        // ровно один на кадр — но выполняется после кадра, отложенным эффектом; бюджет остаётся, остаток
        // достанется следующему. `notify` — только когда что-то сдвинулось, иначе окно жгло бы процессор в покое.
        let root = cx.entity();
        cx.defer(move |cx| {
            root.update(cx, |this, cx| {
                let tick = this.shell.tick_budgeted(tn_shell::FRAME_BUDGET);
                this.tick_more = tick.more;
                if tick.more || tick.batches > 0 || tick.jobs > 0 {
                    cx.notify();
                }
            });
        });
        if self.tick_more || self.shell.open_jobs() > 0 || self.shell.has_pending_scans() {
            window.request_animation_frame();
        }
        let title = window_title(&self.shell);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let job_progress = job_progress_text(&self.shell);
        let layout = self.shell.layout();
        let filter_row_count = [Side::Left, Side::Right]
            .into_iter()
            .filter(|side| {
                (!layout.hide_inactive || *side == self.shell.active())
                    && !self.shell.pane(*side).tree_mode()
                    && !self.shell.pane(*side).filter().is_empty()
            })
            .count();
        let filter_rows_reserved = if layout.stacked && !layout.hide_inactive {
            filter_row_count
        } else {
            usize::from(filter_row_count > 0)
        };
        let status_line_visible = !(self.shell.dialog().is_some()
            && self.status.starts_with("вопрос:"))
            && (!self.status.is_empty()
                || !self.shell.hint_line().is_empty()
                || job_progress.is_some());
        let reserved_px = filter_rows_reserved as f32 * row_px(window)
            + if status_line_visible {
                row_px(window)
            } else {
                0.0
            };
        // Слои `F3`/`F4` открываются своими окнами — синхронизируем до раскладки,
        // чтобы кадр и окна не расходились.
        self.sync_windows(window, cx);
        // Высота окна — тоже отложенным эффектом и только когда она изменилась:
        // `set_window_rows` двигает прокрутку панелей, а это правка модели.
        let panel_row = panel_row_px(window);
        let estimated_rows = visible_rows(window, reserved_px);
        let measured_pane_rows = self.panel_scroll[0]
            .bounds
            .get()
            .or_else(|| self.panel_scroll[1].bounds.get())
            .filter(|(_, h)| *h > 0.0)
            .map(|(_, h)| ((h / panel_row).floor() as usize).clamp(1, 500));
        let rows_visible = match measured_pane_rows {
            Some(pane) if layout.stacked && !layout.hide_inactive => (pane * 2).clamp(1, 500),
            Some(pane) => pane,
            None => estimated_rows,
        };
        if self.shell.window_rows() != rows_visible {
            let root = cx.entity();
            cx.defer(move |cx| {
                root.update(cx, |this, cx| {
                    this.shell.set_window_rows(rows_visible);
                    cx.notify();
                });
            });
        }
        let viewport = f32::from(window.viewport_size().width);
        // Доля панелей принадлежит модели; место учитывает обе полосы и 6 px разделителя.
        let split_width = (viewport - 6.0 - 2.0 * PANEL_SCROLLBAR_WIDTH).max(0.0);
        let split = layout.split.clamp(0.2, 0.8) as f32;
        let left_width = split_width * split;
        let right_width = split_width - left_width;
        let palette = gpui_kit_theme::active_palette(cx);
        let split_divider = div()
            .w(px(6.))
            .h_full()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .hover(move |this| this.bg(fade(palette.accent, 0.25)))
            .child(div().w(px(1.)).h_full().bg(palette.border))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this: &mut Self, _, _window, cx| {
                    let now = Instant::now();
                    if this
                        .split_last_click
                        .is_some_and(|last| now.duration_since(last).as_millis() <= 450)
                    {
                        this.split_last_click = None;
                        this.split_dragging = false;
                        let outcome = this.shell.set_panel_split(0.5);
                        this.status = status_text(&outcome);
                    } else {
                        this.split_last_click = Some(now);
                        this.split_dragging = true;
                    }
                    cx.notify();
                }),
            );
        let pane_rows = if layout.stacked && !layout.hide_inactive {
            (rows_visible / 2).max(1)
        } else {
            rows_visible
        };
        let panes = if layout.hide_inactive {
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(px(0.))
                .child(self.pane_element(
                    self.shell.active(),
                    pane_rows,
                    viewport,
                    palette,
                    window,
                    cx,
                ))
        } else if layout.stacked {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_h(px(0.))
                        .child(self.pane_element(
                            Side::Left,
                            pane_rows,
                            viewport,
                            palette,
                            window,
                            cx,
                        )),
                )
                .child(div().w_full().h(px(6.)).bg(palette.border))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_h(px(0.))
                        .child(self.pane_element(
                            Side::Right,
                            pane_rows,
                            viewport,
                            palette,
                            window,
                            cx,
                        )),
                )
        } else {
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(px(0.))
                .child(self.pane_element(
                    Side::Left,
                    pane_rows,
                    left_width + PANEL_SCROLLBAR_WIDTH,
                    palette,
                    window,
                    cx,
                ))
                .child(split_divider)
                .child(self.pane_element(
                    Side::Right,
                    pane_rows,
                    right_width + PANEL_SCROLLBAR_WIDTH,
                    palette,
                    window,
                    cx,
                ))
        };
        let panes = panes
            .on_mouse_move(cx.listener(
                move |this: &mut Self, event: &gpui_kit::MouseMoveEvent, _window, cx| {
                    if event.pressed_button != Some(gpui_kit::MouseButton::Left) {
                        this.panel_scroll[0].grab.set(None);
                        this.panel_scroll[1].grab.set(None);
                        this.split_dragging = false;
                        this.col_resizing = None;
                        return;
                    }
                    if let Some((kind, start_x, start_width)) = this.col_resizing {
                        let delta = start_x - f32::from(event.position.x);
                        match kind {
                            ColResizeKind::Size => {
                                this.size_col_width = (start_width + delta).clamp(64.0, 220.0);
                            }
                            ColResizeKind::Date => {
                                this.date_col_width = (start_width + delta).clamp(96.0, 260.0);
                            }
                        }
                        cx.notify();
                    }
                    if this.split_dragging && split_width > 0.0 {
                        let fraction =
                            ((f32::from(event.position.x) - PANEL_SCROLLBAR_WIDTH - 3.0)
                                / split_width)
                                .clamp(0.2, 0.8);
                        let outcome = this.shell.set_panel_split(f64::from(fraction));
                        this.status = status_text(&outcome);
                        cx.notify();
                    }
                    for side in [Side::Left, Side::Right] {
                        let index = if side == Side::Left { 0 } else { 1 };
                        let Some(grab) = this.panel_scroll[index].grab.get() else {
                            continue;
                        };
                        let Some((height, total, visible, first)) =
                            this.panel_geometry(side, pane_rows)
                        else {
                            continue;
                        };
                        let Some(track) =
                            tn_core::textwin::ScrollTrack::new(height, total, visible, first)
                        else {
                            continue;
                        };
                        let Some((top, _)) = this.panel_scroll[index].bounds.get() else {
                            continue;
                        };
                        let y = f64::from(f32::from(event.position.y) - top);
                        if let Some(fraction) = track.fraction(y, grab) {
                            this.shell
                                .panel_scroll_fraction_with_rows(side, fraction, pane_rows);
                            cx.notify();
                        }
                    }
                },
            ))
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|this: &mut Self, _, _window, cx| {
                    this.panel_scroll[0].grab.set(None);
                    this.panel_scroll[1].grab.set(None);
                    this.split_dragging = false;
                    this.col_resizing = None;
                    cx.notify();
                }),
            );
        // Полоса заголовка — первый ребёнок корня: меню панелей переехало в неё
        // слева, а кнопки окна заняли правый край. В корне остаются
        // `toolbar → panes`, как и было.
        let menu = self.menu_bar(palette, window, cx);
        // В кастомной полосе — короткое имя с версией; путь активной панели остаётся
        // только в OS-заголовке окна (`window_title`): два заголовка не дублируют друг друга.
        let titlebar = title_bar(
            palette,
            window,
            format!("TN {}", env!("CARGO_PKG_VERSION")),
            Some(menu.into_any_element()),
        );
        let toolbar = self.toolbar(palette, window, cx);
        // Нижняя полоса клавиш — штатные flex-кнопки `gpui-kit` одинаковой доли
        // ширины на всю строку с центрированной подписью и тонкими разделителями.
        let bottom_items = self.shell.bottom_bar();
        let mut bottom_cells: Vec<gpui_kit::AnyElement> =
            Vec::with_capacity(bottom_items.len() * 2);
        for (index, (hint, command)) in bottom_items
            .into_iter()
            .zip(menu::bottom_bar_commands().iter().copied())
            .enumerate()
        {
            if index > 0 {
                bottom_cells.push(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .flex_none()
                        .bg(palette.border)
                        .into_any_element(),
                );
            }
            bottom_cells.push(
                bar_flex_button(format!("fbar-{index}"), hint)
                    .text_color(palette.text)
                    .on_click(cx.listener(move |this: &mut Self, _, _w, cx| {
                        let outcome = this.shell.dispatch_main(command);
                        this.status = status_text(&outcome);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        // Строка состояния = итог последнего действия + сводка сессии (отметки,
        // отмена, счёт) + прогресс задачи, если он есть.
        let mut status = self.status.clone();
        let hint = self.shell.hint_line();
        if !hint.is_empty() {
            if !status.is_empty() {
                status.push_str("  ·  ");
            }
            status.push_str(&hint);
        }
        if let Some(progress) = job_progress {
            if !status.is_empty() {
                status.push_str("  ·  ");
            }
            status.push_str(&progress);
        }
        // Вопрос уже задан модальной карточкой: дублировать его строкой «вопрос: …» внизу
        // значит показывать один вопрос дважды и разными словами.
        if self.shell.dialog().is_some() && status.starts_with("вопрос:") {
            status.clear();
        }
        let status_error = status.starts_with("ошибка:");
        // Сводка панелей — как в TC: под каждой панелью её собственный счёт. Половинки сводки повторяют
        // геометрию самих панелей (ширина панели со скроллбаром, шестипиксельная зона разделителя между
        // ними), а текст счёта стоит по центру своей половины — иначе «прибитая» к разделителю строка
        // читалась не под своей панелью. Ветка помечается словом «ветка», иначе непонятно, почему в каталоге
        // видны файлы из вложенных папок.
        let summary_label = |side: Side| {
            div()
                .flex()
                .justify_center()
                .w_full()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(summary_text(&self.shell, side))
        };
        let summaries = if layout.hide_inactive {
            div()
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .px_2()
                .py_1()
                .text_color(palette.text_muted)
                .child(summary_label(self.shell.active()))
        } else if layout.stacked {
            div()
                .flex()
                .flex_col()
                .w_full()
                .px_2()
                .py_1()
                .text_color(palette.text_muted)
                .child(summary_label(Side::Left))
                .child(summary_label(Side::Right))
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .py_1()
                .text_color(palette.text_muted)
                .child(
                    div()
                        .flex_none()
                        .w(px(left_width + PANEL_SCROLLBAR_WIDTH))
                        .min_w(px(0.))
                        .overflow_hidden()
                        .px_2()
                        .child(summary_label(Side::Left)),
                )
                // Та же шестипиксельная зона, что у `split_divider` панелей: черта сводки
                // встаёт ровно под черту между панелями, а не левее неё.
                .child(
                    div()
                        .w(px(6.))
                        .flex()
                        .justify_center()
                        .child(div().w(px(1.)).h(px(14.)).bg(palette.border)),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(right_width + PANEL_SCROLLBAR_WIDTH))
                        .min_w(px(0.))
                        .overflow_hidden()
                        .px_2()
                        .child(summary_label(Side::Right)),
                )
        };
        let viewport_height = f32::from(window.viewport_size().height);
        let higher_layer_open = self.shell.menu().is_some()
            || self.shell.palette().is_some()
            || self.shell.keys_screen().is_some()
            || self.shell.dialog().is_some();
        if self.context_menu.is_some() && higher_layer_open {
            let root = cx.entity();
            cx.defer(move |cx| {
                root.update(cx, |this, cx| {
                    this.context_menu = None;
                    cx.notify();
                });
            });
        }
        let path_completions_open = self
            .shell
            .dialog()
            .filter(|dialog| dialog.kind == tn_core::dialog::DialogKind::Path)
            .and_then(|dialog| {
                let (left, top, width) = self.path_input_bounds.get()?;
                let completions = self.path_completions(&dialog.text, cx);
                if completions.is_empty() {
                    return None;
                }
                let selected_comp = self.path_comp_index.get();
                let radius_surface = cx.theme().radius_lg;
                let hover_bg = hover_background(&palette);
                let side_id = self.shell.active().id();
                Some(
                    div()
                        .id(format!("path-completions-{side_id}"))
                        .absolute()
                        .top(px(top))
                        .left(px(left))
                        .w(px(width.max(200.0)))
                        .flex()
                        .flex_col()
                        .py_1()
                        .rounded(radius_surface)
                        .bg(palette.panel)
                        .border_1()
                        .border_color(palette.border)
                        .occlude()
                        .children(completions.into_iter().enumerate().map(|(index, entry)| {
                            let display = entry.display().to_string();
                            let fill = format!("{display}{}", std::path::MAIN_SEPARATOR);
                            let caret = fill.len();
                            let active = selected_comp == Some(index);
                            div()
                                .id(format!("path-comp-{side_id}-{index}"))
                                .flex()
                                .items_center()
                                .h(ROW_HEIGHT)
                                .px_2()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(if active { palette.accent } else { palette.text })
                                .when(active, |this| this.bg(soft_accent_background(&palette)))
                                .when(!active, |this| this.hover(move |this| this.bg(hover_bg)))
                                .on_click(cx.listener(
                                    move |this: &mut NavigatorRoot, _, _w, cx| {
                                        this.apply_dialog_action(DialogAction::InputChanged {
                                            target: DialogInputTarget::Text,
                                            text: fill.clone(),
                                            caret,
                                            selection: None,
                                        });
                                        cx.notify();
                                        cx.stop_propagation();
                                    },
                                ))
                                .child(display)
                        })),
                )
            });
        let main_menu = self.main_menu_panel(palette, viewport, viewport_height, window, cx);
        let context_open = self.context_menu_panel(palette, viewport, viewport_height, window, cx);
        let palette_open = palette_layer(
            &self.shell,
            palette,
            window,
            cx,
            |this, cx| {
                this.send_key("escape");
                cx.notify();
            },
            |this, command, cx| {
                this.send_key("escape");
                let outcome = this.shell.dispatch_main(command);
                this.status = status_text(&outcome);
                cx.notify();
            },
        );
        let keys_open = keys_layer(
            &self.shell,
            palette,
            window,
            cx,
            |this, cx| {
                let outcome = this.shell.keys_close();
                this.status = status_text(&outcome);
                cx.notify();
            },
            |this, delta, cx| {
                let _ = this.shell.keys_move(delta);
                cx.notify();
            },
        );
        let dialog_open = self.dialog_panel(palette, window, cx);
        // Прогресс рисуется всегда, когда задача идёт: под модальным вопросом
        // (порядок слоёв ниже — диалог поверх) и под окнами F3/F4 в главном окне
        // он просто перекрыт физически, а свои слои те окна рисуют сами.
        let progress_open = self
            .shell
            .current_job()
            .filter(|job| job.shows_progress())
            .map(|job| {
                progress_layer(&job, palette, window, cx, |this, id, cx| {
                    let outcome = this.shell.cancel_job(id);
                    this.status = status_text(&outcome);
                    cx.notify();
                })
            });

        // Рамку окна рисует ОС: `window_border` pinned в DWM теме
        // (`DWMWA_BORDER_COLOR`), один пиксель по реальному контуру, включая дуги.
        // Своя рамка здесь была бы второй поверх системной и обрывалась бы на
        // скруглениях. Радиусы остаются: ими клиентская область срезается под ту же дугу,
        // а у развёрнутого окна они нулевые сами (`window_corner_radii` смотрит tiling).
        let radii = gpui_kit::component::window_corner_radii(window, cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .text_color(palette.text)
            // Кегль — токен семейной темы: окно не держит своего размера и не спорит с `rem`.
            .text_body()
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    this.shell
                        .set_dialog_focused(!this.focus.is_focused(window));
                    if let Some(menu) = this.context_menu {
                        let key = event.keystroke.key.to_lowercase();
                        match key.as_str() {
                            "escape" => {
                                this.context_menu = None;
                                cx.notify();
                                return;
                            }
                            "up" | "arrowup" | "down" | "arrowdown" => {
                                let count = this.context_menu_commands(menu.kind).len();
                                if count > 0 {
                                    let next = if matches!(key.as_str(), "up" | "arrowup") {
                                        menu.selected.saturating_sub(1)
                                    } else {
                                        (menu.selected + 1).min(count - 1)
                                    };
                                    this.context_menu = Some(ContextMenu {
                                        selected: next,
                                        ..menu
                                    });
                                }
                                cx.notify();
                                return;
                            }
                            "enter" => {
                                let commands = this.context_menu_commands(menu.kind);
                                this.context_menu = None;
                                if let Some(command) = commands.get(menu.selected).copied() {
                                    let outcome = this.shell.dispatch_main(command);
                                    this.status = status_text(&outcome);
                                }
                                cx.notify();
                                return;
                            }
                            _ => {
                                // Не выпускаем клавиши из локального меню в файловую панель.
                                cx.stop_propagation();
                                return;
                            }
                        }
                    }
                    // Настоящий GPUI Kit Input уже сам обработает набор, каретку, выделение и
                    // Backspace/Delete. Не пропускаем эти нажатия ещё раз в модель поверх поля.
                    if window.has_focused_input(cx) {
                        let key = event.keystroke.key.trim().to_ascii_lowercase();
                        let modifiers = event.keystroke.modifiers;
                        let dialog = this.shell.dialog();
                        let main_dialog = this.shell.dialog_owner() == tn_shell::DialogOwner::Main;
                        let model_navigation = main_dialog
                            && dialog.is_some_and(|dialog| {
                                (dialog.kind
                                    == tn_core::dialog::DialogKind::Name(
                                        tn_core::dialog::NameAction::Rename,
                                    )
                                    && key == "f6"
                                    && modifiers.shift)
                                    || (dialog.kind == tn_core::dialog::DialogKind::Properties
                                        && matches!(
                                            key.as_str(),
                                            "up" | "arrowup" | "down" | "arrowdown"
                                        ))
                            });
                        if key == "escape" || model_navigation {
                            this.handle_press(&event.keystroke);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        return;
                    }
                    // `Tab` уже разобран перехватом (`new`): здесь он был бы вторым
                    // переключением панели — «нажал, и ничего не произошло».
                    let modifiers = event.keystroke.modifiers;
                    if crate::input::is_pane_switch(
                        &event.keystroke.key,
                        modifiers.control,
                        modifiers.alt,
                        modifiers.shift,
                        modifiers.platform,
                    ) {
                        return;
                    }
                    if this.handle_press(&event.keystroke).is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(titlebar)
            .child(toolbar)
            .child(panes)
            .child(summaries)
            // Строка состояния фиксированной высоты: показывается только когда есть статус,
            // подсказка или прогресс задачи, иначе освобождает строку под файлы.
            .children((!status.is_empty()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .h(ROW_HEIGHT)
                    .px_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(if status_error {
                        palette.danger
                    } else {
                        palette.text_muted
                    })
                    .child(status)
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .py_0p5()
                    .bg(palette.chrome)
                    .border_t_1()
                    .border_color(palette.border)
                    // Нижняя полоса касается углов окна: без своих радиусов её фон
                    // закрывает дугу рамки корня.
                    .rounded_bl(radii.bottom_left)
                    .rounded_br(radii.bottom_right)
                    .text_color(palette.folder)
                    .children(bottom_cells),
            )
            // Просмотр лежит под меню и диалогами: `Esc` сначала закрывает
            // верхний слой, и это порядок модели, а не рисования.
            .children(path_completions_open)
            .children(main_menu)
            .children(context_open)
            .children(palette_open)
            .children(keys_open)
            .children(progress_open)
            .children(dialog_open)
    }
}

fn summary_text(shell: &tn_shell::Shell, side: Side) -> String {
    let summary = shell.pane_summary(side);
    if shell.branch(side) {
        format!("ветка: {summary}")
    } else {
        summary
    }
}

/// Подпись сводки в шапке панели. Те же слова, что в нижней полосе и в `state`
/// (`Pane::summary`), а не третья формулировка на то же число (аудит, проход 3);
/// своего у шапки остаётся только то, чего нет в нижней полосе, — фильтр, — и
/// свободное место тома здесь не повторяется.
fn header_summary(shell: &tn_shell::Shell, side: Side) -> String {
    let pane = shell.pane(side);
    let mut parts = Vec::new();
    if shell.branch(side) {
        parts.push("ветка".to_string());
    }
    if pane.marked_only() {
        parts.push("только отмеченные".to_string());
    }
    if !pane.filter().is_empty() {
        parts.push(format!("фильтр: {}", pane.filter()));
    }
    parts.join(" · ")
}

/// `#RRGGBB` в цвет: короткие записи (`#RGB`) достраиваются, альфа — непрозрачная.
pub(crate) fn hex_color(hex: &str) -> Option<Hsla> {
    let digits = hex.trim_start_matches('#');
    let value = u32::from_str_radix(digits, 16).ok()?;
    let argb = if digits.len() <= 6 {
        (value << 8) | 0xFF
    } else {
        value
    };
    Some(Hsla::from(gpui_kit::rgba(argb)))
}

#[cfg(test)]
mod tests;

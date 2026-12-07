//! Меню — **один компонент на весь проект**: и меню панелей (`gui/mod.rs`), и меню окон `F3`/`F4`
//! (`windows/`) рисуют полосу разделов через [`menu_bar`] и выпадающий список через [`dropdown`].
//! Строки — `tn_core::menu::MenuLine` (подпись, клавиша, `✗`, выбор), разделы — `(id, title)`, где
//! `RIGHT_SECTIONS` («Справка») прижаты к правому краю. Сетка одна: полоса `MENU_BAR_HEIGHT`, строка
//! `ROW_HEIGHT`, `✗` в своей колонке, клавиша справа.
//!
//! У главного окна разделы живут в полосе заголовка (`titlebar.rs`): высота — `TITLE_BAR_HEIGHT`,
//! разделы идут подряд слева, потому что справа стоят кнопки окна. У окон `F3`/`F4` — та же полоса
//! заголовка: меню внутри неё, высота `TITLE_BAR_HEIGHT`, разделы слева.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Hsla, IntoElement, MouseButton, Rems, Window, div, px, rems};
use gpui_kit_theme::roles::RowLook;
use gpui_kit_theme::{
    RADIUS_SURFACE, ROW_HEIGHT, TITLE_BAR_HEIGHT, TextToken as _,
};

use tn_core::menu::{self, MenuLine};

use crate::gui::{MENU_MIN_WIDTH, Palette, fade};

/// Высота строки выпадающего меню: плотнее панельной сетки — пункты стоят ближе
/// друг к другу, как в нативных меню (28 px при rem 16).
const DROPDOWN_ROW: Rems = rems(1.75);

/// Высота строки выпадашки в пикселях при базовой сетке `rem_base`.
pub(crate) fn dropdown_row_px(rem_base: f32) -> f32 {
    DROPDOWN_ROW_REMS * rem_base
}

const DROPDOWN_ROW_REMS: f32 = 1.75;

/// Полоса разделов меню: разделы идут слева подряд, а `RIGHT_SECTIONS` («Справка») прижаты к
/// правому краю, как в TC — между ними распорка на всю оставшуюся ширину. `open` — индекс
/// раскрытого раздела (`None`, если меню свёрнуто). Отрисовка измеряет `x`-координату каждого
/// раздела в `section_x`: по ней выпадающий список встаёт ровно под своим названием.
///
/// `in_title_bar` — полоса живёт в заголовке окна: высота `TITLE_BAR_HEIGHT`, фон и
/// рамку рисует заголовок, разделы идут слева без распорки (справа кнопки окна). Так у главного
/// окна и у `F3`/`F4`; иначе — своя полоса `ROW_HEIGHT` с «Справкой» справа (оставлено для
/// одиночной полосы вне заголовка).
pub(crate) fn menu_bar<V: 'static>(
    sections: &[(&'static str, &'static str)],
    open: Option<usize>,
    in_title_bar: bool,
    text: Hsla,
    palette: Palette,
    section_x: Rc<RefCell<Vec<(usize, f32)>>>,
    cx: &mut Context<V>,
    on_click: impl Fn(&mut V, usize, f32, &mut Context<V>) + 'static,
    on_hover: impl Fn(&mut V, usize, &mut Context<V>) + 'static,
) -> gpui_kit::Div {
    let on_click = Rc::new(on_click);
    let on_hover = Rc::new(on_hover);
    let tab = |index: usize, title: &'static str, cx: &mut Context<V>| -> gpui_kit::AnyElement {
        let active = open == Some(index);
        let click = Rc::clone(&on_click);
        let hover = Rc::clone(&on_hover);
        div()
            .id(format!("menu-section-{index}"))
            .flex()
            .items_center()
            .px_1p5()
            .py_0p5()
            .text_color(if active { palette.accent } else { text })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this: &mut V, event: &gpui_kit::MouseDownEvent, window, cx| {
                    // Полоса меню живёт внутри `TitleBar`: компонент не должен
                    // принять нажатие за начало перетаскивания окна.
                    window.prevent_default();
                    click(this, index, f32::from(event.position.x).max(0.0), cx);
                }),
            )
            // Открытое меню ходит за мышью по полосе разделов, как в TC:
            // навёл на соседний раздел при раскрытом меню — открылся он.
            .on_hover(cx.listener(move |this: &mut V, hovered: &bool, _w, cx| {
                if *hovered {
                    hover(this, index, cx);
                }
            }))
            .child(title)
            .into_any_element()
    };
    let mut children: Vec<gpui_kit::AnyElement> = Vec::new();
    // Порядок детей и порядок их границ совпадают: по этой карте отрисовка
    // скажет, где стоит каждый раздел (`None` — распорка).
    let mut order: Vec<Option<usize>> = Vec::new();
    if in_title_bar {
        for (index, (_id, title)) in sections.iter().enumerate() {
            children.push(tab(index, title, cx));
            order.push(Some(index));
        }
    } else {
        for (index, (id, title)) in sections.iter().enumerate() {
            if !menu::RIGHT_SECTIONS.contains(id) {
                children.push(tab(index, title, cx));
                order.push(Some(index));
            }
        }
        // Распорка: она и держит «Справку» у правого края.
        children.push(div().flex_1().into_any_element());
        order.push(None);
        for (index, (id, title)) in sections.iter().enumerate() {
            if menu::RIGHT_SECTIONS.contains(id) {
                children.push(tab(index, title, cx));
                order.push(Some(index));
            }
        }
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .px_1()
        .text_body()
        .when(!in_title_bar, |this| {
            this.h(ROW_HEIGHT)
                .bg(palette.chrome)
                .border_b_1()
                .border_color(palette.border)
        })
        .when(in_title_bar, |this| this.h(TITLE_BAR_HEIGHT).gap_1p5())
        // Границы разделов знает только отрисовка; из них берётся якорь меню.
        .on_children_prepainted(move |bounds, _window, _cx| {
            let mut xs = section_x.borrow_mut();
            xs.clear();
            for (slot, bounds) in order.iter().zip(bounds.iter()) {
                if let Some(index) = slot {
                    xs.push((*index, f32::from(bounds.origin.x)));
                }
            }
        })
        .children(children)
}

type CloseCallback<V> = Rc<dyn Fn(&mut V, &mut Context<V>)>;

/// Подложка раскрытого меню перехватывает указатель выше и ниже полосы разделов. Клик снаружи
/// закрывает меню и не передаёт нажатие списку или шапке окна; сама полоса разделов остаётся доступна.
pub(crate) fn dropdown_layer<V: 'static>(
    bar_top: f32,
    bar_height: f32,
    // Не `Div`: слой принимает и обёрнутое — например `Scrollable<Div>` из
    // `.overflow_y_scrollbar()`. Иначе меню со прокруткой не собрать.
    content: impl IntoElement,
    cx: &mut Context<V>,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> gpui_kit::Div {
    let on_close: CloseCallback<V> = Rc::new(on_close);
    let backdrop = |id: &'static str, cx: &mut Context<V>| {
        let on_close = Rc::clone(&on_close);
        let on_close_right = Rc::clone(&on_close);
        div()
            .id(id)
            .absolute()
            .left(px(0.))
            .right(px(0.))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this: &mut V, _: &gpui_kit::MouseDownEvent, _window, cx| {
                    on_close(this, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this: &mut V, _: &gpui_kit::MouseDownEvent, _window, cx| {
                    on_close_right(this, cx);
                    cx.stop_propagation();
                }),
            )
            // В текстовых окнах колесо слушает корень; подложка не должна листать файл.
            .on_scroll(cx.listener(|_this: &mut V, _: &gpui_kit::ScrollEvent, _window, cx| {
                cx.stop_propagation();
            }))
    };
    div()
        .absolute()
        .inset_0()
        .when(bar_top > 0.0, |this| {
            this.child(backdrop("menu-backdrop-top", cx).top(px(0.)).h(px(bar_top)))
        })
        .child(
            backdrop("menu-backdrop", cx)
                .top(px(bar_top + bar_height))
                .bottom(px(0.)),
        )
        .child(content)
}

/// Выпадающее меню из строк `lines`: левый край на `anchor` пикселей от края окна, верх на `top`,
/// ширина не уже `MENU_MIN_WIDTH` (дальше — по самой длинной строке). `on_hover` — мышь наведена на
/// выбираемую строку `item` (вызывающий ставит на неё курсор), `on_run` — клик по строке.
/// Строки без номера (`✗`, разделители, подписи-состояния) не реагируют на мышь.
pub(crate) fn dropdown_height(lines: &[MenuLine], row_height: f32) -> f32 {
    let mut height = 6.0; // p_0p5() сверху/снизу + нижняя рамка
    for line in lines.iter().filter(|line| !line.header) {
        height += line_height(line, row_height);
    }
    height
}

/// Высота одной строки выпадашки: разделитель — тонкая линия, остальные — строка сетки.
pub(crate) fn line_height(line: &MenuLine, row_height: f32) -> f32 {
    if line.title.is_empty() && line.key.is_none() && !line.missing {
        5.0
    } else {
        row_height
    }
}

pub(crate) fn dropdown<V: 'static>(
    lines: Vec<MenuLine>,
    anchor: f32,
    top: f32,
    palette: Palette,
    width: Option<f32>,
    cx: &mut Context<V>,
    on_hover: impl Fn(&mut V, usize, &mut Context<V>) + 'static,
    on_run: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> gpui_kit::Div {
    let on_hover = Rc::new(on_hover);
    let on_run = Rc::new(on_run);
    let has_missing = lines.iter().any(|line| !line.header && line.missing);
    let has_marked = lines.iter().any(|line| !line.header && line.marked);
    let mut menu_div = div()
        .absolute()
        .top(px(top))
        .left(px(anchor))
        // Высота и ширина — по содержимому. Раньше здесь стояли `h_full()` и `min_w(полокна)`: меню из
        // пяти пунктов рисовалось панелью во всё окно и читалось как «сломанная вёрстка» (007b).
        // Явная ширина — только у окна попапа; слоем в окне ширина остаётся по содержимому.
        .text_body()
        .p_0p5()
        .flex()
        .flex_col()
        .rounded_b(px(RADIUS_SURFACE))
        .bg(palette.panel)
        // Разделители и недоступные пункты тоже перекрывают список под меню.
        .occlude()
        .border_l_1()
        .border_r_1()
        .border_b_1()
        .border_color(palette.border)
        .children(
            lines
                .into_iter()
                .filter(|line| !line.header)
                .enumerate()
                .map(move |(row_index, menu_line)| {
                    // Разделитель — линия, а не строка из дефисов: так он и выглядит разделителем,
                    // и не спорит за ширину с названиями.
                    if menu_line.title.is_empty() && menu_line.key.is_none() && !menu_line.missing {
                        return div()
                            .my_0p5()
                            .mx_1()
                            .h(px(1.))
                            .bg(palette.border)
                            .into_any_element();
                    }
                    let look = RowLook {
                        cursor: menu_line.selected,
                        active: true,
                        ..Default::default()
                    };
                    let row_fg = look.foreground(&palette);
                    let text_color = if menu_line.missing {
                        palette.text_muted
                    } else {
                        row_fg
                    };
                    let key_color = row_fg;
                    // Уникальный `id` у каждой строки по её месту в списке: у нескольких `✗`
                    // `item == None`, и общий суффикс сталкивал бы их между собой и с нулевым пунктом.
                    let mut row = div()
                        .id(format!("menu-row-{row_index}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px_1()
                        // Высота строки — своя плотная сетка выпадашки (`DROPDOWN_ROW`):
                        // пункты стоят ближе друг к другу, чем строки панелей.
                        .h(DROPDOWN_ROW)
                        .w_full()
                        .text_color(text_color)
                        // Крестик в своей колонке, только если в меню есть заглушки.
                        .children((has_missing || has_marked).then(|| {
                            div()
                                .w(px(14.))
                                .flex_shrink_0()
                                .text_color(if menu_line.marked && !menu_line.missing {
                                    palette.accent
                                } else {
                                    fade(palette.mark, 0.9)
                                })
                                .child(
                                    if menu_line.missing {
                                        "✗"
                                    } else if menu_line.marked {
                                        "✓"
                                    } else {
                                        ""
                                    },
                                )
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(menu_line.title.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_color(key_color)
                                .child(menu_line.key.clone().unwrap_or_default()),
                        );
                    if menu_line.selected {
                        row = row.bg(look.background(&palette));
                    }
                    // Мышь как в TC: наведение ставит выбор на пункт, клик запускает. `✗` ничего не делают.
                    let Some(item) = menu_line.item else {
                        return row.into_any_element();
                    };
                    let hover = Rc::clone(&on_hover);
                    let run = Rc::clone(&on_run);
                    row.on_hover(cx.listener(
                        move |this: &mut V, hovered: &bool, _window, cx| {
                            if *hovered {
                                hover(this, item, cx);
                            }
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            move |this: &mut V, _: &gpui_kit::MouseDownEvent, window, cx| {
                                run(this, item, window, cx);
                            },
                        ),
                    )
                    .into_any_element()
                }),
        );
    match width {
        Some(w) => menu_div = menu_div.w(px(w)),
        None => menu_div = menu_div.min_w(px(MENU_MIN_WIDTH)),
    }
    menu_div
}

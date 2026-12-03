//! Меню — **один компонент на весь проект**: и меню панелей (`gui.rs`), и меню окон `F3`/`F4`
//! (`windows.rs`) рисуют полосу разделов через [`menu_bar`] и выпадающий список через [`dropdown`].
//! Строки — `tn_core::menu::MenuLine` (подпись, клавиша, `✗`, выбор), разделы — `(id, title)`, где
//! `RIGHT_SECTIONS` («Справка») прижаты к правому краю. Сетка одна: полоса `MENU_BAR_HEIGHT`, строка
//! `ROW_HEIGHT`, `✗` в своей колонке, клавиша справа.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{Context, IntoElement, MouseButton, Window, div, px};

use tn_core::menu::{self, MenuLine};

use crate::gui::{FONT_SIZE, MENU_BAR_HEIGHT, MENU_MIN_WIDTH, Palette, ROW_HEIGHT, SOFT_ACCENT_FILL, fade};

/// Полоса разделов меню: разделы идут слева подряд, а `RIGHT_SECTIONS` («Справка») прижаты к
/// правому краю, как в TC — между ними распорка на всю оставшуюся ширину. `open` — индекс
/// раскрытого раздела (`None`, если меню свёрнуто). Отрисовка измеряет `x`-координату каждого
/// раздела в `section_x`: по ней выпадающий список встаёт ровно под своим названием.
pub(crate) fn menu_bar<V: 'static>(
    sections: &[(&'static str, &'static str)],
    open: Option<usize>,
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
            .px_1()
            .text_color(if active { palette.folder } else { palette.text })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this: &mut V, event: &gpui_kit::MouseDownEvent, _w, cx| {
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
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .px_2()
        .h(px(MENU_BAR_HEIGHT))
        .text_size(px(FONT_SIZE))
        .bg(palette.content)
        .border_b_1()
        .border_color(palette.border)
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

/// Подложка раскрытого меню перехватывает указатель ниже полосы разделов. Клик снаружи
/// закрывает меню и не передаёт нажатие списку; сама полоса разделов остаётся доступна.
pub(crate) fn dropdown_layer<V: 'static>(
    top: f32,
    content: impl IntoElement,
    cx: &mut Context<V>,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> gpui_kit::Div {
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .id("menu-backdrop")
                .absolute()
                .inset_0()
                .top(px(top))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this: &mut V, _: &gpui_kit::MouseDownEvent, _window, cx| {
                        on_close(this, cx);
                        cx.stop_propagation();
                    }),
                )
                // В текстовых окнах колесо слушает корень; подложка не должна листать файл.
                .on_scroll(cx.listener(|_this: &mut V, _: &gpui_kit::ScrollEvent, _window, cx| {
                    cx.stop_propagation();
                })),
        )
        .child(content)
}

/// Выпадающее меню из строк `lines`: левый край на `anchor` пикселей от края окна, верх на `top`,
/// ширина не уже `MENU_MIN_WIDTH` (дальше — по самой длинной строке). `on_hover` — мышь наведена на
/// выбираемую строку `item` (вызывающий ставит на неё курсор), `on_run` — клик по строке.
/// Строки без номера (`✗`, разделители, подписи-состояния) не реагируют на мышь.
pub(crate) fn dropdown<V: 'static>(
    lines: Vec<MenuLine>,
    anchor: f32,
    top: f32,
    palette: Palette,
    cx: &mut Context<V>,
    on_hover: impl Fn(&mut V, usize, &mut Context<V>) + 'static,
    on_run: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
) -> gpui_kit::Div {
    let on_hover = Rc::new(on_hover);
    let on_run = Rc::new(on_run);
    div()
        .absolute()
        .top(px(top))
        .left(px(anchor))
        // Высота и ширина — по содержимому. Раньше здесь стояли `h_full()` и `min_w(полокна)`: меню из
        // пяти пунктов рисовалось панелью во всё окно и читалось как «сломанная вёрстка» (007b).
        .min_w(px(MENU_MIN_WIDTH))
        .text_size(px(FONT_SIZE))
        .py_1()
        .flex()
        .flex_col()
        .bg(palette.panel)
        // Разделители и недоступные пункты тоже перекрывают список под меню.
        .occlude()
        .border_t_1()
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
                            .my_1()
                            .mx_2()
                            .h(px(1.))
                            .bg(palette.border)
                            .into_any_element();
                    }
                    let text_color = if menu_line.missing {
                        // Пункт без функции: приглушённый, но читаемый — это карта плана, а не мусор.
                        fade(palette.text, 0.45)
                    } else {
                        // Выбранный пункт — обычным цветом текста: цветом фона на плашке он пропадал
                        // (живой скриншот: пункт почти не виден).
                        palette.text
                    };
                    let key_color = fade(palette.text, 0.6);
                    // Уникальный `id` у каждой строки по её месту в списке: у нескольких `✗`
                    // `item == None`, и общий суффикс сталкивал бы их между собой и с нулевым пунктом.
                    let mut row = div()
                        .id(format!("menu-row-{row_index}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .px_2()
                        // Высота строки — та же, что у строки панели: меню и списки читаются одной сеткой
                        // (живой скриншот: «очень большое расстояние между пунктами»).
                        .h(px(ROW_HEIGHT))
                        .w_full()
                        .text_color(text_color)
                        // Крестик в своей колонке: названия начинаются на одной оси, есть он или нет.
                        .child(
                            div()
                                .w(px(14.))
                                .flex_shrink_0()
                                .text_color(fade(palette.mark, 0.9))
                                .child(if menu_line.missing { "✗" } else { "" }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .whitespace_nowrap()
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
                        row = row.bg(palette.accent);
                    } else if menu_line.item.is_some() {
                        // Ховер виден, но слабее выбора: иначе не понять, что подсвечено мышью,
                        // а что выбрано клавиатурой.
                        let hover = fade(palette.accent, SOFT_ACCENT_FILL);
                        row = row.hover(move |this| this.bg(hover));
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
        )
}

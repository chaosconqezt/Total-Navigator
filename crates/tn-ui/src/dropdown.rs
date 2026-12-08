//! Тонкий адаптер модели `tn_core::menu::MenuLine` к семейному `gpui_kit_theme::menu`.
//!
//! Вся вёрстка, высоты (`DROPDOWN_ROW`, `TITLE_BAR_HEIGHT`), ширина (`MENU_MIN_WIDTH`),
//! цвета и перехват подложки живут в `gpui_kit_theme::menu`: здесь остаётся только
//! перевод `MenuLine` и константы `menu::RIGHT_SECTIONS` из модели `tn_core`.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{Context, Hsla, Window};
use gpui_kit_theme::Palette;
use gpui_kit_theme::menu::{self as theme_menu, DropdownItem};

use tn_core::menu::{self, MenuLine};

pub(crate) use gpui_kit_theme::menu::{dropdown_layer, dropdown_row_px};

fn to_item(line: &MenuLine) -> DropdownItem {
    DropdownItem::new(line.title.clone())
        .shortcut(line.key.clone())
        .missing(line.missing)
        .marked(line.marked)
        .selected(line.selected)
        .item(line.item)
}

fn to_items(lines: &[MenuLine]) -> Vec<DropdownItem> {
    lines
        .iter()
        .filter(|line| !line.header)
        .map(to_item)
        .collect()
}

/// Полоса разделов меню поверх семейного `gpui_kit_theme::menu::menu_bar`.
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
    theme_menu::menu_bar(
        sections,
        menu::RIGHT_SECTIONS,
        open,
        in_title_bar,
        text,
        &palette,
        section_x,
        cx,
        on_click,
        on_hover,
    )
}

/// Полная высота выпадающего списка `lines` при высоте строки `row_height`.
pub(crate) fn dropdown_height(lines: &[MenuLine], row_height: f32) -> f32 {
    let items = to_items(lines);
    theme_menu::dropdown_height(&items, row_height)
}

/// Высота одной строки `MenuLine`: разделитель — 5 px, обычная строка — `row_height`.
pub(crate) fn line_height(line: &MenuLine, row_height: f32) -> f32 {
    theme_menu::item_height(&to_item(line), row_height)
}

/// Выпадающее меню поверх семейного `gpui_kit_theme::menu::dropdown`.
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
    let items = to_items(&lines);
    theme_menu::dropdown(items, anchor, top, &palette, width, cx, on_hover, on_run)
}

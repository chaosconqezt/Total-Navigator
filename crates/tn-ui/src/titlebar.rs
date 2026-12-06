//! Полоса заголовка семейной темы — общая реализация из `gpui-kit-theme`.
//!
//! Всю механику окна ведёт `gpui_kit_theme::title_bar` (внутри — `gpui_kit::component::TitleBar`):
//! кнопки окна и платформенное перетаскивание, включая X11/Wayland и WSL. Свой код
//! перетаскивания в TN не держим, чтобы полоса не расходилась с примером темы и другими
//! приложениями.

use gpui_kit::component::{IconName, TitleBar};
use gpui_kit::{AnyElement, Window};
use gpui_kit_theme::Palette;

/// Полоса заголовка окна. `menu` — разделы меню своего окна (главное, просмотр `F3`,
/// правка `F4`), `title` — имя из модели.
pub(crate) fn title_bar(
    palette: Palette,
    window: &Window,
    title: String,
    menu: Option<AnyElement>,
) -> TitleBar {
    gpui_kit_theme::title_bar::title_bar(
        &palette,
        window,
        IconName::Folder,
        title,
        menu,
    )
}

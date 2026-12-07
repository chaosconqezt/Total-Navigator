//! Оболочка превью окна просмотра (`F3`): чем тело показывает файл.
//! Источник правды — модель (`Shell::viewer_image`): путь и `ImageInfo` либо ничего.
//! Бэкенд держит только то, что нужно рендеру, — путь и готовую подпись
//! (`ImageInfo::label`): тип `tn-fs` окну не нужен, зависимость `tn-ui → tn-fs` не плодим.
//! Здесь только переключатель показа: текст рисует тело окна строками, картинку —
//! `preview_image` файлом целиком. Видео и веб появятся вариантами этого же enum,
//! когда у них будет настоящий рендер, — не раньше: иначе enum проектируют вслепую.

use std::path::{Path, PathBuf};

use super::*;

/// Чем тело окна просмотра показывает открытый файл.
pub(super) enum PreviewBackend {
    /// Строки модели: текст, hex-дамп, разметка — один текстовый путь окна.
    Text,
    /// Картинка целиком: окно рисует файл, а не строки о нём.
    Image {
        path: PathBuf,
        /// Подпись из модели (`PNG 1920×1080`): в футер и в id элемента картинки.
        caption: String,
    },
}

impl PreviewBackend {
    /// Бэкенд по модели: картинку узнаёт `tn-shell` по сигнатуре, не окно по расширению.
    pub(super) fn for_viewer(shell: &tn_shell::Shell) -> Self {
        match shell.viewer_image() {
            Some((path, info)) => Self::Image {
                path: path.to_path_buf(),
                caption: info.label(),
            },
            None => Self::Text,
        }
    }

    pub(super) fn is_text(&self) -> bool {
        matches!(self, Self::Text)
    }

    pub(super) fn image(&self) -> Option<(&Path, &str)> {
        match self {
            Self::Image { path, caption } => Some((path, caption)),
            Self::Text => None,
        }
    }
}

/// Картинка: файл целиком, вписанный в окно. Формат и разрешение —
/// в футере (`PNG 1920×1080 · 2,4 Мб`), подписи под картинкой нет.
pub(super) fn preview_image(
    palette: crate::gui::Palette,
    path: PathBuf,
    caption: &str,
) -> gpui_kit::Div {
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
}

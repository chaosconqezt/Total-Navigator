//! Системный буфер обмена поверх `arboard`.
//!
//! Фича `system`: без неё крейт не тянет ни X11, ни Wayland. Буфер создаётся
//! лениво и один раз: на Linux соединение с сервером дисплея — ресурс, который
//! нельзя открывать на каждое нажатие.

use tn_core::clipboard::SystemClipboard;

/// Буфер системы. Если системы нет (нет сессии, нет дисплея), `arboard`
/// отказывает при создании — и это тот же отказ, что видит команда.
pub struct ArboardClipboard {
    inner: Result<arboard::Clipboard, String>,
}

impl ArboardClipboard {
    /// Создать буфер сейчас: ошибка сохраняется и повторяется на каждой записи.
    ///
    /// Так вызывающему не нужно различать «не создался» и «не записалось»:
    /// оба случая — `no-clipboard`, как требует приёмка карточки.
    pub fn new() -> Self {
        Self {
            inner: arboard::Clipboard::new()
                // Код ошибки — ровно `no-clipboard`: приёмка карточки требует
                // узнаваемый отказ, а не текст библиотеки.
                .map_err(|_error| "no-clipboard".to_string()),
        }
    }
}

impl Default for ArboardClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClipboard for ArboardClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), String> {
        match &mut self.inner {
            Ok(clipboard) => clipboard
                .set_text(text.to_string())
                // Код ошибки — ровно `no-clipboard`: приёмка карточки требует
                // узнаваемый отказ, а не текст библиотеки.
                .map_err(|_error| "no-clipboard".to_string()),
            Err(error) => Err(error.clone()),
        }
    }

    fn get_text(&mut self) -> Result<String, String> {
        match &mut self.inner {
            Ok(clipboard) => clipboard
                .get_text()
                // Код ошибки — ровно `no-clipboard`: приёмка карточки требует
                // узнаваемый отказ, а не текст библиотеки.
                .map_err(|_error| "no-clipboard".to_string()),
            Err(error) => Err(error.clone()),
        }
    }
}

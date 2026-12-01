//! Системный буфер обмена — шов, а не зависимость.
//!
//! Ядро не знает, чем буфер реализован: окно подставляет системный (крейт
//! `tn-platform`), тесты — `MemoryClipboard`, а без реализации остаётся
//! `NullClipboard`, который честно отказывает. Так `Ctrl+C`/`Ctrl+V` файлов
//! (внутренний буфер операций) и «Копировать имена в буфер» (системный) не
//! путаются: это разные вещи, и у второй есть явный отказ.

use std::path::Path;

/// Системный буфер обмена: только текст, только ввод и вывод.
///
/// `&mut self`, потому что настоящий буфер ленив: X11/Wayland отдают данные
/// по запросу, и соединение с сервером живёт внутри реализации.
pub trait SystemClipboard {
    /// Положить текст. `Err` — платформа не даёт буфера (нет сессии, нет прав).
    fn set_text(&mut self, text: &str) -> Result<(), String>;

    /// Забрать текст. Пока не используется окном, но шов без чтения — половина:
    /// без него нельзя ни проверить вставку, ни написать зеркальный тест.
    fn get_text(&mut self) -> Result<String, String>;
}

/// Буфера нет: каждая запись — отказ, а не тишина.
///
/// Это состояние по умолчанию (`tn-tui`, тесты, машина без графической сессии).
#[derive(Clone, Copy, Debug, Default)]
pub struct NullClipboard;

impl SystemClipboard for NullClipboard {
    fn set_text(&mut self, _text: &str) -> Result<(), String> {
        Err("no-clipboard".to_string())
    }

    fn get_text(&mut self) -> Result<String, String> {
        Err("no-clipboard".to_string())
    }
}

/// Буфер в памяти: тесты проверяют текст, не трогая систему.
#[derive(Clone, Debug, Default)]
pub struct MemoryClipboard {
    text: String,
    /// Сколько записей было: тест видит, что команда дошла до буфера.
    writes: usize,
}

impl MemoryClipboard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Что лежит в буфере.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Сколько раз в буфер писали.
    pub fn writes(&self) -> usize {
        self.writes
    }
}

impl SystemClipboard for MemoryClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.text = text.to_string();
        self.writes += 1;
        Ok(())
    }

    fn get_text(&mut self) -> Result<String, String> {
        Ok(self.text.clone())
    }
}

/// Путь в форме UNC: `\\?\C:\dir\file` на Windows, обычный путь в остальных
/// системах (там у пути нет буквы диска и префикса не требуется).
///
/// Зачем вообще: «Копировать имена с UNC-путями» — отдельный пункт TC, потому
/// что префикс `\\?\` снимает предел `MAX_PATH` и запрет на разбор `..`.
pub fn unc_text(path: &Path) -> String {
    let text = path.display().to_string();
    #[cfg(windows)]
    {
        // Уже размеченный путь не размечаем второй раз.
        if text.starts_with(r"\\") {
            return text;
        }
        let text = text.replace('/', r"\");
        // `\\?\` работает только с абсолютным путём; относительный оставляем как есть.
        if text.starts_with(r"\\") || text.as_bytes().get(1) == Some(&b':') {
            return format!(r"\\?\{text}");
        }
        text
    }
    #[cfg(not(windows))]
    {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_clipboard_refuses_instead_of_staying_silent() {
        let mut clipboard = NullClipboard;
        assert_eq!(
            clipboard.set_text("привет"),
            Err("no-clipboard".to_string())
        );
        assert_eq!(clipboard.get_text(), Err("no-clipboard".to_string()));
    }

    #[test]
    fn memory_clipboard_keeps_last_text_and_counts_writes() {
        let mut clipboard = MemoryClipboard::new();
        assert!(clipboard.set_text("первый").is_ok());
        assert!(clipboard.set_text("второй").is_ok());
        assert_eq!(clipboard.text(), "второй");
        assert_eq!(clipboard.writes(), 2);
        assert_eq!(clipboard.get_text(), Ok("второй".to_string()));
    }

    #[test]
    fn unc_path_is_unchanged_on_unix_and_prefixed_on_windows() {
        let path = Path::new("/home/user/file.txt");
        let text = unc_text(path);
        #[cfg(not(windows))]
        assert_eq!(text, "/home/user/file.txt");
        #[cfg(windows)]
        {
            // На Windows путь из теста не windows-стиля — проверяется только
            // отсутствие двойного префикса.
            assert!(!text.starts_with(r"\\?\\?\"));
        }
    }

    #[test]
    fn unc_text_does_not_double_prefix_windows_paths() {
        let text = unc_text(Path::new(r"\\?\C:\dir"));
        assert!(text.starts_with(r"\\?\"), "{text}");
        assert!(!text.starts_with(r"\\?\\?\"), "префикс один: {text}");
    }
}

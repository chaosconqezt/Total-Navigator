//! Системный буфер обмена — шов, а не зависимость.
//! Ядро не знает, чем буфер реализован: окно подставляет системный (`tn-platform`), тесты —
//! `MemoryClipboard`, без реализации остаётся `NullClipboard`, который честно отказывает. Так
//! `Ctrl+C`/`Ctrl+V` файлов (внутренний буфер операций) и «Копировать имена» (системный) не путаются.

use std::path::Path;

/// Системный буфер обмена: только текст, только ввод и вывод. `&mut self`, потому что настоящий
/// буфер ленив: X11/Wayland отдают данные по запросу, и соединение живёт внутри реализации.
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

/// Путь в форме UNC: `\\?\C:\dir\file` на Windows, обычный путь в остальных системах (там у
/// пути нет буквы диска). «Копировать имена с UNC-путями» — отдельный пункт TC: префикс `\\?\`
/// снимает предел `MAX_PATH` и запрет на разбор `..`.
///
/// Строка обязана быть точным представлением пути: путь, который в строку без
/// потерь не ложится (на Windows — непарный surrogate в имени), отказывается,
/// а не подменяется lossy-символом — такой «путь» в буфере уже никуда не ведёт.
pub fn unc_text(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("bad-path: {}", path.display()))?;
    #[cfg(windows)]
    {
        Ok(win_unc(text))
    }
    #[cfg(not(windows))]
    {
        Ok(text.to_string())
    }
}

/// Префикс `\\?\` к пути Windows-стиля (`unc_text`; вне Windows — только тест).
/// Диск: `\\?\C:\…`; сеть: `\\?\UNC\сервер\доля\…` (приписать `\\?\` к
/// `\\сервер` нельзя — выйдет нечитаемый путь); относительный путь остаётся как
/// есть, уже размеченный второй раз не размечается.
#[cfg_attr(not(windows), allow(dead_code))]
fn win_unc(text: &str) -> String {
    let text = text.replace('/', r"\");
    if text.starts_with(r"\\?\") {
        return text;
    }
    if let Some(rest) = text.strip_prefix(r"\\") {
        return format!(r"\\?\UNC\{rest}");
    }
    if text.as_bytes().get(1) == Some(&b':') {
        return format!(r"\\?\{text}");
    }
    text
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
        let text = unc_text(path).expect("путь представляется точно");
        #[cfg(not(windows))]
        assert_eq!(text, "/home/user/file.txt");
        #[cfg(windows)]
        {
            // На Windows путь из теста не windows-стиля — проверяется только
            // отсутствие двойного префикса.
            assert!(!text.starts_with(r"\\?\\?\"));
        }
    }

    /// Сетевой путь — отдельный случай: `\\?\UNC\…`, а не `\\?\\…`.
    #[test]
    fn a_network_path_gets_the_unc_prefix_and_a_drive_letter_gets_the_plain_one() {
        assert_eq!(win_unc(r"C:\dir\file.txt"), r"\\?\C:\dir\file.txt");
        assert_eq!(
            win_unc(r"\\server\share\file.txt"),
            r"\\?\UNC\server\share\file.txt"
        );
        assert_eq!(win_unc("C:/dir/file.txt"), r"\\?\C:\dir\file.txt");
        assert_eq!(win_unc(r"\\?\C:\dir"), r"\\?\C:\dir", "префикс один");
        assert_eq!(win_unc(r"dir\file.txt"), r"dir\file.txt", "относительный не трогаем");
    }

    #[test]
    fn unc_text_does_not_double_prefix_windows_paths() {
        let text = unc_text(Path::new(r"\\?\C:\dir")).expect("путь представляется точно");
        assert!(text.starts_with(r"\\?\"), "{text}");
        assert!(!text.starts_with(r"\\?\\?\"), "префикс один: {text}");
    }

    /// Непарный surrogate в имени: `display()` подменил бы его на `�`, и в буфер
    /// ушёл бы путь, которого нет. Отказ честен, подмена — нет.
    #[cfg(windows)]
    #[test]
    fn unc_text_refuses_a_path_it_cannot_represent_losslessly() {
        use std::os::windows::ffi::OsStringExt;
        let os = std::ffi::OsString::from_wide(&[0x43, 0x3A, 0x5C, 0xD800, 0x5C, 0x66]);
        assert!(unc_text(Path::new(&os)).is_err());
    }
}

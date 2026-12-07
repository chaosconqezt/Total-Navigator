//! Изображение по сигнатуре: просмотр не угадывает формат по расширению.
//! Картинки узнаются по первым байтам, поэтому `image.png` с текстом внутри откроется как текст, а
//! `picture.dat` с PNG — как картинка. Здесь же размеры: панели и просмотру нужно сказать
//! `PNG 1920×1080`, а не «двоичный файл».

use std::io::Read;
use std::path::Path;

/// Сколько байт достаточно, чтобы определить формат по сигнатуре.
const IMAGE_HEADER: u64 = 4096;

/// Что удалось узнать о картинке.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    /// Короткое имя формата: `PNG`, `JPEG`, `GIF`, `BMP`, `WebP`, `SVG`, `TIFF`, …
    pub format: &'static str,
    /// Ширина и высота в пикселях, если формат их отдаёт без декодера.
    pub size: Option<(u32, u32)>,
}

impl ImageInfo {
    /// Строка для просмотра и нижней полосы: `PNG 1920×1080` или просто `PNG`.
    pub fn label(&self) -> String {
        match self.size {
            Some((width, height)) => format!("{} {width}×{height}", self.format),
            None => self.format.to_string(),
        }
    }
}

/// Проверить сигнатуру, не читая файл целиком.
pub fn probe_image(path: impl AsRef<Path>) -> bool {
    image_info(path).is_some()
}

/// Узнать формат и размеры картинки. `None` — это не изображение.
pub fn image_info(path: impl AsRef<Path>) -> Option<ImageInfo> {
    // На Linux открываем проверенный дескриптор: подменённый FIFO не заблокирует окно.
    let file = crate::ops::open_regular_for_copy(path.as_ref()).ok()?;
    let mut header = Vec::with_capacity(IMAGE_HEADER as usize);
    std::io::Read::take(file, IMAGE_HEADER)
        .read_to_end(&mut header)
        .ok()?;
    info_of(&header)
}

/// Формат и размеры по первым байтам.
pub fn info_of(bytes: &[u8]) -> Option<ImageInfo> {
    let (format, size) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("PNG", png_size(bytes))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("JPEG", jpeg_size(bytes))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        ("GIF", gif_size(bytes))
    } else if bytes.len() >= 14 && is_bmp(bytes) {
        ("BMP", bmp_size(bytes))
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        ("WebP", webp_size(bytes))
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        ("TIFF", None)
    } else if bytes.starts_with(b"qoif") {
        ("QOI", qoi_size(bytes))
    } else if bytes.starts_with(b"8BPS") {
        ("PSD", None)
    } else if bytes.starts_with(b"DDS ") || bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        ("DDS", None)
    } else if is_svg(bytes) {
        ("SVG", svg_size(bytes))
    } else {
        return None;
    };
    Some(ImageInfo { format, size })
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    // Сигнатура 8 байт, дальше IHDR: длина 4, тип 4, ширина 4, высота 4.
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}

/// JPEG: размеры лежат в маркере кадра (`SOF0`…`SOF3`, `SOF5`…`SOF7`, `SOF9`…),
/// а не в начале файла. Идём по маркерам до первого кадра.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    while at + 9 < bytes.len() {
        if bytes[at] != 0xFF {
            at += 1;
            continue;
        }
        let marker = bytes[at + 1];
        // Заполнители и маркеры без длины.
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
            at += 2;
            continue;
        }
        let length = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
        let is_frame = matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF);
        if is_frame {
            let height = u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]) as u32;
            let width = u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]) as u32;
            return Some((width, height));
        }
        if length < 2 {
            return None;
        }
        at += 2 + length;
    }
    None
}

fn gif_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 {
        return None;
    }
    let width = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
    let height = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
    Some((width, height))
}

fn bmp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 26 {
        return None;
    }
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    // Отрицательная высота — top-down порядок строк: размер — её модуль.
    // Ширина обязана быть положительной, ноль высоты размера не даёт.
    if width <= 0 || height == 0 {
        return None;
    }
    Some((width as u32, height.unsigned_abs()))
}

/// WebP: три варианта заголовка — `VP8 `, `VP8L`, `VP8X`.
fn webp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let chunk = bytes.get(12..16)?;
    match chunk {
        b"VP8X" => {
            let width =
                1 + u32::from_le_bytes([*bytes.get(24)?, *bytes.get(25)?, *bytes.get(26)?, 0]);
            let height =
                1 + u32::from_le_bytes([*bytes.get(27)?, *bytes.get(28)?, *bytes.get(29)?, 0]);
            Some((width, height))
        }
        b"VP8L" => {
            let bits = u32::from_le_bytes([
                *bytes.get(21)?,
                *bytes.get(22)?,
                *bytes.get(23)?,
                *bytes.get(24)?,
            ]);
            let width = 1 + (bits & 0x3FFF);
            let height = 1 + ((bits >> 14) & 0x3FFF);
            Some((width, height))
        }
        b"VP8 " => {
            if bytes.get(23..26)? != [0x9d, 0x01, 0x2a] {
                return None;
            }
            let width = u16::from_le_bytes([*bytes.get(26)?, *bytes.get(27)?]) as u32 & 0x3FFF;
            let height = u16::from_le_bytes([*bytes.get(28)?, *bytes.get(29)?]) as u32 & 0x3FFF;
            Some((width, height))
        }
        _ => None,
    }
}

fn qoi_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let width = u32::from_be_bytes(bytes.get(4..8)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(8..12)?.try_into().ok()?);
    Some((width, height))
}

/// SVG — не двоичный формат: размеры достаём из `width`/`height` корневого тега.
fn svg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let text = String::from_utf8_lossy(bytes);
    let start = text.find("<svg")?;
    let tag_end = text[start..].find('>')? + start;
    let tag = &text[start..tag_end];
    let width = attr_px(tag, "width")?;
    let height = attr_px(tag, "height")?;
    Some((width, height))
}

fn attr_px(tag: &str, name: &str) -> Option<u32> {
    for (at, _) in tag.match_indices(name) {
        let bytes = tag.as_bytes();
        // Имя атрибута — отдельный токен: `width` внутри `stroke-width` не атрибут.
        if at > 0 && !bytes[at - 1].is_ascii_whitespace() {
            continue;
        }
        let mut cursor = at + name.len();
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            continue;
        }
        cursor += 1;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        if bytes
            .get(cursor)
            .is_some_and(|byte| *byte == b'"' || *byte == b'\'')
        {
            cursor += 1;
        }
        let start = cursor;
        while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
            cursor += 1;
        }
        if start < cursor {
            return tag[start..cursor].parse().ok();
        }
    }
    None
}

/// BMP: одной сигнатуры `BM` мало — под неё подходит любой текст, начинающийся
/// с этих букв. Проверяем зарезервированные нули и смещение пиксельных данных.
fn is_bmp(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"BM") || bytes.len() < 14 {
        return false;
    }
    let reserved_zero = bytes[6..10].iter().all(|byte| *byte == 0);
    let data_offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
    reserved_zero && data_offset >= 14
}

fn is_svg(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let mut text = text.trim_start_matches('\u{feff}').trim_start();

    // Пропускаем пролог XML, комментарии и DOCTYPE: корневым элементом должен
    // быть `<svg>`, а не любой XML, внутри которого он встретился.
    loop {
        if text.starts_with("<?") {
            let Some(end) = text.find("?>") else {
                return false;
            };
            text = text[end + 2..].trim_start();
        } else if text.starts_with("<!--") {
            let Some(end) = text.find("-->") else {
                return false;
            };
            text = text[end + 3..].trim_start();
        } else if text.starts_with("<!DOCTYPE") {
            let Some(end) = text.find('>') else {
                return false;
            };
            text = text[end + 1..].trim_start();
        } else {
            break;
        }
    }

    text.starts_with("<svg")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_image_signatures() {
        assert_eq!(
            info_of(b"\x89PNG\r\n\x1a\nrest").map(|i| i.format),
            Some("PNG")
        );
        assert_eq!(info_of(b"\xFF\xD8\xFFrest").map(|i| i.format), Some("JPEG"));
        assert_eq!(info_of(b"GIF89arest").map(|i| i.format), Some("GIF"));
        assert_eq!(
            info_of(b"RIFF\0\0\0\0WEBPrest").map(|i| i.format),
            Some("WebP")
        );
        assert_eq!(info_of(b"II*\0rest").map(|i| i.format), Some("TIFF"));
        assert_eq!(info_of(b"MM\0*rest").map(|i| i.format), Some("TIFF"));
        assert_eq!(info_of(b"qoifrest").map(|i| i.format), Some("QOI"));
        assert_eq!(
            info_of(b"BM\x0e\0\0\0\0\0\0\0\x0e\0\0\0").map(|i| i.format),
            Some("BMP")
        );
        assert_eq!(
            info_of(b"  <svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").map(|i| i.format),
            Some("SVG")
        );
        assert_eq!(
            info_of(b"<svg stroke-width=\"99\" width = '12px' height=\"34\"></svg>")
                .map(|info| info.size),
            Some(Some((12, 34))),
            "stroke-width не должен подменять отсутствующий/заданный width"
        );
    }

    #[test]
    fn bmp_top_down_height_is_a_magnitude_not_a_huge_number() {
        let mut bmp = vec![0u8; 26];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&640i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-480i32).to_le_bytes());
        let info = info_of(&bmp).expect("BMP");
        assert_eq!(info.size, Some((640, 480)), "top-down высота — модуль: {info:?}");

        bmp[18..22].copy_from_slice(&(-640i32).to_le_bytes());
        assert_eq!(
            info_of(&bmp).expect("BMP").size,
            None,
            "отрицательная ширина — не размер"
        );
    }

    #[test]
    fn does_not_mistake_text_for_an_image() {
        assert!(info_of(b"plain text").is_none());
        assert!(info_of(b"BM plain text that is not a bitmap").is_none());
        assert!(info_of(b"<?xml version=\"1.0\"?><root></root>").is_none());
        assert!(info_of(b"").is_none());
    }

    #[test]
    fn reads_the_size_from_the_header_without_decoding() {
        let mut png = Vec::from(*b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1920u32.to_be_bytes());
        png.extend_from_slice(&1080u32.to_be_bytes());
        let info = info_of(&png).expect("PNG");
        assert_eq!(info.label(), "PNG 1920×1080");

        let mut gif = Vec::from(*b"GIF89a");
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        assert_eq!(info_of(&gif).map(|i| i.label()), Some("GIF 320×200".into()));

        let svg = b"<svg width=\"64\" height=\"32\"></svg>";
        assert_eq!(info_of(svg).map(|i| i.label()), Some("SVG 64×32".into()));
    }

    #[test]
    fn a_file_with_the_right_bytes_is_an_image_whatever_its_name() {
        let dir = std::env::temp_dir().join(format!("tn-image-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        let path = dir.join("picture.dat");
        let mut png = Vec::from(*b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&16u32.to_be_bytes());
        png.extend_from_slice(&16u32.to_be_bytes());
        std::fs::write(&path, &png).expect("файл");
        assert_eq!(
            image_info(&path).map(|info| info.label()),
            Some("PNG 16×16".into())
        );
        let text = dir.join("fake.png");
        std::fs::write(&text, b"not an image at all").expect("файл");
        assert!(!probe_image(&text), "расширение ничего не значит");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

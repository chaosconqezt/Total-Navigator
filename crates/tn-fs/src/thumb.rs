//! Эскизы: настоящая миниатюра картинки, а не «двоичный файл».
//! `image.rs` узнаёт формат по сигнатуре, но панель в режиме «Эскизы» (`Ctrl+Shift+F1`) и быстрый
//! просмотр (`Ctrl+Q`) показывают **картинку**, а из заголовка её не нарисуешь. Декодирование идёт
//! в рабочем потоке (`tn_shell::jobs`), поэтому окно не замирает. Пределы — здесь: чужие 300 МБ и
//! 20000×20000 не должен разбирать никто; отказ — `FsError::Unsupported`, а не тишина.

use std::path::Path;

use image::imageops::FilterType;

use crate::FsError;

/// Сторона миниатюры по умолчанию: 96 px — два знака в подробном виде панели.
pub const THUMB_MAX: u32 = 96;

/// Предел исходника: больше этого не читаем вовсе (фотоадьбом — через `F3`).
pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

/// Предел исходной стороны: 20000 px — уже не картинка, а проверка терпения.
pub const MAX_SOURCE_SIDE: u32 = 20_000;
/// Общий предел пикселей отдельно от сторон: 20 000 × 20 000 — слишком много для превью.
pub const MAX_SOURCE_PIXELS: u64 = 16 * 1024 * 1024;
/// Ограничение внутренних выделений декодера (image помечает его как best effort).
const MAX_DECODER_ALLOC: u64 = 128 * 1024 * 1024;

/// Готовая миниатюра: RGBA8, готова к показу без дальнейшего декодирования.
#[derive(Clone, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` байта RGBA.
    pub pixels: Vec<u8>,
    /// Размеры исходника — их видно в подписи.
    pub source: (u32, u32),
    pub format: &'static str,
}

impl std::fmt::Debug for Thumb {
    /// Пиксели в отладочный вывод не лезут: мегабайт в логе бесполезен.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Thumb {{ {}×{} из {}×{} {} }}",
            self.width, self.height, self.source.0, self.source.1, self.format
        )
    }
}

impl Thumb {
    /// Подпись для панели и протокола: `PNG 640×480 → 96×72`.
    pub fn label(&self) -> String {
        format!(
            "{} {}×{} → {}×{}",
            self.format, self.source.0, self.source.1, self.width, self.height
        )
    }

    /// Сколько байт занимает миниатюра: видно, во что обходится кэш.
    pub fn bytes(&self) -> usize {
        self.pixels.len()
    }
}

/// Сделать миниатюру: не больше `max` по каждой стороне, пропорции сохранены.
///
/// `Err(FsError::Unsupported)` — не картинка, формат не поддержан или файл велик.
pub fn thumbnail(path: impl AsRef<Path>, max: u32) -> Result<Thumb, FsError> {
    thumbnail_with(path.as_ref(), max, || {})
}

fn thumbnail_with(path: &Path, max: u32, after_read: impl FnOnce()) -> Result<Thumb, FsError> {
    use std::io::Read as _;
    let max = max.max(1);
    // Читаем один проверенный объект с жёстким пределом, включая случай роста во время чтения.
    let file = crate::ops::open_regular_for_copy(path)?;
    let metadata = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    if metadata.len() > MAX_SOURCE_BYTES {
        return Err(FsError::Unsupported {
            what: "картинка больше 64 МБ",
        });
    }
    let before = crate::ops::snapshot_from_metadata(path, &metadata);
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_SOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| FsError::from_io(&error, path))?;
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err(FsError::Unsupported {
            what: "картинка больше 64 МБ",
        });
    }
    after_read();
    let after = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    let current = std::fs::metadata(path).map_err(|_| FsError::ElementChanged {
        path: path.to_path_buf(),
    })?;
    if bytes.len() as u64 != metadata.len()
        || !before.same_element(&crate::ops::snapshot_from_metadata(path, &after))
        || !before.same_element(&crate::ops::snapshot_from_metadata(path, &current))
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    // И подпись, и декодер получают один и тот же ограниченный буфер, а не заново открытое имя.
    let format = crate::image::info_of(&bytes)
        .map(|info| info.format)
        .unwrap_or("?");
    // Проверяем размер в пикселях до развёртывания изображения. Ограничение памяти image
    // не строгое для всех декодеров, поэтому оно дополняет, а не заменяет проверку заголовка.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODER_ALLOC);
    let mut probe = image::ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
        .with_guessed_format()
        .map_err(|error| FsError::from_io(&error, path))?;
    probe.limits(limits.clone());
    let dimensions = probe.into_dimensions().map_err(|_| FsError::Unsupported {
        what: "не удалось проверить размеры картинки",
    })?;
    if dimensions.0 == 0
        || dimensions.1 == 0
        || dimensions.0 > MAX_SOURCE_SIDE
        || dimensions.1 > MAX_SOURCE_SIDE
        || u64::from(dimensions.0) * u64::from(dimensions.1) > MAX_SOURCE_PIXELS
    {
        return Err(FsError::Unsupported {
            what: "картинка превышает предел размеров или пикселей",
        });
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
        .with_guessed_format()
        .map_err(|error| FsError::from_io(&error, path))?;
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| match error {
        image::ImageError::Limits(_) => FsError::Unsupported {
            what: "сторона картинки больше 20000 px или она не влезает в пределы памяти",
        },
        _ => FsError::Unsupported {
            what: "не картинка или формат не поддержан",
        },
    })?;
    let source = (decoded.width(), decoded.height());
    if source != dimensions {
        return Err(FsError::Unsupported {
            what: "размеры картинки изменились при декодировании",
        });
    }
    if source.0 == 0 || source.1 == 0 {
        return Err(FsError::Unsupported {
            what: "пустая картинка",
        });
    }
    if source.0 > MAX_SOURCE_SIDE || source.1 > MAX_SOURCE_SIDE {
        return Err(FsError::Unsupported {
            what: "сторона картинки больше 20000 px",
        });
    }
    // Пропорции: уменьшаем по большей стороне, вторую считаем от неё же.
    let scaled = if source.0 <= max && source.1 <= max {
        decoded.to_rgba8()
    } else {
        let (width, height) = fit(source, max);
        decoded
            .resize_exact(width, height, FilterType::Triangle)
            .to_rgba8()
    };
    Ok(Thumb {
        width: scaled.width(),
        height: scaled.height(),
        pixels: scaled.into_raw(),
        source,
        format,
    })
}

/// Размеры миниатюры в рамке `max` с сохранением пропорций (минимум 1 px).
pub fn fit(source: (u32, u32), max: u32) -> (u32, u32) {
    let (width, height) = source;
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let scale = f64::from(max) / f64::from(width.max(height));
    let scaled_w = (f64::from(width) * scale).round().max(1.0) as u32;
    let scaled_h = (f64::from(height) * scale).round().max(1.0) as u32;
    (scaled_w.min(max), scaled_h.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn work_dir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tn-thumb-{}-{name}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог теста");
        dir
    }

    /// Картинка нужного формата: цветные полосы, чтобы уменьшение было видно.
    fn write_image(path: &Path, width: u32, height: u32, format: image::ImageFormat) {
        let mut image = image::RgbImage::new(width, height);
        for (x, _y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgb([(x % 256) as u8, 128, 255 - (x % 256) as u8]);
        }
        image
            .save_with_format(path, format)
            .expect("картинка записана");
    }

    #[test]
    fn thumbnail_rejects_a_replacement_after_reading() {
        let dir = work_dir("substituted");
        let path = dir.join("image.png");
        let saved = dir.join("saved.png");
        write_image(&path, 4, 4, image::ImageFormat::Png);
        let result = thumbnail_with(&path, THUMB_MAX, || {
            std::fs::rename(&path, &saved).unwrap();
            std::fs::write(&path, b"foreign replacement").unwrap();
        });
        assert!(matches!(result, Err(FsError::ElementChanged { .. })));
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign replacement");
        assert!(saved.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn png_thumbnail_is_scaled_to_the_box_and_keeps_proportions() {
        let dir = work_dir("png");
        let path = dir.join("wide.png");
        write_image(&path, 200, 100, image::ImageFormat::Png);
        let thumb = thumbnail(&path, THUMB_MAX).expect("миниатюра");
        assert_eq!(thumb.source, (200, 100), "размеры исходника");
        assert_eq!((thumb.width, thumb.height), (96, 48), "пропорции 2:1");
        assert_eq!(thumb.pixels.len(), 96 * 48 * 4, "RGBA8");
        assert_eq!(thumb.format, "PNG");
        assert!(
            thumb.label().starts_with("PNG 200×100 → 96×48"),
            "{}",
            thumb.label()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn small_image_is_not_enlarged() {
        // Увеличивать миниатюру нельзя: пиксели из воздуха — не «эскиз».
        let dir = work_dir("small");
        let path = dir.join("icon.bmp");
        write_image(&path, 16, 16, image::ImageFormat::Bmp);
        let thumb = thumbnail(&path, THUMB_MAX).expect("миниатюра");
        assert_eq!((thumb.width, thumb.height), (16, 16));
        assert_eq!(thumb.format, "BMP");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jpeg_and_gif_are_decoded_through_the_same_door() {
        let dir = work_dir("formats");
        let jpeg = dir.join("photo.jpg");
        write_image(&jpeg, 300, 200, image::ImageFormat::Jpeg);
        let thumb = thumbnail(&jpeg, 96).expect("jpeg");
        assert_eq!(thumb.format, "JPEG");
        assert!(thumb.width <= 96 && thumb.height <= 96, "{thumb:?}");
        let gif = dir.join("anim.gif");
        write_image(&gif, 64, 32, image::ImageFormat::Gif);
        let thumb = thumbnail(&gif, 96).expect("gif");
        assert_eq!(thumb.format, "GIF");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_file_is_refused_as_not_a_picture() {
        let dir = work_dir("text");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "просто текст\n").expect("файл");
        match thumbnail(&path, THUMB_MAX) {
            Err(FsError::Unsupported { .. }) => {}
            other => panic!("ожидался отказ, пришло {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_and_missing_file_are_named_errors() {
        let dir = work_dir("errors");
        assert!(matches!(
            thumbnail(&dir, THUMB_MAX),
            Err(FsError::IsADirectory { .. })
        ));
        let missing = dir.join("нет.png");
        match thumbnail(&missing, THUMB_MAX) {
            Err(error) => assert_eq!(error.code(), "not-found", "{error:?}"),
            Ok(thumb) => panic!("файла нет, а миниатюра есть: {thumb:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fit_never_returns_zero_and_never_exceeds_the_box() {
        assert_eq!(fit((100, 300), 96), (32, 96));
        assert_eq!(fit((1000, 1), 96), (96, 1), "тонкая полоса не исчезает");
        assert_eq!(fit((0, 10), 96), (0, 0), "пустого не рисуем");
        assert_eq!(fit((96, 96), 96), (96, 96));
    }

    /// PNG из одних заголовков: подпись, `IHDR` с заданными размерами, `IEND`. CRC настоящие —
    /// декодеру хватает, чтобы прочитать размеры. Данных нет, и не нужно: предел проверяется по ним.
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut chunk = Vec::with_capacity(12 + body.len());
            chunk.extend_from_slice(&(body.len() as u32).to_be_bytes());
            chunk.extend_from_slice(kind);
            chunk.extend_from_slice(body);
            let mut crc = crc32fast::Hasher::new();
            crc.update(kind);
            crc.update(body);
            chunk.extend_from_slice(&crc.finalize().to_be_bytes());
            chunk
        }
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 бит на канал, RGB, без фильтра, не чересстрочный
        png.extend(chunk(b"IHDR", &ihdr));
        png.extend(chunk(b"IEND", &[]));
        png
    }

    #[test]
    fn pixel_area_is_limited_even_when_each_side_is_acceptable() {
        let dir = work_dir("pixel-area");
        let path = dir.join("wide.png");
        std::fs::write(&path, png_header(5000, 5000)).unwrap();
        assert!(matches!(
            thumbnail(&path, THUMB_MAX),
            Err(FsError::Unsupported { .. })
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Сто байт, которые разворачиваются в гигабайты RGBA: отказ обязан прийти из заголовка,
    /// до выделения буфера. Раньше предел стороны проверялся **после** `decode()` — то есть
    /// уже после того, как память занята.
    #[test]
    fn a_bomb_is_refused_by_its_header_before_any_pixel_is_decoded() {
        let dir = work_dir("bomb");
        let path = dir.join("bomb.png");
        std::fs::write(&path, png_header(50_000, 50_000)).expect("заголовок");

        match thumbnail(&path, THUMB_MAX) {
            Err(error) => assert_eq!(error.code(), "unsupported", "{error:?}"),
            Ok(thumb) => panic!("бомба декодирована: {:?}", thumb.source),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Тот же заголовок в пределах — декодер отказывает по другой причине (нет данных), но не
    /// из-за предела: проверка не путает «слишком велико» с «битый файл».
    #[test]
    fn a_small_header_without_data_is_not_mistaken_for_a_bomb() {
        let dir = work_dir("nobomb");
        let path = dir.join("empty.png");
        std::fs::write(&path, png_header(10, 10)).expect("заголовок");

        match thumbnail(&path, THUMB_MAX) {
            Err(error) => assert_eq!(error.code(), "unsupported", "{error:?}"),
            Ok(thumb) => panic!("без данных декодировано: {:?}", thumb.source),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

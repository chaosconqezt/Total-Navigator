//! Кэш превью, внешняя правка, картинки — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn a_file_changed_on_disk_is_read_again_and_not_shown_from_cache() {
    // Метка файла в ключе: правка снаружи — промах. Иначе `F3` показывал бы
    // старые байты после того, как файл переписали.
    let dir = work_dir("viewer-cache-stale");
    let file = dir.join("note.txt");
    std::fs::write(&file, b"one\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    assert_eq!(shell.open_view_path(&file), Outcome::Done);
    assert_eq!(shell.viewer_close(), Outcome::Done);

    std::fs::write(&file, b"two\nthree\n").expect("правка снаружи");
    assert_eq!(shell.open_view_path(&file), Outcome::Done);
    let stats = shell.preview_stats();
    assert_eq!((stats.hits, stats.misses, stats.entries), (0, 2, 1));
    assert_eq!(
        shell.viewer().map(|viewer| viewer.raw_text()),
        Some("two\nthree".to_string()),
        "показаны новые байты"
    );
}

#[test]
fn a_binary_file_and_an_image_are_cached_like_text() {
    let dir = work_dir("viewer-cache-binary");
    let binary = dir.join("blob.bin");
    std::fs::write(&binary, [0u8, 159, 146, 150, 0, 1, 2, 3]).expect("двоичный");
    let mut shell = Shell::new(&dir).expect("оболочка");

    assert_eq!(shell.open_view_path(&binary), Outcome::Done);
    assert!(
        shell
            .viewer()
            .map(|viewer| viewer.binary())
            .unwrap_or(false)
    );
    assert_eq!(shell.viewer_close(), Outcome::Done);
    assert_eq!(shell.open_view_path(&binary), Outcome::Done);
    let stats = shell.preview_stats();
    assert_eq!(
        (stats.hits, stats.misses, stats.entries),
        (1, 1, 1),
        "двоичный файл берётся из кэша так же, как текст"
    );
    assert!(
        shell
            .viewer()
            .map(|viewer| viewer.binary())
            .unwrap_or(false),
        "hex-дамп восстановлен из готовых данных"
    );
}

#[test]
fn an_image_opens_as_a_card_not_as_a_hex_dump() {
    // Просмотр картинки: формат и размеры по сигнатуре. Раньше PNG уходил в
    // hex-дамп, потому что распознавания картинок не было.
    let dir = work_dir("image");
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    png.extend_from_slice(&[0, 0, 0, 13]);
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&640u32.to_be_bytes());
    png.extend_from_slice(&480u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0]);
    std::fs::write(dir.join("shot.png"), &png).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "shot.png");
    assert_eq!(shell.dispatch(Command::View), Outcome::Done);
    let title = shell.viewer_title().expect("просмотр открыт");
    assert!(title.contains("PNG 640×480"), "{title}");
    let body = shell.render_viewer();
    assert!(!body.contains("00000000"), "не hex-дамп: {body}");
    let _ = std::fs::remove_dir_all(&dir);
}

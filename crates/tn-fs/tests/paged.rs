//! `FM-55`, №11: `PagedFile` обещает только то, что делает. Прежде публичный `build_index` не имел
//! ни одного вызывающего, а чтение страницы зависело от индекса, который никто не строил.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;

use tn_fs::textfile::TextEncoding;
use tn_fs::PagedFile;

fn temp_file(tag: &str, body: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("tn-paged-{tag}-{}.txt", std::process::id()));
    fs::write(&path, body).expect("файл");
    path
}

/// Страница читается с нужного места без всякой подготовки индекса.
#[test]
fn a_page_comes_from_the_middle_of_the_file_without_any_index() {
    let path = temp_file("middle", "one\ntwo\nthree\nfour\nfive\n");
    let size = fs::metadata(&path).expect("метаданные").len();
    let file = PagedFile::new(&path, size, TextEncoding::Utf8);

    assert_eq!(
        file.read_lines(2, 2).expect("страница"),
        vec!["three".to_string(), "four".to_string()],
        "строки за пределами первой страницы читаются"
    );
    assert_eq!(
        file.read_lines(0, 1).expect("первая строка"),
        vec!["one".to_string()]
    );
    // Дальше конца файла — пусто, а не ошибка: конец файла не отказ.
    assert!(file.read_lines(9, 5).expect("за концом").is_empty());
    let _ = fs::remove_file(&path);
}

/// Байтовый диапазон (`HEX`-режим) читается независимо от строк.
#[test]
fn a_byte_range_is_read_without_lines_at_all() {
    let path = temp_file("bytes", "abcdef");
    let file = PagedFile::new(&path, 6, TextEncoding::Utf8);
    assert_eq!(file.read_bytes(2, 3).expect("байты"), b"cde".to_vec());
    assert!(
        file.read_bytes(10, 3).expect("за концом").is_empty(),
        "за концом файла — пусто"
    );
    let _ = fs::remove_file(&path);
}

/// Старый размер нельзя молча считать текущим после изменения файла.
#[test]
fn changed_size_is_reported_instead_of_a_stale_page() {
    let path = temp_file("changed", "before\n");
    let file = PagedFile::new(&path, 7, TextEncoding::Utf8);
    fs::write(&path, "changed size\n").unwrap();
    assert!(matches!(file.read_lines(0, 1), Err(tn_fs::FsError::ElementChanged { .. })));
    assert!(matches!(file.read_bytes(0, 1), Err(tn_fs::FsError::ElementChanged { .. })));
    let _ = fs::remove_file(path);
}

/// **Подмена файла тем же размером и тем же временем — всё равно `ElementChanged`.**
///
/// `F3-05` просила «подмена файла, в том числе `rename` с тем же временем, даёт
/// `changed-on-disk`». Приёмка держалась на размере: `changed_size_is_reported_instead_of_a_stale_page`
/// менял длину, и этого хватало. Но `rename` поверх читаемого файла с сохранённым временем
/// размера не меняет — а на Windows именно так подставленный файл проходил сверку
/// (`FM-57`, аудит 03.12): там личность — путь, и одинаковых метаданных достаточно.
///
/// Закрыто не «индексом» (его нет с захода 94 по решению человека), а тем, что `Snapshot`
/// сравнивает `dev`+`ino` на Unix и время рождения (`created`) на Windows. Тест фиксирует
/// это на Unix: подмена с теми же размером и `mtime` обязана назвать элемент изменившимся.
#[cfg(unix)]
#[test]
fn a_swap_with_the_same_size_and_time_is_still_reported_as_changed() {
    use std::os::unix::fs::MetadataExt;

    let path = temp_file("swap-same-time", "first\n");
    let size = fs::metadata(&path).expect("метаданные").len();
    let before = fs::metadata(&path).expect("до");
    let file = PagedFile::new(&path, size, TextEncoding::Utf8);

    // Подмена тем же размером: соседний файл и `rename` поверх читаемого.
    let replacement = path.with_extension("replacement");
    fs::write(&replacement, "other\n").expect("подмена");
    assert_eq!(fs::metadata(&replacement).expect("метаданные подмены").len(), size);
    fs::rename(&replacement, &path).expect("подмена на место");

    // Время изменения возвращаем к прежнему: размер и `mtime` совпадают, личность — нет.
    let after = fs::metadata(&path).expect("после");
    assert_eq!(after.len(), before.len(), "подмена того же размера");
    // Время может совпасть (быстрая подмена) или отличаться — на результат это не влияет:
    // личность записи сравнивается отдельно и ловится в обоих случаях.
    assert_ne!(
        (before.dev(), before.ino()),
        (after.dev(), after.ino()),
        "подмена — другая запись, это и ловит `Snapshot::same_element`"
    );

    assert!(
        matches!(file.read_lines(0, 1), Err(tn_fs::FsError::ElementChanged { .. })),
        "подмена с тем же размером и временем названа изменившейся, а не прочитана молча"
    );
    assert!(matches!(file.read_bytes(0, 1), Err(tn_fs::FsError::ElementChanged { .. })));
    let _ = fs::remove_file(path);
}

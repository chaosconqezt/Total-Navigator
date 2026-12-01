//! Свёртка содержимого: метки файла мало, байты — да.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::PathBuf;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tn-hash-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_hash_follows_the_bytes_and_not_the_name_or_the_stamp() {
    let dir = temp("bytes");
    let path = dir.join("file.txt");
    std::fs::write(&path, b"alpha").unwrap();
    let first = tn_fs::file_content_hash(&path).unwrap();
    assert_eq!(first, tn_fs::content_hash(b"alpha"), "поток и буфер считают одно и то же");

    // Та же длина, другое содержимое: метка может совпасть, свёртка — нет.
    std::fs::write(&path, b"alphb").unwrap();
    assert_ne!(tn_fs::file_content_hash(&path).unwrap(), first);

    std::fs::write(&path, b"alpha").unwrap();
    assert_eq!(tn_fs::file_content_hash(&path).unwrap(), first, "тот же файл — та же свёртка");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_file_is_an_error_and_not_an_empty_hash() {
    let dir = temp("missing");
    let path = dir.join("nope.txt");
    assert!(tn_fs::file_content_hash(&path).is_err());
    assert_eq!(tn_fs::content_hash(b""), 0xcbf2_9ce4_8422_2325, "пустое — начальное значение");
    std::fs::remove_dir_all(&dir).unwrap();
}

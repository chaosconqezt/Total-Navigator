//! Ветка (`Ctrl+B`): все файлы вложенных каталогов плоским списком — перенос из
//! первой версии (`fm-fs/src/scanner.rs::scan_branch`).
//!
//! Тест сторожит три обещания: каталоги не попадают в список, имя строки — путь
//! от корня, а ссылка на каталог не превращает обход в бесконечный.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tn_fs::scan_branch;

fn tree(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("tn-branch-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("sub/deep")).unwrap();
    fs::write(root.join("top.txt"), b"top").unwrap();
    fs::write(root.join("sub/mid.txt"), b"mid").unwrap();
    fs::write(root.join("sub/deep/bottom.txt"), b"bottom").unwrap();
    root
}

#[test]
fn the_branch_lists_nested_files_with_their_path_from_the_root() {
    let root = tree("names");
    let mut names: Vec<String> = scan_branch(&root)
        .unwrap()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["sub/deep/bottom.txt", "sub/mid.txt", "top.txt"],
        "каталоги не в списке, подпись — путь от корня"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_branch_keeps_the_real_paths_so_rows_can_be_opened() {
    let root = tree("paths");
    let entries = scan_branch(&root).unwrap();
    let bottom = entries
        .iter()
        .find(|entry| entry.display() == "sub/deep/bottom.txt")
        .expect("вложенный файл есть в ветке");
    // Путь настоящий: по нему файл открывается, копируется и удаляется.
    assert!(bottom.path().ends_with(Path::new("sub/deep/bottom.txt")));
    assert!(bottom.path().is_file());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn the_branch_does_not_follow_directory_links() {
    let root = tree("links");
    // Ссылка на собственный родитель: без защиты обход замкнулся бы навсегда.
    std::os::unix::fs::symlink(&root, root.join("sub/loop")).unwrap();
    let entries = scan_branch(&root).unwrap();
    assert!(
        !entries.iter().any(|entry| entry.display().contains("loop/")),
        "по ссылке на каталог обход не идёт"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_file_is_not_a_branch() {
    let root = tree("notdir");
    assert!(scan_branch(&root.join("top.txt")).is_err());
    let _ = fs::remove_dir_all(&root);
}

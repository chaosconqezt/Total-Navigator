//! Правила меню и подписей клавиш — по исходникам, без окна.
//!
//! Два правила, за которые проект уже платил:
//!
//! 1. **Подпись клавиши не литерал.** Её берут из эффективной карты (`tn-core::keys`),
//!    иначе переназначение перестаёт доходить до окна, а подпись начинает врать.
//! 2. **Меню говорит правду о клавише.** У пункта-заглушки (`MenuEntry::Missing`)
//!    клавиша записана как в Total Commander и только из известного алфавита:
//!    `F1`–`F12`, `Ctrl+…`, `Alt+…`, `Shift+…` или пустая строка.
//!
//! Перенос формы из первой версии (`fm-ui/tests/menu_rules.rs`), правила — наши.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

/// Файлы окна, где подпись клавиши обязана приходить из карты.
/// `input.rs` строит строку привязки сам, `windows.rs` обрабатывает клавиши своих
/// окон (там нет карты команд) — они вне правила, и это записано, а не забыто.
const KEYMAP_ONLY: &[&str] = &["gui.rs", "view.rs", "roles.rs"];

/// Как выглядит литерал клавиши в этих файлах.
const LITERAL_KEY: &[&str] = &[
    "\"F1\"", "\"F2\"", "\"F3\"", "\"F4\"", "\"F5\"", "\"F6\"", "\"F7\"", "\"F8\"", "\"F9\"",
    "\"F10\"", "\"F11\"", "\"F12\"", "\"Ctrl+", "\"ctrl-", "\"Alt+", "\"alt-", "\"Shift+",
    "\"shift-",
];

fn ui_sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<PathBuf> = ui_sources_in(&root);
    files.sort();
    files
}

fn ui_sources_in(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root)
        .expect("каталог src")
        .map(|entry| entry.expect("запись каталога").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect()
}

#[test]
fn window_takes_key_labels_from_the_effective_keymap() {
    let mut violations = Vec::new();
    for path in ui_sources() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
        if !KEYMAP_ONLY.contains(&name) {
            continue;
        }
        let source = fs::read_to_string(&path).expect("исходник читается");
        for (index, line) in source.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for literal in LITERAL_KEY {
                if line.contains(literal) {
                    violations.push(format!("{name}:{}: литерал клавиши {literal}", index + 1));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Подпись клавиши взята литералом, а не из карты (`tn-core::keys`):\n{}\n\n\
         Клавиша в окне рисуется через `input::chord_text` и эффективную карту.",
        violations.join("\n")
    );
}

#[test]
fn menu_labels_do_not_smuggle_shortcuts_and_stubs_are_honest() {
    // Меню — данные (`tn-core/src/menu.rs`). Подпись пункта не содержит клавишу:
    // она едет отдельным полем. У заглушки клавиша записана явно и по алфавиту TC.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tn-core/src/menu.rs");
    let full = fs::read_to_string(&path).expect("menu.rs читается");
    // Правило — про данные меню, а не про ожидания его тестов: в `mod tests` подписи
    // собираются строками (`"… (Ctrl+R)"`) и клавишу в подписи не протаскивают.
    let source = full.split("#[cfg(test)]").next().unwrap_or(&full).to_string();
    let mut violations = Vec::new();
    let mut stubs = 0;

    for (index, line) in source.lines().enumerate() {
        let line_no = index + 1;
        if line.trim_start().starts_with("//") {
            continue;
        }
        // Смотрим только данные: `MenuEntry::Missing("подпись", "клавиша")`.
        // Разбор в `match` (`MenuEntry::Missing(label, key) => …`) — это код, не пункт.
        let Some(start) = line.find("MenuEntry::Missing(\"") else {
            continue;
        };
        stubs += 1;
        let rest = &line[start + "MenuEntry::Missing(".len()..];
        let Some((label, tail)) = rest.split_once("\", \"") else {
            violations.push(format!("menu.rs:{line_no}: заглушка без клавиши"));
            continue;
        };
        if !label.starts_with('"') {
            violations.push(format!("menu.rs:{line_no}: подпись заглушки не литерал"));
        }
        // Хвост строки бывает `""),` или `"")],`: берём всё до закрывающей кавычки.
        let key = tail.split('"').next().unwrap_or("").trim();
        let known = key.is_empty()
            || (1..=12).any(|n| key == format!("F{n}"))
            || ["Ctrl+", "Alt+", "Shift+", "Ctrl+Shift+"]
                .iter()
                .any(|prefix| key.starts_with(prefix));
        if !known {
            violations.push(format!(
                "menu.rs:{line_no}: клавиша заглушки «{key}» не из алфавита TC"
            ));
        }
    }

    // Подпись рабочего пункта приходит из `Command::title`, а не из строки с клавишей.
    for (index, line) in source.lines().enumerate() {
        if line.contains("MenuEntry::Missing(") || line.trim_start().starts_with("//") {
            continue;
        }
        for needle in [" F2\"", " F3\"", " F5\"", "Ctrl+", "Alt+"] {
            if line.trim_start().starts_with('"') && line.contains(needle) {
                violations.push(format!("menu.rs:{}: клавиша внутри подписи", index + 1));
            }
        }
    }

    assert!(stubs > 0, "заглушек не найдено — тест смотрит не туда");
    assert!(
        violations.is_empty(),
        "Меню врёт о клавишах:\n{}",
        violations.join("\n")
    );
}

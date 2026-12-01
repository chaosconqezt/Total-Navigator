//! Правила окна, которые проверяются по исходникам, а не глазами.
//!
//! Повод: «везде один кегль 13 px» и «шрифт из темы» держались на памяти ревьюера,
//! поэтому `text_size(px(...))` расползался по файлам, а `font_family` появлялся там,
//! где удобно. Тест читает `crates/tn-ui/src/*.rs` как текст и краснеет на первом же
//! нарушении: GPU для этого не нужен, значит правило работает в общем `cargo test`.
//!
//! Перенос формы из первой версии (`fm-ui/tests/ui_rules.rs`), правила — наши.

// Тест имеет право на `unwrap`/`expect`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

/// Так задавать размер текста нельзя нигде: это шкала темы, а не наш кегль.
const FORBIDDEN_ANYWHERE: &[(&str, &str)] = &[
    (".text_xs(", "иерархия темы: у нас один кегль, а не шкала"),
    (".text_sm(", "иерархия темы: у нас один кегль, а не шкала"),
    (".text_base(", "иерархия темы: у нас один кегль, а не шкала"),
    (".text_lg(", "иерархия темы: у нас один кегль, а не шкала"),
    (".text_xl(", "иерархия темы: у нас один кегль, а не шкала"),
    (".font(", "начертание задаёт тема, а не вьюха"),
    (".xsmall(", "контролы одного размера: произвольный size-override запрещён"),
    (".small(", "контролы одного размера: произвольный size-override запрещён"),
    (".compact(", "контролы одного размера: произвольный size-override запрещён"),
    (".medium(", "контролы одного размера: произвольный size-override запрещён"),
    (".large(", "контролы одного размера: произвольный size-override запрещён"),
    ("rems(", "размеры в rem зависят от темы: только px от константы"),
];

/// `text_size(...)` разрешён только в этих формах: константа окна или кегль,
/// посчитанный из кегля темы (окна просмотра и правки масштабируются).
const TEXT_SIZE_FORMS: &[&str] = &[
    "text_size(px(FONT_SIZE))",
    "text_size(px(CHROME_SIZE))",
    "text_size(text_size)",
];

/// Семейство шрифта берётся из темы: `theme.mono_font_family`, а не литерал.
const FONT_FAMILY_FORMS: &[&str] = &[".font_family(mono)", ".font_family(MONO_FAMILY)"];

fn sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<PathBuf> = fs::read_dir(&root)
        .expect("каталог src")
        .map(|entry| entry.expect("запись каталога").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    files.sort();
    assert!(files.len() >= 5, "исходники tn-ui не найдены: {}", root.display());
    files
}

#[test]
fn one_size_and_one_family_for_the_whole_window() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut violations: Vec<String> = Vec::new();

    for path in sources() {
        let name = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let source = fs::read_to_string(&path).expect("исходник читается");
        for (index, line) in source.lines().enumerate() {
            let at = format!("{name}:{}", index + 1);
            // Комментарий — это объяснение правила, а не его нарушение: строки
            // `//`, `///`, `//!` не проверяются (в `roles.rs` и `gui.rs` они как раз
            // рассказывают, почему `text_sm` не используется).
            if line.trim_start().starts_with("//") {
                continue;
            }
            for (needle, reason) in FORBIDDEN_ANYWHERE {
                if line.contains(needle) {
                    violations.push(format!("{at}: `{needle}` — {reason}"));
                }
            }
            // `text_size` — только известные формы; всё прочее это «свой» кегль.
            if line.contains("text_size(")
                && !TEXT_SIZE_FORMS.iter().any(|form| line.contains(form))
                && !line.contains("fn text_size")
                && !line.contains(".text_size(text_size_row)")
            {
                violations.push(format!(
                    "{at}: `text_size(` не из формы {TEXT_SIZE_FORMS:?} — кегль один (13 px)"
                ));
            }
            if line.contains(".font_family(")
                && !FONT_FAMILY_FORMS.iter().any(|form| line.contains(form))
            {
                violations.push(format!(
                    "{at}: `.font_family(` не из темы — семейство берётся у `gpui-kit-theme`"
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Нарушения правила «один кегль, шрифт из темы»:\n{}\n\n\
         Кегль окна — `FONT_SIZE`/`CHROME_SIZE`, кегль окон просмотра и правки считается от\n\
         моноширинного кегля темы; `text_sm`/`small`/`font` не используются.",
        violations.join("\n")
    );
}

#[test]
fn the_offscreen_window_keeps_the_monospaced_family() {
    // Окна просмотра и правки обязаны быть моноширинными: иначе колонки номеров
    // строк «плывут». Проверяем, что шрифт там берётся у темы, а не литералом.
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("windows.rs");
    let source = fs::read_to_string(&path).expect("windows.rs читается");
    assert!(
        source.contains("theme.mono_font_family") || source.contains("mono_font_family"),
        "окна F3/F4 больше не берут моноширинное семейство у темы"
    );
}

#[test]
fn a_mark_is_only_the_name_colour() {
    // У отметки нет ни заливки, ни полоски слева — только цвет имени (акцент темы).
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("gui.rs");
    let source = fs::read_to_string(&path).expect("gui.rs читается");
    assert!(
        !source.contains(".bg(fade(palette.mark"),
        "отмеченная строка снова заливается: отметка — только цвет имени"
    );
    assert!(
        !source.contains("border_color(palette.mark)"),
        "у отметки снова появилась полоска слева: отметка — только цвет имени"
    );
    assert!(
        source.contains("NameColor::Marked => palette.accent"),
        "имя отмеченной строки должно брать цвет акцента"
    );
}

#[test]
fn the_cursor_is_a_tint_not_a_slab() {
    // Сплошной акцент под курсором съедал цвета имён; рамка слева сдвигала
    // таблицу. Курсор — тент акцента (активный) или нейтраль (пассивный), без рамки.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("gui.rs");
    let source = fs::read_to_string(&path).expect("gui.rs читается");
    for slab in [
        "row_div = row_div.bg(palette.accent)",
        "cell = cell.bg(palette.accent)",
        "row_div.bg(color)",
        "cell.bg(color)",
    ] {
        assert!(
            !source.contains(slab),
            "курсор снова заливается сплошным акцентом (`{slab}`): это тент `fade(accent, CURSOR_FILL)`"
        );
    }
    assert!(
        source.contains("fade(palette.accent, CURSOR_FILL)")
            && source.contains("fade(palette.text, CURSOR_FILL_IDLE)"),
        "фон курсора должен быть тентом акцента (активный) и нейтралью (пассивный)"
    );
}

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

/// Семейный язык и семейная палитра: английских подписей кнопок и литералов цвета
/// в интерфейсе нет.
///
/// Правило из `docs/UI.md` §1 (цвета — из темы, I15) и §12 (подписи русские).
/// Проверка механическая: подпись `Ok`/`Apply` — это английская кнопка, а `"#1e1e2e"`
/// — вторая палитра, которая переживёт смену темы и останется чужой.
#[test]
fn the_family_language_and_the_family_palette_are_the_only_ones() {
    const ENGLISH_LABELS: &[&str] = &[
        "\"Ok\"",
        "\"OK\"",
        "\"Apply\"",
        "\"Cancel\"",
        "\"Close\"",
        "\"Save\"",
        "\"Help\"",
    ];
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
            // Комментарий — объяснение правила, а не его нарушение.
            if line.trim_start().starts_with("//") {
                continue;
            }
            let at = format!("{name}:{}", index + 1);
            for label in ENGLISH_LABELS {
                if line.contains(label) {
                    violations.push(format!("{at}: английская подпись {label} — UI.md §12"));
                }
            }
            if looks_like_hex_colour(line) {
                violations.push(format!(
                    "{at}: литерал цвета в строке — палитра берётся из темы (I15, UI.md §1)"
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Нарушения языка и палитры (docs/UI.md §1, §12):\n{}",
        violations.join("\n")
    );
}

/// Есть ли в строке строковый литерал вида `"#1e1e2e"` (3, 4, 6 или 8 hex-цифр
/// после решётки) — то есть цвет, заданный литералом, а не палитрой темы.
fn looks_like_hex_colour(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index + 4 < bytes.len() {
        if bytes[index] == b'"' && bytes[index + 1] == b'#' {
            let digits = bytes[index + 2..]
                .iter()
                .take_while(|byte| byte.is_ascii_hexdigit())
                .count();
            if matches!(digits, 3 | 4 | 6 | 8) {
                return true;
            }
        }
        index += 1;
    }
    false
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

/// Кусок исходника между двумя маркерами: правила ниже смотрят на одну функцию,
/// а не на файл целиком — иначе `h_full()` в панели списка считался бы меню.
fn slice(source: &str, from: &str, to: &str) -> String {
    let start = source.find(from).unwrap_or_else(|| panic!("нет `{from}`"));
    let rest = &source[start..];
    let end = rest.find(to).unwrap_or_else(|| panic!("нет `{to}`"));
    rest[..end].to_string()
}

#[test]
fn the_menu_lives_on_the_panel_grid() {
    // Живой скриншот (007b): «меню ужасное, расстояние между пунктами очень
    // большое; панель меню рендерится всегда огромная». Обе вещи были заданы
    // числами в коде: у строки `py_1()`, у панели `h_full()` и `min_w(полокна)`.
    let source = |file: &str| {
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file))
            .unwrap_or_else(|_| panic!("{file} читается"))
    };
    let gui = source("gui.rs");

    // Полосу разделов и раскрывашку рисует один компонент на весь проект (`dropdown.rs`):
    // меню панелей и меню окон `F3`/`F4`. Правила сетки — на нём.
    let dropdown = source("dropdown.rs");
    assert!(
        dropdown.contains(".h(px(ROW_HEIGHT))"),
        "строка меню должна быть высотой со строку панели (`h(px(ROW_HEIGHT))`)"
    );
    // Именно вызов, иначе правило срабатывает на комментарий, где `h_full()`
    // вспомянут как то, что убрали.
    assert!(
        !dropdown.contains(".h_full()"),
        "панель меню снова растягивается на всё окно: высота — по содержимому"
    );
    assert!(
        dropdown.contains(".min_w(px(MENU_MIN_WIDTH))"),
        "ширина меню задаётся MENU_MIN_WIDTH, а не полотном окна"
    );
    assert!(
        dropdown.contains(".absolute()"),
        "раскрывашка — плавающий слой поверх содержимого, а не строка в потоке"
    );
    assert!(
        dropdown.contains(".h(px(MENU_BAR_HEIGHT))"),
        "полоса меню — фиксированной высоты `MENU_BAR_HEIGHT`"
    );

    // Меню панелей: позиция и ширина — из констант полосы меню.
    let panel = slice(&gui, "fn menu_panel(", "fn menu_bar(");
    assert!(
        panel.contains("dropdown("),
        "меню панелей должно рисоваться общим компонентом `dropdown`"
    );
    assert!(
        panel.contains("MENU_MIN_WIDTH") && panel.contains("MENU_BAR_HEIGHT"),
        "ширина — MENU_MIN_WIDTH, верх — ровно под полосой меню (MENU_BAR_HEIGHT)"
    );
    assert!(
        !panel.contains(".h_full()"),
        "панель меню снова растягивается на всё окно: высота — по содержимому"
    );

    let bar = slice(&gui, "fn menu_bar(", "fn dialog_panel(");
    assert!(
        bar.contains("menu_bar("),
        "полоса меню панелей должна рисоваться общим компонентом `dropdown::menu_bar`"
    );
}

#[test]
fn the_window_menus_are_the_same_dropdown_as_the_panels() {
    // Скриншот с живой машины: «у вьюера не меню, просто подписи в топ-баре одной
    // строкой. Меню должно быть как в TN, один компонент на весь проект». Окна
    // `F3`/`F4` рисуют и полосу разделов (`menu_bar`), и раскрывашку (`dropdown`)
    // тем же модулем `dropdown.rs`, что и панели, а строки берут из модели.
    let source = |file: &str| {
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file))
            .unwrap_or_else(|_| panic!("{file} читается"))
    };
    let windows = source("windows.rs");
    assert!(
        windows.contains("use crate::dropdown::{dropdown, menu_bar};"),
        "окна должны рисовать полосу и раскрывашку общим модулем `dropdown`"
    );
    assert!(
        windows.contains("shell.window_menu_lines(kind)"),
        "строки меню окна — из модели (`MenuLine`), а не из своей вёрстки"
    );
    assert!(
        !windows.contains("items: Vec<gpui_kit::Div>") && !windows.contains("fn window_menu_bar("),
        "окно снова собирает свою полосу меню вместо общего компонента"
    );
    // Одна сборка на оба окна: одно определение (`fn window_menu<`) и два вызова (`F3` и `F4`).
    assert_eq!(
        windows.matches("fn window_menu<").count(),
        1,
        "меню окна определяется один раз"
    );
    assert_eq!(
        windows.matches("window_menu(").count(),
        2,
        "меню окна вызывается ровно из просмотра и из правки"
    );
    assert!(
        windows.contains("menu_open") && windows.contains(".child(menu_bar)"),
        "полоса разделов — в потоке, раскрывашка — поверх содержимого"
    );
}

#[test]
fn the_pointer_stays_an_arrow() {
    // Решение человека (02.12): «только стрелка, палец только на ссылках, а у нас
    // не браузер». Рука обещает переход, которого не будет; в окнах менеджера
    // файлов ссылок нет вовсе, поэтому `cursor_pointer` не ставится нигде.
    for path in sources() {
        let source = fs::read_to_string(&path).expect("исходник окна читается");
        assert!(
            !source.contains("cursor_pointer"),
            "в `{}` снова курсор-рука: у нас стрелка, рука — только на ссылках",
            path.display()
        );
    }
}

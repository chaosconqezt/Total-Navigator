//! Правила окна, которые проверяются по исходникам, а не глазами.
//!
//! Тест читает `crates/tn-ui/src/*.rs` как текст и краснеет на первом же нарушении:
//! GPU для этого не нужен, значит правило работает в общем `cargo test`.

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
    "text_size(px(text_size.as_f32() * scale))",
];

/// Семейство шрифта берётся из темы: `theme.mono_font_family`, а не литерал.
const FONT_FAMILY_FORMS: &[&str] = &[".font_family(mono)", ".font_family(MONO_FAMILY)"];

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("src") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn read_windows() -> String {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/windows");
    ["mod.rs", "viewer.rs", "editor.rs"]
        .into_iter()
        .map(|f| fs::read_to_string(base.join(f)).expect("windows/*.rs"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<PathBuf> = Vec::new();
    collect_rs(&root, &mut files);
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
            .to_string().replace('\\', "/");
        let source = fs::read_to_string(&path).expect("исходник читается");
        for (index, line) in source.lines().enumerate() {
            let at = format!("{name}:{}", index + 1);
            // Комментарий — это объяснение правила, а не его нарушение: строки
            // `//`, `///`, `//!` не проверяются (в `roles.rs` и `gui/mod.rs` они как раз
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
            .to_string().replace('\\', "/");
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
fn a_mark_is_only_the_name_colour_without_a_strip() {
    // Отметка — только цвет имени (`RowLook::name_foreground`), без левой полоски: по требованию
    // владельца — никакого маркера слева (раньше была полоска `MARK_BAR` в слоте `MARK_SLOT`).
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("gui/mod.rs");
    let source = fs::read_to_string(&path).expect("gui/mod.rs читается");
    assert!(
        !source.contains(".bg(fade(palette.mark"),
        "отмеченная строка снова заливается: отметка — имя и полоска, без заливки"
    );
    assert!(
        !source.contains("border_color(palette.mark)"),
        "у отметки снова появилась рамка слева вместо полоски в слоте"
    );
    assert!(
        !source.contains("MARK_BAR") && !source.contains("MARK_SLOT"),
        "маркер слева убран по требованию владельца — никаких MARK_BAR/MARK_SLOT"
    );
    assert!(
        source.contains("list::row_name_foreground(look, &palette)"),
        "имя отмеченной строки берёт цвет из `gpui_kit_theme::list::row_name_foreground`, а не из литерала"
    );
}

#[test]
fn the_cursor_is_the_theme_row_look_not_a_manual_slab() {
    // Курсор — роль `gpui_kit_theme::list`: заливка и текст приходят из темы, а не собираются
    // в вьюхе из акцента и прозрачности. Фокус панели показывает подчёркивание шапки.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("gui/mod.rs");
    let source = fs::read_to_string(&path).expect("gui/mod.rs читается");
    for slab in [
        "row_div = row_div.bg(palette.accent)",
        "cell = cell.bg(palette.accent)",
        "row_div.bg(color)",
        "cell.bg(color)",
        "fade(bg, 0.35)",
    ] {
        assert!(
            !source.contains(slab),
            "курсор снова заливается вручную (`{slab}`): это роль `gpui_kit_theme::list`"
        );
    }
    assert!(
        source.contains("list::row_background(look, &palette)") && source.contains("RowLook {"),
        "фон и текст курсора обязаны приходить из `gpui_kit_theme::list`"
    );
    assert!(
        source.contains("pane_header_underline(&palette)"),
        "фокус панели — подчёркивание шапки `PANE_UNDERLINE`"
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
    let gui = source("gui/mod.rs");

    // Полосу разделов и раскрывашку рисует один компонент из `gpui_kit_theme::menu`,
    // а `dropdown.rs` служит тонким адаптером `MenuLine -> DropdownItem`.
    let dropdown = source("dropdown.rs");
    assert!(
        dropdown.contains("gpui_kit_theme::menu")
            && dropdown.contains("theme_menu::menu_bar(")
            && dropdown.contains("theme_menu::dropdown(")
            && dropdown.contains("dropdown_layer"),
        "`dropdown.rs` обязан делегировать рендер и подложку в `gpui_kit_theme::menu`"
    );
    assert!(
        !dropdown.contains("div()"),
        "`dropdown.rs` не должен собирать собственную вёрстку вместо `gpui_kit_theme::menu`"
    );
    // Меню панелей: позиция и ширина — из констант полосы меню.
    let panel = slice(&gui, "fn main_menu_panel(", "fn context_menu_panel(");
    assert!(
        panel.contains("dropdown("),
        "меню панелей должно рисоваться общим компонентом `dropdown`"
    );
    assert!(
        panel.contains("MENU_MIN_WIDTH") && panel.contains("TITLE_BAR_HEIGHT"),
        "ширина — MENU_MIN_WIDTH, верх — ровно под полосой заголовка (`TITLE_BAR_HEIGHT`)"
    );
    assert!(
        !panel.contains(".h_full()"),
        "панель меню снова растягивается на всё окно: высота — по содержимому"
    );

    let bar = slice(&gui, "fn menu_bar(", "fn path_completions(");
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
    let windows = [source("windows/mod.rs"), source("windows/viewer.rs"), source("windows/editor.rs")].join("\n");
    assert!(
        windows.contains("use crate::dropdown::{dropdown, dropdown_height, dropdown_layer, dropdown_row_px, menu_bar};"),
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
        windows.contains("let menu_open = shown.then")
            && windows.contains("(bar, menu_open)")
            && windows.matches("menu_bar_visible.then(|| menu_bar.into_any_element())").count() == 2
            && windows.contains(".children(menu_open)"),
        "полоса разделов — в полосе заголовка, раскрывашка — поверх содержимого"
    );
}

#[test]
fn the_title_bar_uses_the_theme_path() {
    // свой заголовок — только путём темы. `TitleBar::window_options()`
    // выключает нативную рамку и рисует одну полосу; ручной `style_title_bar`
    // оставил бы вторую (или спорил бы с ней на WSL), а свой набор подписей
    // меню разошёлся бы с протоколом.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |file: &str| {
        fs::read_to_string(root.join(file)).unwrap_or_else(|_| panic!("{file} читается"))
    };
    let main = read("../tn-app/src/main.rs");
    let windows = read("src/windows/mod.rs");
    assert!(
        main.contains("TitleBar::title_bar_options()") && main.contains("..TitleBar::window_options()"),
        "главное окно обязано собирать `WindowOptions` как стенд темы: `title_bar_options()` и `..TitleBar::window_options()`"
    );
    assert!(
        windows.contains("TitleBar::title_bar_options()") && windows.contains("..TitleBar::window_options()"),
        "окна `F3`/`F4` обязаны идти тем же путём `TitleBar::window_options()`"
    );
    let titlebar = read("src/titlebar.rs");
    assert!(
        titlebar.contains("gpui_kit_theme::title_bar"),
        "полоса заголовка должна приходить из `gpui-kit-theme`, а не собираться в TN"
    );
    assert!(
        !titlebar.contains("window_control_area") && !titlebar.contains("start_window_move"),
        "в TN снова своё перетаскивание: им владеет `gpui_kit::component::TitleBar` из theme-kit"
    );
    for file in ["../tn-app/src/main.rs", "src/windows/viewer.rs", "src/windows/editor.rs"] {
        assert!(
            !read(file).contains("style_title_bar"),
            "`{file}` снова правит нативный заголовок руками — это делает `TitleBar::window_options()`"
        );
    }
    let gui = read("src/gui/mod.rs");
    assert!(
        gui.contains("menu_view()") && gui.contains("self.shell.menu()"),
        "меню главного окна — из модели (`menu_view` + `Shell::menu`), а не локальный `open_menu`"
    );
}

/// Кнопки, чекбоксы, поля и диалоги — строго из `gpui-kit` и `gpui-kit-theme`.
///
/// Скриншот с живой машины (`/home/user/uploads/image-7.png`): в окне свойств галочки были
/// нарисованы символами протокола `> [ ]` / `[x]`, дата без рамки поля ввода, шапки и
/// затемнения `overlay` не было, а кнопки «Применить»/«Отмена» собирались голыми `div`-ами.
/// Тест сторожит три вещи одновременно:
/// 1) все кнопки идут через `gpui_kit_theme::controls` (`dialog_button`, `icon_button`,
///    `toolbar_button`, `text_button`), все галочки — через `Checkbox::new(...)`, все диалоги —
///    через `dialog.rs` и общий каркас `gpui_kit_theme::dialog` (`header`, `card`, `footer`);
/// 2) нигде в `crates/tn-ui/src/*.rs` нет символьных суррогатов TUI (`.glyph()`, `"[ ]"`,
///    `"[x]"`, `"[-]"`, `if cursor { ">" }`), литеральных скруглений `.rounded(px(число))` и
///    самодельных `div`-кнопок (`chrome_action`, `chrome_toggle`, `let button = div(`);
/// 3) число сырых `.on_mouse_down(` в каждом файле жёстко ограничено только строками списков и
///    холстом текста — любая попытка слепить кликабельный `div` вместо `Button`/`Checkbox`
///    немедленно краснит сборку.
/// Рамка окна и шов под капшеном — темы, а не вьюхи.
///
/// Рамку окна рисует Windows: тема пинит её в `DWMWA_BORDER_COLOR` ролью
/// `window_border`, один пиксель по реальному контуру, включая дуги. Своя
/// клиентская рамка ложится второй поверх системной, а на скруглениях её
/// срезает клип — окно получает «жирный» край без углов.
///
/// Линию под полосой заголовка рисует сама полоса из `gpui-kit-theme`
/// (`border_b_1` в роли `border`): своя линия в баре даёт две подряд и
/// расходится с `F3`/`F4`, где шапка идёт сразу за капшеном.
///
/// Проверяется по исходникам: `window_border` в TN не встречается нигде, а у
/// полосы инструментов главного окна нет своей верхней линии.
#[test]
fn the_window_frame_and_the_seam_under_the_caption_are_the_themes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut violations: Vec<String> = Vec::new();
    for path in sources() {
        let name = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string()
            .replace('\\', "/");
        let source = fs::read_to_string(&path).expect("исходник читается");
        for (index, line) in source.lines().enumerate() {
            // Комментарий объясняет правило, а не нарушает его.
            if line.trim_start().starts_with("//") {
                continue;
            }
            if line.contains("window_border") {
                violations.push(format!(
                    "{name}:{}: своя рамка окна — её рисует ОС, роль `window_border` живёт в теме",
                    index + 1
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Рамка окна снова в вьюхе (UI.md §1):\n{}",
        violations.join("\n")
    );

    let gui = fs::read_to_string(root.join("gui/mod.rs")).expect("gui/mod.rs читается");
    assert!(
        !fn_body(&gui, "fn toolbar(").contains("border_t_1()"),
        "у полосы инструментов снова своя линия под капшеном: её рисует полоса заголовка из темы"
    );
}

#[test]
fn dialogs_controls_and_buttons_come_strictly_from_gpui_kit_and_theme() {
    const FORBIDDEN_SURROGATES: &[(&str, &str)] = &[
        (".glyph()", "глифы `[x]`/`[ ]` принадлежат текстовому протоколу, в GUI — `Checkbox`"),
        ("\"[ ]\"", "символьная галочка TUI вместо `Checkbox` из `gpui-kit`"),
        ("\"[x]\"", "символьная галочка TUI вместо `Checkbox` из `gpui-kit`"),
        ("\"[-]\"", "символьная галочка TUI вместо `Checkbox::indeterminate`"),
        ("if cursor { \">\" }", "текстовый маркер курсора `>` вместо подсветки строки темы"),
        ("fn chrome_action(", "самодельная `div`-кнопка шапки вместо `dialog_button`"),
        ("fn chrome_toggle(", "самодельный `div`-тумблер шапки вместо `toolbar_button`"),
        ("fn dialog_body(", "ручная вёрстка диалога мимо `dialog.rs`"),
        ("fn dialog_overlay(", "ручная карточка диалога мимо `dialog.rs`"),
        ("fn centered_dialog(", "центровка диалога без `theme.overlay` мимо `dialog.rs`"),
        ("fn overlay(", "угловая плашка `top(24)/left(24)` вместо модального слоя темы"),
        ("let button = div(", "самодельная кнопка из `div()` вместо `gpui_kit::Button`"),
        ("let mut button = div(", "самодельная кнопка из `div()` вместо `gpui_kit::Button`"),
    ];

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let read = |file: &str| -> String {
        fs::read_to_string(root.join(file)).unwrap_or_else(|_| panic!("{file} читается"))
    };

    let dialog = read("dialog.rs");
    for required in [
        "use gpui_kit_theme::controls::{",
        "caret(",
        "frameless_input(",
        "use gpui_kit_theme::dialog as theme_dialog",
        "dialog_button(",
        "icon_button(",
        "field_frame(",
        "theme_dialog::header(",
        "theme_dialog::card(",
        "theme_dialog::window_card(",
        "theme_dialog::shell_layer(",
        "theme_dialog::footer(",
        "DIALOG_WIDTH",
        "Checkbox::new(",
        ".indeterminate(",
        ".primary()",
        ".outline()",
        ".danger()",
        ".disabled(",
    ] {
        assert!(
            dialog.contains(required),
            "`dialog.rs` обязан использовать `{required}` из `gpui-kit` / `gpui-kit-theme`"
        );
    }

    let gui = read("gui/mod.rs");
    let windows = [read("windows/mod.rs"), read("windows/viewer.rs"), read("windows/editor.rs")].join("\n");
    assert!(
        gui.contains("dialog_layer(")
            && gui.contains("icon_button(")
            && gui.contains("text_button(")
            && gui.contains("bar_flex_button("),
        "`gui/mod.rs` обязан рендерить диалоги через `dialog_layer` и кнопки через `gpui_kit_theme::controls`"
    );
    assert!(
        windows.contains("dialog_layer(") && windows.contains("dialog_button("),
        "окна `windows/` обязаны рендерить диалоги через `dialog_layer` и кнопки через `dialog_button`"
    );

    let mut violations: Vec<String> = Vec::new();
    for path in sources() {
        let name = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string().replace('\\', "/");
        let source = fs::read_to_string(&path).expect("исходник читается");
        let mut mouse_downs = 0usize;

        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            let at = format!("{name}:{}", index + 1);
            for (needle, reason) in FORBIDDEN_SURROGATES {
                if line.contains(needle) {
                    violations.push(format!("{at}: `{needle}` — {reason}"));
                }
            }
            if line.contains("Button::new(") {
                violations.push(format!(
                    "{at}: прямой `Button::new(` — используйте `gpui_kit_theme::controls` (`dialog_button` / `icon_button` / `toolbar_button` / `text_button`)"
                ));
            }
            if has_numeric_px_radius(line) {
                violations.push(format!(
                    "{at}: числовой радиус `.rounded(px(...))` — берите `theme.radius` / `theme.radius_lg` / `RADIUS_*`"
                ));
            }
            mouse_downs += line.matches(".on_mouse_down(").count();
        }

        // Разрешённые `.on_mouse_down(` — только строки списков и холст текста (даже F1..F10 — `Button`).
        let allowed_mouse_downs = match name.as_str() {
            "dialog.rs" => 4,   // фокус поля формы, строки Pick/Outline, строки сравнения и поля даты
            "dropdown.rs" => 0, // вся интерактивность уехала в `gpui_kit_theme::menu`
            // Список файлов, трек прокрутки, заголовки колонок и разделитель панелей.
            // Заголовки — семантические столбцы, разделитель — ручка размера; кнопок из div нет.
            "gui/mod.rs" => 5,
            // Холсты текста: строки редактора, строки просмотра (выделение мышью 1x/2x/3x
            // в `F3`), строка палитры HEX-цветов, общий трек F3/F4 и строка
            // колонки оглавления — это список заголовков, а не кнопка: она
            // ведёт окно на строку той же дверью модели, что `view goto`.
            "windows/mod.rs" | "windows/viewer.rs" | "windows/editor.rs" => 5,
            // Заголовок окна: перетаскивание (левая/правая кнопка) и три зоны
            // `window_control_area` (Min/Max/Close) — это зоны окна, а не `Button`.
            "titlebar.rs" => 5,
            _ => 0,
        };
        if mouse_downs > allowed_mouse_downs {
            violations.push(format!(
                "{name}: `.on_mouse_down(` встретился {mouse_downs} раз (разрешено не более {allowed_mouse_downs}) — кнопки и галочки делаются компонентами `Button`/`Checkbox`, а не `div`"
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "Нелегитимные UI-объекты мимо `gpui-kit` и `gpui-kit-theme`:\n{}",
        violations.join("\n")
    );
}

/// Проверяет, есть ли в строке литеральное скругление вида `.rounded(px(4.))`.
fn has_numeric_px_radius(line: &str) -> bool {
    let Some(pos) = line.find(".rounded(px(") else {
        return false;
    };
    line[pos + ".rounded(px(".len()..]
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_digit())
}

#[test]
fn child_windows_center_on_parent_not_primary_display() {
    // `../gpui-kit-theme/skills/ui/SKILL.md` §5: отдельные окна `F3`/`F4` открываются строго над
    // родительским окном на его мониторе через `ParentWindow` и `gpui_kit_theme::window::child_placement`,
    // а не `Bounds::centered(None, …)` посередине основного монитора системы.
    for path in sources() {
        let source = fs::read_to_string(&path).expect("исходник окна читается");
        assert!(
            !source.contains("Bounds::centered(\n            None")
                && !source.contains("Bounds::centered(None"),
            "в `{}` дочернее окно центрируется по основному монитору (`Bounds::centered(None, …)`), а не по родителю",
            path.display()
        );
    }
    let windows = read_windows();
    assert!(
        windows.contains("child_placement(") && windows.contains("ParentWindow"),
        "окна `windows/` обязаны считать место `F3`/`F4` через `gpui_kit_theme::window::child_placement` и `ParentWindow`"
    );
}

/// Вырезает тело функции `fn <name>` от открывающей `{` до парной закрывающей `}`.
fn fn_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("не найдена сигнатура `{signature}`"));
    let rest = &source[start..];
    let open = rest
        .find('{')
        .unwrap_or_else(|| panic!("у `{signature}` нет тела"));
    let mut depth = 0usize;
    for (offset, ch) in rest[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[open..=open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("незакрытое тело функции `{signature}`");
}

/// Все кнопки — штатные контролы семейного кита:
/// - диалоговые кнопки — `gpui_kit_theme::controls::dialog_button` (одна ширина, центр, обрезка);
/// - иконочные — `icon_button` (квадрат `TOOLBAR_CONTROL`);
/// - вкладки — `text_button(...).flex_none()`, тумблеры — `toolbar_button`;
/// - `.flex_1()` разрешён исключительно кнопкам нижней панели функциональных клавиш `F1..F10`
///   (`gpui_kit_theme::controls::bar_flex_button` на `fbar-*` в `gui/mod.rs`).
#[test]
fn all_buttons_have_strict_fixed_equal_width_centered_label_and_never_expand() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let dialog = fs::read_to_string(root.join("dialog.rs")).expect("dialog.rs читается");

    // 1. В `dialog.rs` нет прямого `Button::new(` и локальных обёрток над кнопками.
    assert!(
        !dialog.contains("Button::new("),
        "`dialog.rs` снова собирает `Button::new(` руками; используйте `gpui_kit_theme::controls`"
    );
    for local in [
        "pub(crate) fn theme_button(",
        "pub(crate) fn theme_icon_button(",
        "pub(crate) fn theme_tab_button(",
        "pub(crate) fn theme_toggle_button(",
        "pub(crate) fn theme_flex_button(",
    ] {
        assert!(
            !dialog.contains(local),
            "локальный дубль `{local}` вернулся; его роль уже выполняет `gpui_kit_theme::controls`"
        );
    }

    // 2. Кнопки подвала диалога строятся строго через фиксированный `dialog_button`.
    assert!(
        dialog.contains("dialog_button(") && dialog.contains("dialog-choice-{}"),
        "все кнопки диалогов (`dialog-choice-*`) обязаны строиться через `dialog_button`"
    );

    const WIDTH_OR_ALIGN_OVERRIDES: &[&str] = &[
        ".w(",
        ".min_w(",
        ".max_w(",
        ".w_full(",
        ".size_full(",
        ".flex_1(",
        ".flex_auto(",
        ".flex_grow(",
        ".justify_start(",
        ".justify_end(",
        ".justify_between(",
    ];

    let mut flex_usages: Vec<String> = Vec::new();
    for path in sources() {
        let name = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string().replace('\\', "/");
        let source = fs::read_to_string(&path).expect("исходник читается");

        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with("use ") {
                continue;
            }
            if line.contains("bar_flex_button(") && !trimmed.starts_with("pub(crate) fn ") {
                flex_usages.push(format!("{name}:{}: {}", index + 1, trimmed));
            }
        }

        // Проверяем цепочки вызовов на каждом месте использования `dialog_button(` и
        // `icon_button(`: ни один вызывающий код не имеет права переопределить ширину,
        // flex или выравнивание отдельной кнопки.
        for ctor in ["dialog_button(", "icon_button("] {
            let mut search_from = 0usize;
            while let Some(rel) = source[search_from..].find(ctor) {
                let pos = search_from + rel;
                search_from = pos + ctor.len();
                let line_start = source[..pos].rfind('\n').map_or(0, |n| n + 1);
                let prefix = source[line_start..pos].trim_start();
                if prefix.starts_with("//")
                    || prefix.starts_with("pub(crate) fn ")
                    || prefix.starts_with("use ")
                {
                    continue;
                }
                // Цепочка билдера кнопки заканчивается `;` либо концом родительского `.child(...)`.
                let tail = &source[pos..];
                let end = tail.find(';').unwrap_or(tail.len().min(600)).min(600);
                // Граница окна — в байтах, но срез строки не должен разрезать UTF-8.
                let mut end = end;
                while !tail.is_char_boundary(end) { end -= 1; }
                let snippet = &tail[..end];
                for bad in WIDTH_OR_ALIGN_OVERRIDES {
                    assert!(
                        !snippet.contains(bad),
                        "в `{name}` вызов `{ctor}` переопределяет геометрию/выравнивание через `{bad}` — все кнопки обязаны оставаться строго одной ширины с текстом по центру:\n{snippet}"
                    );
                }
            }
        }
    }

    assert_eq!(
        flex_usages.len(),
        1,
        "`bar_flex_button` разрешён ровно в одном месте (нижняя панель F1..F10), найдено: {flex_usages:?}"
    );
    assert!(
        flex_usages[0].starts_with("gui/mod.rs:") && flex_usages[0].contains("fbar-"),
        "`bar_flex_button` разрешён только для нижней панели `fbar-*` в `gui/mod.rs`, найдено: {}",
        flex_usages[0]
    );
}

#[test]
fn quick_view_is_drawn_inside_the_inactive_pane_and_not_as_a_third_column() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gui/mod.rs");
    let source = fs::read_to_string(&path).expect("исходник окна читается");

    let start = source.find("let panes = if layout.hide_inactive").expect("раскладка панелей");
    let end = source[start..]
        .find("let menu = self.menu_bar")
        .map(|offset| start + offset)
        .expect("конец раскладки панелей");
    let panes = &source[start..end];
    assert!(
        !panes.contains("quick_element"),
        "быстрый просмотр не третья колонка: он живёт внутри панели"
    );
    assert!(
        source.contains("crate::view::quick_pane(self.shell.active())"),
        "панель быстрого просмотра выбирает модель, а не порядок отрисовки"
    );
    assert!(
        source.contains("if quick_here"),
        "содержимое панели подменяется быстрым просмотром по одному признаку"
    );
}

/// иконочная кнопка — квадрат 32 px на всё приложение, и у каждой кнопки тулбара и
/// закрытия диалога есть подсказка «название (клавиша)» **из модели**, а не из литерала в окне.
///
/// Почему тест читает исходник, а не проверяет отрисовку: размер и текст подсказки — это
/// договор между `dialog.rs` (одна константа), `gui/mod.rs`/`windows/` (одна дверь `menu::tooltip`)
/// и картой клавиш; расходится он ровно на строке, а не в пикселях. Сам текст подсказки с
/// переназначением клавиши проверяет `tn-core` (`menu::tests::a_tooltip_is_the_title_and_the_key…`),
/// потому что подсказка обязана быть проверяемой без окна.
#[test]
fn icon_buttons_use_theme_control_size_and_every_toolbar_button_carries_a_model_tooltip() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let read = |file: &str| -> String {
        fs::read_to_string(root.join(file)).unwrap_or_else(|_| panic!("{file} читается"))
    };

    // 1. Один размер — один контрол кита: `icon_button` держит `TOOLBAR_CONTROL`.
    let dialog = read("dialog.rs");
    assert!(
        dialog.contains("use gpui_kit_theme::controls::")
            && dialog.contains("icon_button(")
            && !dialog.contains("pub(crate) fn theme_icon_button("),
        "иконочная кнопка приходит из `gpui_kit_theme::controls::icon_button`, а не живёт своей обёрткой"
    );

    // 2. Тулбар: штатные иконочные кнопки, высота полосы — из той же сетки, подсказка из модели.
    let gui = read("gui/mod.rs");
    let toolbar = fn_body(&gui, "fn toolbar(&self");
    assert!(
        toolbar.contains("icon_button("),
        "тулбар рисуется штатными иконочными кнопками темы, а не `div`-ами"
    );
    assert!(
        toolbar.contains("menu::tooltip(") && toolbar.contains("menu::title("),
        "подсказка тулбара собирается из модели: `menu::tooltip(menu::title(...), …)`"
    );
    assert!(
        toolbar.contains("shortcut_label("),
        "клавиша в подсказке — из эффективной карты, а не литералом"
    );
    assert!(
        !toolbar.contains("\"F5\"") && !toolbar.contains("\"Ctrl+"),
        "в тулбаре не должно быть клавиш, написанных строкой"
    );
    assert!(
        gui.contains("fn toolbar_px(") && gui.contains("BAND_HEIGHT"),
        "высота полосы тулбара считается из токена `BAND_HEIGHT`, а не литералом"
    );

    // 3. Закрытие диалога — та же кнопка 32 px и та же дверь подсказки.
    let header = fn_body(&dialog, "fn header_bar<");
    assert!(
        header.contains("icon_button(\"dialog-close\""),
        "закрытие диалога — штатная иконочная кнопка"
    );
    assert!(
        header.contains("menu::tooltip(") && header.contains("CLOSE_KEY"),
        "подсказка закрытия диалога берёт клавишу из модели (`menu::CLOSE_KEY`)"
    );

    // 4. Шапки окон `F3`/`F4` стоят на высоте контрола темы: полоса не ниже кнопки.
    let windows = [read("windows/mod.rs"), read("windows/viewer.rs"), read("windows/editor.rs")].join("\n");
    assert!(
        windows.contains("const CHROME_BAR_REMS: Rems = BAND_HEIGHT;")
            && fn_body(&windows, "fn chrome_bar(").contains("CHROME_BAR_REMS"),
        "шапка окна — высота `BAND_HEIGHT` через `CHROME_BAR_REMS`"
    );
    assert!(
        !windows.contains("fn chrome_hint(") && windows.contains("tn_core::menu::tooltip("),
        "подсказка кнопок окна — общая `menu::tooltip`, а не своя функция в окне"
    );
}

/// Тело окон `F3`/`F4` рисуется **одним** путём: строки модели → `text_line` (каретка и выделение)
/// или `ansi_line` (цвета файла). Разметка входит в тот же путь.
///
/// Пока `.md` отдавали компоненту `TextView::markdown`, окно имело два вида текста: у разметки были
/// свои кегли заголовков (крупнее тела — «разброс шрифтов» на скриншоте) и не работало выделение
/// мышью: компонент рисует себя сам и про `click_count` не знает. Теперь строки разметки приходят
/// из модели уже раскрытыми (`markdown::render`), и окно рисует их как обычный текст.
#[test]
fn text_and_markdown_share_one_line_component_with_caret_and_selection() {

    let windows = read_windows();

    // Имя компонента в тексте правила упоминается (объяснение) — ищем вызов и импорт.
    assert!(
        !windows.contains("TextView::") && !windows.contains("component::text::TextView"),
        "текст окна рисует `text_line`, а не компонент `TextView`: у компонента свои кегли и нет выделения"
    );
    assert!(
        windows.contains("markdown_mode"),
        "разметка идёт тем же путём строк, что текст: нужен признак `markdown_mode`"
    );
    assert!(
        windows.matches("text_line(palette").count() >= 2,
        "каретка и выделение — один компонент на оба окна (`text_line` в `F3` и `F4`)"
    );
    for door in ["viewer_pointer_click", "viewer_pointer_drag", "editor_pointer_click"] {
        assert!(
            windows.contains(door),
            "мышь окна идёт дверью `{door}`: решение о разряде — в модели"
        );
    }
    assert!(
        !windows.contains("cursor_pointer"),
        "курсор в окнах — стрелка: рука обещает ссылку, которой нет (`UI.md` §7а)"
    );
}

/// Подложка меню — из `gpui_kit_theme::menu::dropdown_layer`, а не самодельная в `dropdown.rs`.
#[test]
fn dropdown_backdrop_blocks_input_and_closes_the_menu() {
    let source = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/dropdown.rs")).unwrap();
    assert!(
        source.contains("pub(crate) use gpui_kit_theme::menu::{dropdown_layer, dropdown_row_px};"),
        "подложка меню должна приходить напрямую из `gpui_kit_theme::menu::dropdown_layer`"
    );
    assert!(
        !source.contains("fn dropdown_layer"),
        "`dropdown.rs` не должен дублировать `dropdown_layer` локально"
    );
}

/// Трек общий для F3/F4; границы берутся после раскладки, а не из высоты строки.
/// Это проверка подключения по исходнику, а не доказательство доставки событий в окне.
#[test]
fn text_scrollbars_use_measured_tracks_and_separate_window_drags() {
    let windows = read_windows();
    assert!(windows.contains(".on_children_prepainted("));
    assert!(windows.contains("ScrollTrack::new("));
    assert!(windows.contains("viewer-scrollbar") && windows.contains("editor-scrollbar"));
    assert!(windows.contains("root.viewer_scroll_fraction(fraction)"));
    assert!(windows.contains("root.editor_scroll_fraction(fraction)"));
    assert_eq!(windows.matches("scroll_pointer_move(this, event,").count(), 2);
    assert_eq!(windows.matches("this.scroll_pointer.grab.get().is_none()").count(), 2);
}

/// **в окнах текста нет клавиш, написанных строкой как привязка.**
///
/// Подпись клавиши в подсказке окна — договор с моделью: `Refresh` в общей карте
/// значит «перечитать панель» и носит `Ctrl+R`, а в окне правки эта же клавиша
/// переключает «только чтение», а перечитывание там `F5`.
/// Поэтому окна спрашивают подпись у `Shell::text_window_key`, а литерал в
/// `Some("Ctrl+…")` — это третий источник истины, который разъедется тихо.
#[test]
fn text_windows_take_shortcut_labels_from_the_model() {
    let root = Path::new(env!(
        "CARGO_MANIFEST_DIR"
    ))
    .join("src/windows");
    for file in ["viewer.rs", "editor.rs"] {
        let source = fs::read_to_string(root.join(file)).unwrap_or_else(|_| panic!("{file}"));
        // Литеральная привязка в подсказке: `Some("Ctrl+…")`/`Some("F…")`.
        for needle in ["Some(\"Ctrl+", "Some(\"F5\")", "Some(\"Alt+"] {
            assert!(
                !source.contains(needle),
                "{file}: клавиша в подсказке написана строкой (`{needle}`) — \
                 берите её у `text_window_key`/`shortcut_label`"
            );
        }
        // И дверь модели действительно используется: иначе правило выше проходит
        // «по пустоте», а окно снова начнёт печатать клавиши само.
        assert!(
            source.contains("text_window_key("),
            "{file}: подпись клавиши не спрашивается у модели (`text_window_key`)"
        );
    }
}

/// **при 150/200 % крупнее всё окно, а не только текст.**
///
/// Зум долго был числом, которое проверяли тестом модели: «стало 150». Разложку никто
/// не спрашивал, а она врала: шапка, футер и тулбар брали высоту от системного кегля
/// (`rem_size`) и от зума не зависели. При 200 % текст вырастал вдвое, полосы — нет,
/// и окно теряло до трети места: «видно N строк» в модели не совпадало с глазами.
///
/// Тест читает исходник: высота полос текстового окна обязана умножаться на `zoom`.
#[test]
fn the_chrome_of_a_text_window_grows_with_the_zoom() {
    let source = read_windows();

    // Функция высоты полосы: `rem_size` есть, `zoom` есть — иначе полосы не растут.
    let inside = slice(&source, "fn chrome_bar_px(", "\n}");
    assert!(
        inside.contains("rem_size"),
        "высота полосы считается от кегля окна: {inside}"
    );
    assert!(
        inside.contains("zoom.scale()"),
        "и растёт вместе с текстом — иначе при 200 % она вдвое меньше строки: {inside}"
    );

    // Меню окна (`F10`) стоит наверху окна, и его высота считается от системного кегля (`dropdown_row_px`),
    // а не от `zoom`: оно не текст.
    let menu = slice(&source, "fn window_menu<", "\n}");
    assert!(
        menu.contains("dropdown_row_px(f32::from(window.rem_size()))") && !menu.contains("zoom"),
        "у меню окна свой расчёт высоты, без зума"
    );

    // Считалка видимых строк передаёт зум в высоту полосы: иначе правка выше — мёртвая.
    let rows = slice(&source, "fn text_rows(", "let available");
    assert!(
        rows.contains("chrome_bar_px(window, zoom)"),
        "считалка строк зовёт полосу с зумом: {rows}"
    );
}

/// **меню пустого места панели — про каталог, а не про строку под курсором.**
///
/// Правая кнопка мимо строки не имеет права вести себя как правая кнопка по строке: там, где
/// строки нет, «Открыть» и «Удалить» врут — они снесли бы файл, на котором стоял курсор до
/// щелчка. Поэтому зона `PanelEmpty` — свой, короткий состав: создать каталог, создать файл,
/// вставить, обновить. Тест читает исходник: окно в песочнице не собирается, а сторож нужен
/// уже сейчас.
#[test]
fn the_empty_panel_menu_acts_on_the_catalogue_not_on_a_row() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("gui/mod.rs");
    let source = fs::read_to_string(&path).expect("gui/mod.rs читается");

    let arm = slice(&source, "ContextMenuKind::PanelEmpty => vec![", "],");
    for command in ["CreateDir", "CreateFile", "Paste", "Refresh"] {
        assert!(
            arm.contains(&format!("Command::{command}")),
            "меню каталога без `{command}`: {arm}"
        );
    }
    for command in ["Delete", "Rename", "Copy", "Move"] {
        assert!(
            !arm.contains(&format!("Command::{command}")),
            "меню пустого места не трогает строку под курсором: {arm}"
        );
    }

    // Щелчок мимо строки открывает именно это меню, а строку не двигает.
    let fallback = slice(&source, "if !on_row {", "selected: 0,");
    assert!(
        fallback.contains("ContextMenuKind::PanelEmpty"),
        "ПКМ мимо строки не открывает меню каталога: {fallback}"
    );
    let on_row = slice(&source, "let mut on_row = false;", "if !on_row {");
    assert!(
        on_row.contains("ContextMenuKind::Row") && !on_row.contains("ContextMenuKind::PanelEmpty"),
        "щелчок по строке обязан остаться меню строки: {on_row}"
    );
}

/// **Меню у мыши не растягивается до низа окна.**
///
/// Человек увидел это первым кадром: меню из четырёх пунктов занимало пол-окна, потому что
/// попап всегда оборачивался в `overflow_y_scrollbar()` — обёртка прокрутки тянется на всё
/// доступное место. Прокрутка нужна только тогда, когда строки правда не влезают.
#[test]
fn the_context_menu_scrolls_only_when_it_does_not_fit() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("gui/mod.rs");
    let source = fs::read_to_string(&path).expect("gui/mod.rs читается");

    let panel = slice(&source, "fn context_menu_panel(", "dropdown_layer(0.0, 0.0");
    assert!(
        panel.contains("dropdown_height("),
        "высота попапа считается по строкам (`dropdown_height`): {panel}"
    );
    assert!(
        panel.contains("if height > max_height"),
        "прокрутка включается только когда меню не влезает в окно: {panel}"
    );
    assert!(
        !panel.contains(")\n        .max_h(px(max_height))\n        .overflow_y_scrollbar();"),
        "безусловная прокрутка растягивает меню до низа окна: {panel}"
    );
}

/// **ПКМ в `F3`/`F4` — меню, и оно не спорит с меню окна.**
///
/// Человек просил то же меню, что по правой кнопке в TC: у нас в окнах его не было вовсе. Сторож
/// держит две вещи: правая кнопка открывает попап, а строки попапа собираются из модели
/// (`tn_core::winmenu`), а не пишутся заново в окне — иначе подпись в попапе и клавиша, которую
/// он нажимает, разойдутся.
#[test]
fn the_text_windows_open_a_context_menu_from_the_model() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/windows");
    for file in ["viewer.rs", "editor.rs"] {
        let source = fs::read_to_string(base.join(file)).expect("windows/*.rs читается");
        assert!(
            source.contains("MouseButton::Right"),
            "{file}: в окне нет меню по правой кнопке"
        );
        assert!(
            source.contains("text_menu_layer("),
            "{file}: попап рисуется общей дверью `text_menu_layer`, а не своей вёрсткой"
        );
        assert!(
            source.contains("text_menu_lines("),
            "{file}: строки попапа берутся у модели (`text_menu_lines`)"
        );
    }

    let source = fs::read_to_string(base.join("mod.rs")).expect("windows/mod.rs читается");
    let lines = slice(&source, "pub(crate) fn text_menu_lines(", "/// Один шаг по контекстному меню");
    assert!(
        lines.contains("tn_core::winmenu::menus("),
        "попап перечисляет пункты сам, а не берёт их у модели: {lines}"
    );
    assert!(
        lines.contains("WindowEntry::Key"),
        "в попап едут только пункты, которые умеют нажимать клавишу: {lines}"
    );
    assert!(
        lines.contains("Chord::parse("),
        "подпись клавиши — из записи модели, а не литералом: {lines}"
    );

    let layer = slice(&source, "pub(crate) fn text_menu_layer", "dropdown_layer(0.0, bar_height");
    assert!(
        layer.contains("dropdown_height(&lines, dropdown_row_px(f32::from(window.rem_size())))"),
        "высота попапа считается по строкам, как у меню панелей: {layer}"
    );
    assert!(
        layer.contains("if height > max_h"),
        "прокрутка включается только когда меню не влезает в окно: {layer}"
    );
}

/// Плотность диалога и окон чтения — один компактный шаг.
///
/// Повод: карточка диалога стояла на `px_3`/`py_2`/`gap_1p5`, подложка — на `p_4`, колонка
/// чтения — на `px_6`/`py_4`: диалог и `F3` дышали как страница, а панели жили на 4–8 px.
/// Правило: числа плотности живут константами (`dialog.rs`, `windows/mod.rs`), вёрстка берёт их,
/// а не литералы; ни одно значение не выходит за шаг «как у панелей».
#[test]
fn the_dialog_and_reading_density_stay_one_compact_step() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let dialog = fs::read_to_string(root.join("dialog.rs")).expect("dialog.rs читается");
    let windows = root.join("windows");
    let viewer = fs::read_to_string(windows.join("viewer.rs")).expect("viewer.rs читается");
    let editor = fs::read_to_string(windows.join("editor.rs")).expect("editor.rs читается");
    let windows_mod = fs::read_to_string(windows.join("mod.rs")).expect("mod.rs читается");

    let value = |source: &str, name: &str| -> f32 {
        let at = source
            .find(&format!("const {name}: f32 = "))
            .unwrap_or_else(|| panic!("{name}: нет константы плотности"));
        source[at..]
            .split('=')
            .nth(1)
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .parse::<f32>()
            .unwrap_or_else(|_| panic!("{name}: значение не число"))
    };

    assert!(
        dialog.contains("DIALOG_GAP")
            && dialog.contains("DIALOG_PAD_X")
            && dialog.contains("DIALOG_PAD_Y")
            && dialog.contains("DIALOG_OVERLAY_PAD")
            && !dialog.contains("const DIALOG_GAP: f32 =")
            && !dialog.contains("const DIALOG_PAD_X: f32 =")
            && !dialog.contains("const DIALOG_PAD_Y: f32 =")
            && !dialog.contains("const OVERLAY_PAD: f32 ="),
        "шаг строк, боковой, вертикальный и внешний отступы диалога должны приходить из токенов `gpui-kit-theme`, а не из своих констант"
    );
    for (name, limit, step) in [
        (
            "READING_SIDE_PADDING",
            12.0,
            value(&windows_mod, "READING_SIDE_PADDING"),
        ),
        (
            "READING_VERTICAL_PADDING",
            16.0,
            value(&windows_mod, "READING_VERTICAL_PADDING"),
        ),
    ] {
        assert!(
            (1.0..=limit).contains(&step),
            "{name} = {step}: колонка чтения стоит не шире {limit} px"
        );
    }

    // Тело карточки, палитра и экран клавиш берут одну плотность токенами кита:
    // литерал в этих местах снова разводит экраны по разным отступам.
    let pad_x_sites = dialog.matches(".px(DIALOG_PAD_X)").count();
    assert!(
        pad_x_sites >= 4,
        "боковой отступ диалога взят токеном только {pad_x_sites} раз(а): карточка, палитра и клавиши живут одной плотностью"
    );
    let pad_y_sites = dialog.matches(".py(DIALOG_PAD_Y)").count();
    assert!(
        pad_y_sites >= 3,
        "вертикальный отступ диалога взят токеном только {pad_y_sites} раз(а): карточка, палитра и клавиши живут одной плотностью"
    );
    for literal in [".p_4()", ".px_3()", ".py_2p5()"] {
        assert!(
            !dialog.contains(literal),
            "`{literal}` в `dialog.rs`: отступ вернулся в вёрстку мимо `DIALOG_PAD_*`/`OVERLAY_PAD`"
        );
    }

    for (file, source) in [("viewer.rs", &viewer), ("editor.rs", &editor)] {
        assert!(
            source.contains("px(px(READING_SIDE_PADDING))"),
            "{file}: боковой воздух колонки чтения — из `READING_SIDE_PADDING`"
        );
        assert!(
            source.contains("py(px(READING_VERTICAL_PADDING / 2.0))"),
            "{file}: вертикальный воздух — половина `READING_VERTICAL_PADDING`, иначе видимые строки расходятся с моделью"
        );
        assert!(
            !source.contains(".px_6()") && !source.contains(".py_4()"),
            "{file}: колонка чтения снова на `px_6`/`py_4`"
        );
    }
}

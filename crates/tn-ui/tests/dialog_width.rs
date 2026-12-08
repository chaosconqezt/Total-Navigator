//! Гигиена ширины диалогов: карточка не растёт от содержимого и сжимается в узком viewport.
//!
//! Повод: слот `изм.` должен оставаться стабильным, но фиксированный минимум 560 px
//! обрезал карточку в дочернем окне шириной 560 px с overlay padding. Проверка читает исходник.

// Тест имеет право на `unwrap`/`expect`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

fn dialog_source() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/dialog.rs");
    fs::read_to_string(&path).expect("исходник диалогов читается")
}

#[test]
fn the_card_has_one_fixed_width_and_the_changed_marker_slot_is_reserved() {
    let source = dialog_source();

    assert!(
        source.contains("DIALOG_WIDTH")
            && source.contains("use gpui_kit_theme::")
            && !source.contains("pub(crate) const DIALOG_WIDTH"),
        "ширина карточки должна приходить из кита (`gpui_kit_theme::DIALOG_WIDTH`), а не жить своей константой"
    );
    assert!(
        source.contains("theme_dialog::card(&palette, DIALOG_WIDTH, header)"),
        "карточка обязана строиться общей функцией кита, которая держит одну ширину"
    );
    assert!(
        !source.contains("DIALOG_MIN_WIDTH") && !source.contains("DIALOG_MAX_WIDTH"),
        "диапазон ширины снова разрешает авто-размер"
    );
    assert!(
        !source.contains(".w(px(DIALOG_WIDTH))") && !source.contains(".max_w(px(DIALOG_WIDTH))"),
        "вьюха снова закрепляет ширину сама вместо `gpui_kit_theme::dialog::card`"
    );

    assert!(
        source.contains("const MARKER_WIDTH: f32 ="),
        "у слота `изм.` должна быть фиксированная ширина"
    );
    assert_eq!(
        source.matches(".w(px(MARKER_WIDTH))").count(),
        2,
        "слот `изм.` зарезервирован и у галочки, и у даты"
    );
    assert_eq!(
        source
            .matches(".child(if touched { \"изм.\" } else { \"\" })")
            .count(),
        2,
        "`изм.` рисуется в том же слоте, что и пустое место"
    );
}

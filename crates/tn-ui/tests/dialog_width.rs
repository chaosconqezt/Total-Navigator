//! Гигиена ширины диалогов: карточка не растёт от содержимого.
//!
//! Повод: в окне изменения атрибутов появление `изм.` меняло ширину окна и
//! сдвигало дату с кнопкой «Текущие». Ширина карточки — одна константа, а слот
//! отметки занят всегда, поэтому проверка читает исходник, как `ui_rules`.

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
        source.contains("pub(crate) const DIALOG_WIDTH: f32 ="),
        "у карточки должна быть одна фиксированная ширина"
    );
    assert!(
        !source.contains("DIALOG_MIN_WIDTH") && !source.contains("DIALOG_MAX_WIDTH"),
        "диапазон ширины снова разрешает авто-размер"
    );
    for form in [
        ".w(px(DIALOG_WIDTH))",
        ".min_w(px(DIALOG_WIDTH))",
        ".max_w(px(DIALOG_WIDTH))",
    ] {
        assert!(source.contains(form), "карточка не закреплена: {form}");
    }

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

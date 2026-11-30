//! Соответствие «роль строки → токен темы `gpui-kit`».
//!
//! Вьюха не выбирает цвет: она просит токен. Имена токенов — из
//! `gpui_component::theme::ThemeColor` (`foreground`, `muted_foreground`,
//! `list_active`, `blue`, `red`). Цвета берутся из стоящей темы, включая
//! пользовательскую, поэтому hex в коде не появляется (`INVARIANTS.md` I15).

use crate::roles::{Background, NameColor};

/// Семантический токен темы, к которому привязана роль. Разрешение в `Hsla`
/// делает `gui/mod.rs`, здесь только имена.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    /// Фон панели под обычной строкой.
    Background,
    /// Фон строки под курсором (в списке `gpui-kit` это `list_active`).
    CursorBackground,
    /// Обычное имя файла.
    Foreground,
    /// Имя каталога.
    Directory,
    /// Имя отмеченного элемента (TC: красный — не статус, а отметка).
    Marked,
    /// Строка `..`.
    Parent,
}

/// Прозрачность для скрытых файлов. Одна константа на всё приложение:
/// бледность — не отдельный токен, а множитель.
pub const DIM_OPACITY: f32 = 0.55;

/// Заливка строки: ровно одна роль в списке даёт `Some`.
pub fn background_token(background: Background) -> Option<Token> {
    match background {
        Background::None => None,
        Background::Cursor => Some(Token::CursorBackground),
    }
}

/// Цвет имени. Заливка не меняет цвет имени: под курсором каталог остаётся
/// каталогом, отметка — отметкой (правило TC).
pub fn name_token(name: NameColor) -> Token {
    match name {
        NameColor::Normal => Token::Foreground,
        NameColor::Directory => Token::Directory,
        NameColor::Marked => Token::Marked,
        NameColor::Parent => Token::Parent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_name_role_has_its_own_token() {
        let tokens = [
            name_token(NameColor::Normal),
            name_token(NameColor::Directory),
            name_token(NameColor::Marked),
            name_token(NameColor::Parent),
        ];
        let unique: HashSet<_> = tokens.iter().collect();
        assert_eq!(unique.len(), tokens.len(), "роли не должны сливаться в один цвет");
    }

    #[test]
    fn only_the_cursor_row_gets_a_fill() {
        assert_eq!(background_token(Background::None), None);
        assert_eq!(
            background_token(Background::Cursor),
            Some(Token::CursorBackground)
        );
    }
}

//! Total Navigator, ядро: модели и правила без ввода-вывода и без GPUI.

// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod brackets;
pub mod check;
pub mod clipboard;
pub mod color;
pub mod command;
pub mod dialog;
pub mod edit;
pub mod entry;
pub mod filter;
pub mod grid;
pub mod highlight;
pub mod json;
pub mod indent;
pub mod key_config;
pub mod key_settings;
pub mod keys;
pub mod mask;
pub mod markdown;
pub mod menu;
pub mod pane;
pub mod preview;
pub mod sort;
pub mod toml_check;

pub use command::Command;
pub use entry::{EntryKind, FileEntry};
pub use mask::MaskSet;
pub use pane::Pane;
pub use sort::{NameOrder, SortKey, SortSpec};

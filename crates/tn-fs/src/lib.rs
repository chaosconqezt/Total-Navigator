//! Total Navigator, файловый слой: адаптеры и правила, без GPUI.

// Тесту настройки нужен `std::env::set_var` — в edition 2024 он `unsafe`
// (переменные окружения не потокобезопасны), и это единственное исключение.
#![cfg_attr(test, allow(unsafe_code))]
// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod error;
pub mod names;
pub mod ops;
pub mod config;
pub mod scan;
pub mod text;
pub mod watch;

pub use error::FsError;
pub use names::{check_name, check_windows_name, NameProblem};
pub use ops::{
    measure, undo, CancelToken, ConflictPolicy, Control, DeleteMode, NameRules, OpReport, UndoPlan,
    UndoReport,
};
pub use scan::{scan_dir, scan_dir_batched, BATCH, FIRST_BATCH};
pub use text::{read_text, TextFile, VIEW_LIMIT};
pub use watch::DirStamp;

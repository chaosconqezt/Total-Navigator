//! Total Navigator, файловый слой: адаптеры и правила, без GPUI.

// Тесту настройки нужен `std::env::set_var` — в edition 2024 он `unsafe`
// (переменные окружения не потокобезопасны), и это единственное исключение.
#![cfg_attr(test, allow(unsafe_code))]
// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod busy;
pub mod drives;
pub mod digest;
#[cfg(target_os = "linux")]
mod delete;
pub mod dupes;
// Готовит план и выполняет перепроверку; дверь оболочки пока закрыта до интеграционных тестов.
pub mod dupes_verify;
pub mod error;
pub mod image;
pub mod link;
pub mod massrename;
pub mod names;
pub mod ops;
pub mod paged;
pub mod properties;
pub mod attributes;
pub mod compare;
pub mod config;
pub mod dirsnapshot;
pub mod scan;
pub mod quick;
pub mod search;
pub mod thumb;
pub mod trashbin;
pub mod trashcan;
pub mod split;
pub mod textfile;
pub mod watch;

pub use compare::{compare_dirs, compare_files, CompareReport, DirDiffRow};
pub use busy::{busy_note, BUSY_NOTE};
pub use drives::{drive_label, drives, root_of};
pub use digest::{
    checksums, checksums_with, parse_sfv, parse_sfv_detailed, verify_sfv, Checksums, SfvList,
    SfvSkip, VerifyReport, VerifyRow,
};
pub use error::FsError;
pub use image::{image_info, info_of, probe_image, ImageInfo};
pub use link::{create_shortcut, permissions, set_permissions, shortcut_name, Perms};
pub use names::{check_name, check_windows_name, NameProblem};
pub use ops::{
    confirm, copy_file_as, measure, measure_with, regular_file, remove_exact, snapshot,
    CancelToken, Confirmed, ConflictPolicy, Control, DeleteMode, Measured, NameRules, OpReport,
    OpState, Snapshot, MEASURE_INCOMPLETE_NOTE,
};
pub use split::{base_of_part, join_parts, part_index, part_path, split_file, DEFAULT_PART_SIZE};
pub use scan::{
    scan_branch, scan_child_directories, scan_dir, scan_dir_batched, BranchScan, BATCH,
    FIRST_BATCH, MAX_BRANCH_DEPTH,
};
pub use paged::{PagedFile, PREVIEW_PAGE_LINES};
pub use textfile::{
    content_hash, decode_file_bytes, decode_file_bytes_strict, detect_encoding, file_content_hash,
    file_stamp,
    read_text_file, read_text_file_as, read_text_file_forced, write_text_file, write_text_file_new,
    write_text_file_new_keeping_eols,
    write_text_file_checked, write_text_file_keeping_eols, FileStamp,
    LineEnding, TextEncoding, TextFile, WrittenText, TEXT_LIMIT,
};
pub use watch::{DirStamp, WatchProbe};

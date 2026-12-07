//! Total Navigator, файловый слой: адаптеры и правила, без GPUI.

// Тесту настройки нужен `std::env::set_var` — в edition 2024 он `unsafe`
// (переменные окружения не потокобезопасны), и это единственное исключение.
#![cfg_attr(test, allow(unsafe_code))]
// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod busy;
#[cfg(target_os = "linux")]
mod delete;
pub mod digest;
pub mod drives;
pub mod dupes;
// Готовит план и выполняет перепроверку; дверь оболочки пока закрыта до интеграционных тестов.
pub mod attributes;
pub mod compare;
pub mod config;
pub mod dirsnapshot;
pub mod dupes_verify;
pub mod error;
pub mod image;
pub mod link;
pub mod massrename;
mod caseprobe;
pub mod names;
pub mod ops;
pub mod paged;
pub mod properties;
pub mod quick;
pub mod scan;
pub mod search;
pub mod split;
pub mod textfile;
pub mod thumb;
pub mod trashbin;
pub mod trashcan;
pub mod treecompare;
pub mod watch;

pub use busy::{BUSY_NOTE, busy_note};
pub use compare::{
    CompareReport, DirDiffRow, compare_dirs, compare_dirs_with, compare_files, compare_files_with,
};
pub use digest::{
    Checksums, SfvList, SfvSkip, VerifyReport, VerifyRow, checksums, checksums_with, parse_sfv,
    parse_sfv_detailed, verify_sfv,
};
pub use drives::{drive_label, drives, root_of};
pub use error::FsError;
pub use image::{ImageInfo, image_info, info_of, probe_image};
pub use link::{Perms, create_shortcut, permissions, set_permissions, shortcut_name};
pub use names::{NameProblem, check_name, check_windows_name};
pub use ops::{
    CancelToken, Confirmed, ConflictPolicy, Control, CopyPair, DeleteMode, MEASURE_INCOMPLETE_NOTE,
    Measured, NameRules, OpReport, OpState, PairExpect, Snapshot, confirm, copy_file_as,
    copy_pairs, measure, measure_with, regular_file, remove_exact, snapshot,
};
pub use paged::{PREVIEW_PAGE_LINES, PagedFile};
pub use scan::{
    BATCH, BranchScan, FIRST_BATCH, MAX_BRANCH_DEPTH, MAX_BRANCH_ENTRIES, MAX_BRANCH_FAILURES,
    MAX_BRANCH_ROOTS, scan_branch, scan_branch_with_control, scan_child_directories, scan_dir,
    scan_dir_batched,
};
pub use split::{DEFAULT_PART_SIZE, base_of_part, join_parts, part_index, part_path, split_file};
pub use treecompare::{
    CompareMode, CompareRow, CompareStatus, TreeCompareReport, compare_trees,
};
pub use textfile::{
    FileStamp, LineEnding, TEXT_LIMIT, TextEncoding, TextFile, WrittenText, content_hash,
    decode_file_bytes, decode_file_bytes_strict, detect_encoding, file_content_hash, file_stamp,
    read_text_file, read_text_file_as, read_text_file_controlled, read_text_file_forced,
    write_text_file,
    write_text_file_checked, write_text_file_keeping_eols, write_text_file_new,
    write_text_file_new_keeping_eols,
};
pub use watch::{DirStamp, WatchProbe};

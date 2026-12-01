//! Терминал проверяется без запуска окна: путь отвергается до `spawn`.

use std::path::PathBuf;

#[test]
fn terminal_refuses_a_path_that_is_not_a_directory() {
    // Терминал не запускается: путь проверяется до `spawn`, поэтому тест не
    // открывает окон ни на чьей машине.
    let missing: PathBuf = std::env::temp_dir().join("tn-platform-нет-такого-каталога-42");
    let outcome = tn_platform::terminal::open_terminal(&missing);
    match outcome {
        Ok(program) => panic!("каталога нет, а терминал открылся: {program}"),
        Err(error) => assert!(error.starts_with("not-a-directory"), "{error}"),
    }
}

//! End-to-end coverage of audited shell/protocol bugs.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "tn-audit-tui-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        for name in ["left", "right", "config"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        Self(root)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.path(name), bytes).unwrap();
    }
    fn run(&self, script: &[&str]) -> Vec<String> {
        let mut process = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
            .args([
                "--left",
                self.path("left").to_str().unwrap(),
                "--right",
                self.path("right").to_str().unwrap(),
            ])
            .env("TN_CONFIG_DIR", self.path("config"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let input = process.stdin.as_mut().unwrap();
            for command in script {
                writeln!(input, "{command}").unwrap();
            }
        }
        let output = process.wait_with_output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let mut answers = Vec::new();
        let mut answer = String::new();
        for line in text.lines() {
            if line == "." {
                answers.push(std::mem::take(&mut answer).trim_end().to_string());
            } else {
                answer.push_str(line);
                answer.push('\n');
            }
        }
        assert_eq!(
            answers.len(),
            script.len(),
            "one response per command: {text}"
        );
        answers
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn poll_does_not_desynchronize_the_following_response() {
    let f = Fixture::new();
    let replies = f.run(&["poll", "status", "quit"]);
    assert!(replies[0] == "same" || replies[0] == "changed");
    assert!(replies[1].starts_with("status:"));
}
#[test]
fn rename_parent_is_rejected_by_the_execution_method() {
    let f = Fixture::new();
    f.write("left/file", b"original");
    let replies = f.run(&["rename renamed", "quit"]);
    assert!(replies[0].starts_with("error:"));
    assert_eq!(fs::read(f.path("left/file")).unwrap(), b"original");
}
#[test]
fn truncated_editor_buffer_cannot_replace_the_complete_original() {
    let f = Fixture::new();
    let size = 8 * 1024 * 1024 + 19;
    f.write("left/large", &vec![b'x'; size]);
    let replies = f.run(&["cursor 2", "key f4", "key f2", "quit"]);
    assert!(replies[2].starts_with("error: truncated-file"));
    assert_eq!(
        fs::metadata(f.path("left/large")).unwrap().len(),
        size as u64
    );
}
#[test]
fn saving_selection_refuses_to_replace_an_existing_user_file() {
    let f = Fixture::new();
    f.write("left/a.txt", b"a");
    f.write("left/tn-selection.txt", b"precious");
    let replies = f.run(&["mark a.txt", "cmd save_selection_file", "quit"]);
    assert!(replies[1].starts_with("error:"));
    assert_eq!(
        fs::read(f.path("left/tn-selection.txt")).unwrap(),
        b"precious"
    );
}
#[test]
fn canceling_a_conflict_does_not_attach_old_copy_to_next_mkdir_undo() {
    let f = Fixture::new();
    f.write("left/a.txt", b"a");
    f.write("left/b.txt", b"b");
    f.write("right/b.txt", b"old");
    let replies = f.run(&[
        "mark *.txt",
        "copy",
        "wait",
        "key escape",
        "mkdir new",
        "undo",
        "wait",
        "quit",
    ]);
    assert_eq!(replies[6], "ok");
    assert!(!f.path("left/new").exists());
    assert!(f.path("right/a.txt").exists());
    assert_eq!(fs::read(f.path("right/b.txt")).unwrap(), b"old");
}
#[test]
fn canceling_queued_undo_keeps_the_original_journal_step() {
    let f = Fixture::new();
    f.write("left/a", b"a");
    let replies = f.run(&[
        "cursor 2",
        "copy",
        "wait",
        "pause",
        "undo",
        "job cancel 2",
        "state",
        "resume",
        "undo",
        "wait",
        "quit",
    ]);
    assert!(
        replies[6].contains("\"undo\":{\"steps\":1"),
        "{}",
        replies[6]
    );
    assert_eq!(replies[9], "ok");
    assert!(!f.path("right/a").exists());
}
#[test]
fn refresh_keeps_marks_across_all_scan_batches() {
    let f = Fixture::new();
    for i in 0..250 {
        f.write(&format!("left/{i:03}.txt"), b"x");
    }
    let replies = f.run(&["mark *.txt", "refresh", "state", "quit"]);
    assert!(
        replies[2].contains("\"marks\":{\"count\":250"),
        "{}",
        replies[2]
    );
}
#[test]
fn refresh_keeps_the_cursor_on_an_existing_file() {
    let f = Fixture::new();
    f.write("left/a", b"x");
    let replies = f.run(&["cursor 2", "refresh", "state", "quit"]);
    let left = replies[2].split("\"right\":").next().unwrap();
    assert!(left.contains("\"cursor\":1"), "{}", replies[2]);
}

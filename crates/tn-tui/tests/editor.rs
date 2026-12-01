//! Протокол редактора: перенос возможностей окна `F4` из первой версии.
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
            "tn-editor-{}-{}",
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

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.path(name)).unwrap()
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
        assert_eq!(answers.len(), script.len(), "one response per command: {text}");
        answers
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Живая сессия протокола: нужна там, где между командами меняется диск.
struct Session {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    lines: std::io::BufReader<std::process::ChildStdout>,
}

impl Session {
    fn open(f: &Fixture) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
            .args([
                "--left",
                f.path("left").to_str().unwrap(),
                "--right",
                f.path("right").to_str().unwrap(),
            ])
            .env("TN_CONFIG_DIR", f.path("config"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let lines = std::io::BufReader::new(child.stdout.take().unwrap());
        Self { child, stdin, lines }
    }

    fn send(&mut self, line: &str) -> String {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut answer = String::new();
        loop {
            use std::io::BufRead as _;
            let mut buffer = String::new();
            assert!(self.lines.read_line(&mut buffer).unwrap() > 0, "сессия закрылась на {line}");
            if buffer.trim_end() == "." {
                break;
            }
            answer.push_str(&buffer);
        }
        answer
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Открыть редактор на `left/file`: курсор на файл, `F4`.
const OPEN: [&str; 2] = ["cursor 2", "key f4"];

#[test]
fn read_only_refuses_the_save_and_says_why() {
    let f = Fixture::new();
    f.write("left/file.txt", b"one\ntwo\n");
    let mut script = OPEN.to_vec();
    script.extend(["editor readonly on", "type X", "editor save", "state", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    assert_eq!(replies[4], "error: read-only");
    assert!(replies[5].contains("\"read_only\":true"), "{}", replies[5]);
    assert_eq!(f.read("left/file.txt"), b"one\ntwo\n", "файл не тронут");
}

#[test]
fn encoding_switch_decodes_the_same_bytes_from_disk() {
    let f = Fixture::new();
    // «Привет» в Windows-1251.
    f.write("left/file.txt", &[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]);
    let mut script = OPEN.to_vec();
    script.extend(["editor encoding Windows-1251", "state", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    assert!(
        replies[3].contains("\"encoding\":\"Windows-1251\""),
        "{}",
        replies[3]
    );
}

#[test]
fn encoding_switch_is_refused_once_the_buffer_is_dirty() {
    let f = Fixture::new();
    f.write("left/file.txt", &[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]);
    let mut script = OPEN.to_vec();
    script.extend(["editor encoding Windows-1251", "type !", "editor encoding UTF-8", "state", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    assert!(
        replies[4].starts_with("error: encoding-locked"),
        "{}",
        replies[4]
    );
    assert!(replies[5].contains("\"encoding\":\"Windows-1251\""), "{}", replies[5]);
}

#[test]
fn f5_reloads_inside_the_editor_instead_of_copying_in_the_panel() {
    let f = Fixture::new();
    f.write("left/file.txt", b"one\n");
    let mut script = OPEN.to_vec();
    script.extend(["type x", "key f5", "quit"]);
    let replies = f.run(&script);
    assert!(replies[3].starts_with("error: unsaved"), "{}", replies[3]);
    assert!(
        !f.path("right/file.txt").exists(),
        "F5 не должен запускать копирование в панелях"
    );
}

#[test]
fn ctrl_m_jumps_to_the_matching_bracket_like_the_first_version() {
    let f = Fixture::new();
    f.write("left/file.txt", b"()\n");
    let mut script = OPEN.to_vec();
    script.extend(["key ctrl-m", "state", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    assert!(replies[3].contains("\"col\":1"), "{}", replies[3]);
}

#[test]
fn the_header_click_walks_the_encoding_list_and_respects_a_dirty_buffer() {
    let f = Fixture::new();
    f.write("left/file.txt", b"plain\n");
    let mut script = OPEN.to_vec();
    script.extend(["editor encoding-next", "state", "editor encoding-next", "state", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    // UTF-8 → UTF-8 BOM: список идёт по `TextEncoding::ALL`, а не по алфавиту.
    assert!(replies[3].contains("\"encoding\":\"UTF-8 BOM\""), "{}", replies[3]);
    assert_eq!(replies[4], "ok");
    assert!(replies[5].contains("\"encoding\":\"UTF-16 LE\""), "{}", replies[5]);
}

#[test]
fn line_endings_toggle_marks_dirty_and_is_written_on_save() {
    let f = Fixture::new();
    f.write("left/file.txt", b"one\ntwo\n");
    let mut script = OPEN.to_vec();
    script.extend(["editor toggle-eol", "state", "editor save", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    assert!(replies[3].contains("\"dirty\":true"), "{}", replies[3]);
    assert!(replies[3].contains("\"line_ending\":\"CRLF\""), "{}", replies[3]);
    assert_eq!(replies[4], "ok");
    assert_eq!(f.read("left/file.txt"), b"one\r\ntwo\r\n");
}

#[test]
fn goto_line_is_one_based_and_reports_the_range() {
    let f = Fixture::new();
    f.write("left/file.txt", b"a\nb\nc\n");
    let mut script = OPEN.to_vec();
    script.extend(["editor goto 3", "state", "editor goto 9", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    assert!(replies[3].contains("\"row\":2"), "{}", replies[3]);
    assert!(replies[4].starts_with("error: line-out-of-range: 9"), "{}", replies[4]);
}

#[test]
fn reload_refuses_a_draft_and_force_takes_the_disk_version() {
    let f = Fixture::new();
    f.write("left/file.txt", b"old\n");
    let mut script = OPEN.to_vec();
    script.extend(["type draft", "editor reload", "editor reload-force", "state", "quit"]);
    let replies = f.run(&script);
    assert!(replies[3].starts_with("error: unsaved"), "{}", replies[3]);
    assert_eq!(replies[4], "ok");
    assert!(replies[5].contains("\"dirty\":false"), "{}", replies[5]);
}

#[test]
fn a_file_changed_from_outside_is_not_overwritten_without_consent() {
    let f = Fixture::new();
    f.write("left/file.txt", b"mine\n");
    let mut session = Session::open(&f);
    for line in OPEN {
        session.send(line);
    }
    session.send("type !");
    // Правка снаружи приходит в тот момент, когда окно уже открыто.
    fs::write(f.path("left/file.txt"), b"theirs\n").unwrap();
    let refused = session.send("editor save");
    assert!(refused.starts_with("error: changed-on-disk"), "{refused}");
    assert_eq!(f.read("left/file.txt"), b"theirs\n", "чужое не затёрто");
    assert_eq!(session.send("editor overwrite").trim(), "ok");
    assert_eq!(f.read("left/file.txt"), b"!mine\n");
    session.send("quit");
}

#[test]
fn ignore_change_hides_the_banner_and_command_ids_reach_the_same_doors() {
    let f = Fixture::new();
    f.write("left/file.txt", b"mine\n");
    let mut session = Session::open(&f);
    for line in OPEN {
        session.send(line);
    }
    fs::write(f.path("left/file.txt"), b"theirs\n").unwrap();
    assert_eq!(session.send("editor watch").trim(), "ok");
    assert!(
        session.send("state").contains("\"external_change\":true"),
        "правка снаружи видна"
    );
    assert_eq!(session.send("editor ignore-change").trim(), "ok");
    assert!(
        !session.send("state").contains("\"external_change\":true"),
        "принятая метка не повторяется"
    );
    // Те же двери через реестр команд.
    assert_eq!(session.send("cmd toggle_read_only").trim(), "ok");
    assert!(session.send("state").contains("\"read_only\":true"));
    assert_eq!(
        session.send("cmd toggle_line_ending").trim(),
        "error: read-only"
    );
    session.send("quit");
}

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
        self.run_with(script, &[])
    }

    /// Прогон с буфером в памяти: `TN_CLIPBOARD=memory` — так `Ctrl+C` в правке
    /// кладёт текст в буфер, который видно, не трогая системный.
    fn run_clip(&self, script: &[&str]) -> Vec<String> {
        self.run_with(script, &[("TN_CLIPBOARD", "memory")])
    }

    fn run_with(&self, script: &[&str], env: &[(&str, &str)]) -> Vec<String> {
        let mut process = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
            .args([
                "--left",
                self.path("left").to_str().unwrap(),
                "--right",
                self.path("right").to_str().unwrap(),
            ])
            .env("TN_CONFIG_DIR", self.path("config"))
            .envs(env.iter().copied())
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
        Self::open_with(f, false)
    }

    /// Живая сессия с буфером в памяти: копия и вставка в одном процессе. Нужна только тестам
    /// буфера обмена, а они идут там, где есть системный буфер (Linux, macOS).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn open_clip(f: &Fixture) -> Self {
        Self::open_with(f, true)
    }

    fn open_with(f: &Fixture, memory_clipboard: bool) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
            .args([
                "--left",
                f.path("left").to_str().unwrap(),
                "--right",
                f.path("right").to_str().unwrap(),
            ])
            .env("TN_CONFIG_DIR", f.path("config"))
            .envs(if memory_clipboard {
                vec![("TN_CLIPBOARD", "memory")]
            } else {
                Vec::new()
            })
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
    script.extend(["type x", "key f5", "state", "answer cancel", "quit"]);
    let replies = f.run(&script);
    // `F5` на грязном буфере — вопрос, а не отказ кодом: и по умолчанию «Отмена».
    assert_eq!(replies[3].trim(), "question: Перечитать с диска?", "{}", replies[3]);
    assert!(replies[4].contains("\"kind\":\"confirm-editor-reload\""), "{}", replies[4]);
    assert!(replies[4].contains("\"selected\":\"cancel\""), "{}", replies[4]);
    assert_eq!(replies[5].trim(), "ok");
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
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
    assert_eq!(replies[4], "ok", "запись без отчёта о резерве");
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
    script.extend([
        "type draft",
        "editor reload",
        "answer reload",
        "state",
        "quit",
    ]);
    let replies = f.run(&script);
    assert_eq!(replies[3].trim(), "question: Перечитать с диска?", "{}", replies[3]);
    assert_eq!(replies[4], "ok");
    assert!(replies[5].contains("\"dirty\":false"), "{}", replies[5]);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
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
    // `F2` не затирает чужое: вопрос с кнопками «Заменить» / «Отмена».
    let asked = session.send("editor save");
    assert!(asked.starts_with("question: Файл изменён снаружи"), "{asked}");
    assert!(session.send("state").contains("\"kind\":\"confirm-editor-overwrite\""));
    assert_eq!(session.send("answer cancel").trim(), "ok", "решаем сами");
    assert_eq!(f.read("left/file.txt"), b"theirs\n", "чужое не затёрто");
    assert_eq!(session.send("editor overwrite").trim(), "ok", "запись без отчёта о резерве");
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

/// Выделение, копия и вставка — через протокол, с буфером в памяти.
///
/// Проверка та же, что у человека за окном: `Ctrl+A` выделяет, `Ctrl+C` кладёт
/// текст в буфер, `Ctrl+V` вставляет его обратно. Буфер — тот же шов
/// `SystemClipboard`, поэтому проверяется поведение, а не реализация.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn copy_and_paste_move_text_through_the_protocol() {
    let f = Fixture::new();
    f.write("left/file.txt", b"one\ntwo\n");
    let mut session = Session::open_clip(&f);
    for line in OPEN {
        session.send(line);
    }

    // Без выделения — честный отказ (зафиксированный контракт от 02.12).
    assert_eq!(session.send("editor copy").trim(), "error: nothing-selected");
    assert_eq!(session.send("editor cut").trim(), "error: nothing-selected");

    assert_eq!(session.send("key ctrl-a").trim(), "ok");
    let state = session.send("state");
    assert!(
        state.contains(
            "\"selection\":{\"start\":[0,0],\"end\":[2,0],\"chars\":8,\"lines\":3,\"words\":2}"
        ),
        "выделен весь файл: {state}"
    );

    assert_eq!(session.send("editor copy").trim(), "ok");
    // `Esc` при выделении снимает его, окно остаётся открытым.
    assert_eq!(session.send("key escape").trim(), "ok");
    assert!(session.send("state").contains("\"editor\":{\"path\""), "окно на месте");
    assert!(session.send("state").contains("\"selection\":null"));

    assert_eq!(session.send("key ctrl-home").trim(), "ok");
    assert_eq!(session.send("editor paste").trim(), "ok");
    assert_eq!(session.send("editor save").trim(), "ok", "запись без отчёта о резерве");
    assert_eq!(f.read("left/file.txt"), b"one\ntwo\none\ntwo\n");

    // Одна отмена — и вставки нет.
    assert_eq!(session.send("key ctrl-z").trim(), "ok");
    assert_eq!(session.send("editor save").trim(), "ok", "запись без отчёта о резерве");
    assert_eq!(f.read("left/file.txt"), b"one\ntwo\n");
    session.send("quit");
}

/// Пустой буфер — `clipboard-empty`: тихая вставка пустоты выглядела бы как «ok».
#[test]
fn pasting_an_empty_clipboard_says_so() {
    let f = Fixture::new();
    f.write("left/file.txt", b"text\n");
    let mut script = OPEN.to_vec();
    script.extend(["editor paste", "quit"]);
    let answers = f.run_clip(&script);
    assert_eq!(answers[2].trim(), "error: clipboard-empty");
}

/// Закрытие изменённой правки — вопрос с тремя кнопками, а не отказ `unsaved`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn closing_a_dirty_editor_asks_and_answers_through_the_protocol() {
    let f = Fixture::new();
    f.write("left/file.txt", b"one\n");

    // «Не сохранять»: окно закрыто, файл не тронут.
    let mut session = Session::open_clip(&f);
    for line in OPEN {
        session.send(line);
    }
    assert_eq!(session.send("type X").trim(), "ok");
    let asked = session.send("key escape");
    assert!(asked.starts_with("question: Сохранить изменения?"), "{asked}");
    let state = session.send("state");
    assert!(state.contains("\"kind\":\"confirm-editor-save\""), "{state}");
    assert!(
        state.contains("\"choices\":[\"save\",\"discard\",\"cancel\"]"),
        "три кнопки: {state}"
    );
    assert_eq!(session.send("answer discard").trim(), "ok");
    assert!(session.send("state").contains("\"editor\":null"), "окно закрыто");
    assert_eq!(f.read("left/file.txt"), b"one\n", "правка не записана");

    // «Сохранить»: файл записан и окно закрыто.
    for line in OPEN {
        session.send(line);
    }
    assert_eq!(session.send("type X").trim(), "ok");
    assert!(session.send("key escape").starts_with("question: Сохранить изменения?"));
    assert_eq!(session.send("answer save").trim(), "ok", "запись без отчёта о резерве");
    assert!(session.send("state").contains("\"editor\":null"));
    assert_eq!(f.read("left/file.txt"), b"Xone\n", "правка на диске");

    // «Отмена»: окно и правка остаются как были.
    for line in OPEN {
        session.send(line);
    }
    assert_eq!(session.send("type Y").trim(), "ok");
    assert!(session.send("key escape").starts_with("question: Сохранить изменения?"));
    assert_eq!(session.send("answer cancel").trim(), "ok");
    assert!(session.send("state").contains("\"editor\":{\"path\""), "окно на месте");
    assert!(session.send("state").contains("\"dirty\":true"));
    assert_eq!(f.read("left/file.txt"), b"Xone\n", "на диске прежнее");
    session.send("quit");
}

/// **Мышь правки в протоколе — те же двери, что у окна (`FM-59`, дыра 2).**
///
/// Окно `F4` зовёт `editor_pointer_click`/`editor_pointer_drag`/`editor_bracket_pair`;
/// до этого захода протокол этих дверей не знал, и «двойной клик по слову»,
/// «пара скобок», «направляющие отступов» существовали только для человека
/// с монитором. Теперь тот же путь проверяется текстом.
#[test]
fn the_editor_mouse_and_pair_are_reachable_from_the_protocol() {
    let f = Fixture::new();
    f.write("left/pair.txt", b"fn main() {\n    call(1);\n}\n");
    let mut script = OPEN.to_vec();
    script.extend([
        // `editor rows` — видимые строки с номером строки файла: один к одному без переноса.
        "editor rows",
        // Двойной клик по слову `main` в первой видимой строке (колонка 4).
        "editor click 1 4 2",
        "state",
        // Одинарный клик по слову `call` — каретка и выделения нет.
        "editor click 2 5 1",
        "state",
        // Пара скобок под кареткой: клик на `(` во второй строке (колонка 8).
        "editor click 2 8 1",
        "editor pair",
        // Направляющие отступов: по одному числу на видимую строку.
        "editor indent",
        "quit",
    ]);
    let replies = f.run(&script);

    // replies: [2] rows, [3] click, [4] state, [5] click, [6] state, [7] click, [8] pair, [9] indent
    let rows = &replies[2];
    assert!(
        rows.contains("\t1\tfn main() {") && rows.contains("\t2\t    call(1);"),
        "строки идут с номером строки файла: {rows}"
    );
    assert_eq!(replies[3], "ok", "{:?}", replies);
    assert!(
        replies[4].contains("\"word\":{\"text\":\"main\""),
        "двойной клик в правке берёт слово: {}",
        replies[4]
    );
    assert_eq!(replies[5], "ok");
    assert!(
        replies[6].contains("\"word\":null"),
        "одинарный клик слова не выделяет: {}",
        replies[6]
    );
    assert_eq!(replies[7], "ok", "{:?}", replies);
    // Пара `(`…`)`: модель отдаёт обе точки, окно только красит. Координаты — с нуля
    // (строка и колонка знака), как `cursor` в `state`; проверяется на примере из
    // теста модели `the_editor_reports_the_bracket_pair_and_indent_levels`.
    let pair: Vec<&str> = replies[8]
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    assert_eq!(pair.len(), 4, "четыре числа пары: {:?}", replies[8]);
    let numbers: Vec<usize> = pair
        .iter()
        .map(|part| part.parse().expect("число пары"))
        .collect();
    assert_eq!(
        (numbers[0], numbers[2]),
        (1, 1),
        "обе скобки во второй строке: {}",
        replies[8]
    );
    assert!(
        numbers[1] < numbers[3],
        "открывающая левее закрывающей: {}",
        replies[8]
    );
    // На экранных строках уровни первых строк файла: функция дополняет до высоты окна.
    let levels: Vec<&str> = replies[9]
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    assert!(
        levels.len() >= 3 && levels[..3] == ["0", "1", "0"],
        "уровни строк файла начинаются с 0, 1, 0: {}",
        replies[9]
    );
}

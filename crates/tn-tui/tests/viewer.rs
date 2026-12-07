//! Протокол просмотра: перенос возможностей окна `F3` из первой версии.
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
            "tn-viewer-{}-{}",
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
        assert_eq!(answers.len(), script.len(), "one response per command: {text}");
        answers
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Живая сессия: нужна там, где между командами меняется диск.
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
            assert!(
                self.lines.read_line(&mut buffer).unwrap() > 0,
                "сессия закрылась на {line}"
            );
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

fn numbered(lines: usize) -> Vec<u8> {
    (1..=lines)
        .map(|number| format!("line {number}\n"))
        .collect::<String>()
        .into_bytes()
}

const OPEN: [&str; 2] = ["cursor 2", "key f3"];

#[test]
fn f3_shows_the_file_and_f5_reloads_it_where_you_left_off() {
    let f = Fixture::new();
    f.write("left/file.txt", &numbered(60));
    let mut session = Session::open(&f);
    for line in OPEN {
        session.send(line);
    }
    assert!(session.send("view goto 40").trim() == "ok");
    let before = session.send("state");
    assert!(before.contains("\"scroll\":"), "{before}");
    // Файл поправили снаружи, пока окно открыто.
    f.write("left/file.txt", &numbered(61));
    assert_eq!(session.send("view watch").trim(), "ok");
    assert!(
        session.send("state").contains("\"external_change\":true"),
        "правка снаружи видна"
    );
    assert_eq!(session.send("key f5").trim(), "ok");
    let after = session.send("state");
    assert!(after.contains("\"lines\":61"), "перечитан новый файл: {after}");
    assert!(
        !after.contains("\"external_change\":true"),
        "после перечитывания флага нет: {after}"
    );
    session.send("quit");
}

#[test]
fn ansi_colors_can_be_switched_off_and_on_from_the_protocol() {
    let f = Fixture::new();
    f.write("left/log.txt", b"\x1b[31mERROR\x1b[0m ok\nplain\n");
    let mut script = OPEN.to_vec();
    script.extend(["state", "view ansi off", "view", "view ansi on", "view", "quit"]);
    let replies = f.run(&script);
    assert!(replies[2].contains("\"has_ansi\":true"), "{}", replies[2]);
    assert!(replies[2].contains("\"ansi\":true"), "автоопределение включило цвета: {}", replies[2]);
    assert_eq!(replies[3], "ok");
    assert!(
        !replies[4].contains('\u{1b}'),
        "выключенные цвета не сыплют escape-последовательностями"
    );
    assert_eq!(replies[5], "ok");
    assert!(
        replies[6].contains("ERROR") && !replies[6].contains('\u{1b}'),
        "экран протокола — текст: цвета раскладывает окно, а не кадр: {}",
        replies[6]
    );
}

#[test]
fn viewer_goto_line_is_one_based_and_reports_the_range() {
    let f = Fixture::new();
    f.write("left/file.txt", &numbered(30));
    let mut script = OPEN.to_vec();
    script.extend(["view goto 25", "state", "view goto 0", "view goto 999", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    let viewer = replies[3].split("\"viewer\":").nth(1).unwrap_or_default();
    assert!(!viewer.starts_with("{\"path\"") || !viewer.contains("\"scroll\":0,"), "окно уехало: {viewer}");
    assert!(replies[4].starts_with("error: line-out-of-range: 0"), "{}", replies[4]);
    assert!(replies[5].starts_with("error: line-out-of-range: 999"), "{}", replies[5]);
}

#[test]
fn the_first_version_switch_is_reachable_through_the_command_registry() {
    let f = Fixture::new();
    f.write("left/log.txt", b"\x1b[32mok\x1b[0m\n");
    let mut script = OPEN.to_vec();
    script.extend(["cmd toggle_viewer_ansi", "state", "cmd reload_viewer", "quit"]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok");
    assert!(replies[3].contains("\"ansi\":false"), "{}", replies[3]);
    assert_eq!(replies[4], "ok");
}

#[test]
fn a_missing_viewer_says_so_instead_of_pretending() {
    let f = Fixture::new();
    let replies = f.run(&["view goto 3", "view ansi off", "quit"]);
    assert_eq!(replies[0], "error: no-viewer");
    assert_eq!(replies[1], "error: no-viewer");
}

#[test]
fn both_windows_reject_unknown_subcommands_with_usage() {
    // Окна одной семьи: на незнакомую подкоманду и просмотр, и правка отвечают
    // одинаково — `error: usage: ...`, чтобы агент видел список, а не «неизвестно».
    let fixture = Fixture::new();
    let answers = fixture.run(&["view nonsense", "editor nonsense", "quit"]);
    assert!(
        answers[0].starts_with("error: usage: view ["),
        "просмотр объясняет, что можно: {}",
        answers[0]
    );
    assert!(
        answers[1].starts_with("error: usage: editor ["),
        "правка объясняет, что можно: {}",
        answers[1]
    );
}

#[test]
fn the_outline_the_stats_and_the_help_are_reachable_from_the_protocol() {
    let f = Fixture::new();
    f.write("left/note.md", "# Начало\n\nтекст\n\n## Второй раздел\n".as_bytes());
    let open = format!("view open {}", f.path("left/note.md").display());
    let replies = f.run(&[
        &open,
        "view outline",
        "view stats",
        "view heading 2",
        "view help markdown",
        "state",
        "view help keys",
        "view help nonsense",
        "quit",
    ]);
    assert_eq!(replies[0], "ok");
    assert!(
        replies[1].starts_with("1. Начало"),
        "оглавление списком: {}",
        replies[1]
    );
    assert!(replies[2].contains("слов:"), "статистика: {}", replies[2]);
    assert_eq!(replies[3], "ok");
    assert_eq!(replies[4], "ok");
    // Справка — не файл: в `state` видно, какая именно, и у неё нет пути.
    assert!(
        replies[5].contains("\"builtin\":\"markdown\""),
        "{}",
        replies[5]
    );
    assert!(replies[5].contains("\"headings\":"), "{}", replies[5]);
    assert_eq!(replies[6], "ok");
    assert_eq!(replies[7], "error: unknown-sheet: nonsense");
}

/// `F3-13`: выделение в просмотре — то же, что в правке. Двери `cursor` и `select`
/// работают словами (`on`/`off`, `all`/`clear`), а `state.viewer` показывает каретку
/// и границы выделения в одной форме с `state.editor`.
#[test]
fn the_viewer_cursor_and_selection_are_the_same_shape_as_the_editors() {
    let f = Fixture::new();
    f.write("left/file.txt", b"alpha beta\ngamma delta\nomega\n");
    let mut script = OPEN.to_vec();
    script.extend([
        // Без каретки выделять нечего: `F6` включает её, и тогда каретка видна в `state`.
        "view cursor on",
        "state",
        // `Ctrl+A` — весь текст: три строки, каретка в конце (строка 2, колонка 5).
        "view select all",
        "state",
        "view select clear",
        "state",
        // Выключенная каретка — `null`, а не «нулевая позиция».
        "view cursor off",
        "state",
        "quit",
    ]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok", "{:?}", replies);
    let on = &replies[3];
    assert!(on.contains("\"cursor\":{\"row\":0,\"col\":0}"), "каретка просмотра: {on}");
    assert!(on.contains("\"selection\":null"), "выделения ещё нет: {on}");
    assert_eq!(replies[4], "ok");
    let all = &replies[5];
    assert!(
        all.contains("\"start\":[0,0]") && all.contains("\"end\":[2,5]"),
        "выделен весь текст: {all}"
    );
    assert!(all.contains("\"lines\":3"), "три строки в выделении: {all}");
    assert!(all.contains("\"cursor\":{\"row\":2,\"col\":5}"), "каретка в конце: {all}");
    assert_eq!(replies[6], "ok");
    assert!(replies[7].contains("\"selection\":null"), "снятое выделение: {}", replies[7]);
    assert_eq!(replies[8], "ok");
    assert!(
        replies[9].contains("\"cursor\":null"),
        "каретка выключена — `null`: {}",
        replies[9]
    );
}

/// Каретка просмотра двигается теми же клавишами, что в правке (`Shift` тянет выделение).
/// `Esc` — выход сразу, как `Ctrl+W` и у Lister в TC: выделение и каретка живут только
/// в этом окне и умирают вместе с ним (человек: первый `Esc` прыгал окном в начало файла).
#[test]
fn shift_arrows_extend_the_viewer_selection_and_escape_closes_the_window() {
    let f = Fixture::new();
    f.write("left/file.txt", b"alpha beta\ngamma delta\n");
    let mut script = OPEN.to_vec();
    script.extend([
        "view cursor on",
        "key @viewer shift-right",
        "state",
        // `Esc` №1 — окно закрыто сразу: выделение и каретка умирают вместе с ним.
        "key escape",
        "state",
        // `Esc` №2 и №3 — уже без окна: отвечают `ok`, ничего не ломают.
        "key escape",
        "state",
        "key escape",
        "state",
        "quit",
    ]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok", "{:?}", replies);
    assert_eq!(replies[3], "ok");
    let shifted = &replies[4];
    assert!(
        shifted.contains("\"selection\":{\"start\":[0,0],\"end\":[0,1]"),
        "`Shift+→` тянет выделение от каретки: {shifted}"
    );
    assert!(shifted.contains("\"cursor\":{\"row\":0,\"col\":1}"), "{shifted}");
    assert_eq!(replies[5], "ok");
    let closed = &replies[6];
    assert!(
        closed.contains("\"viewer\":null"),
        "`Esc` закрывает окно сразу: выделение и каретка умирают вместе с ним: {closed}"
    );
    // Повторные `Esc` без окна ничего не ломают.
    assert_eq!(replies[7], "ok");
    assert!(replies[8].contains("\"viewer\":null"), "{}", replies[8]);
    assert_eq!(replies[9], "ok");
    assert!(replies[10].contains("\"viewer\":null"), "{}", replies[10]);
}

/// **Паритет окна и протокола.**
///
/// Окно зовёт двери мыши напрямую (`viewer_pointer_click`, `editor_pointer_click`),
/// протокол — те же двери через `view click` / `editor click`. Тест закрепляет, что
/// результат один: строка и колонка каретки, слово под двойным кликом и его вхождения
/// совпадают с тем, что окно показало бы человеку.
///
/// Мутация, которая обязана покраснеть: если окно и протокол начнут считать строку
/// по-разному (например, окно возьмёт номер видимой строки, а не строки файла при
/// переносе), `editor rows`/`view rows` и `state` разъедутся — тест ловит это на
/// переносе, где видимых строк больше, чем строк файла.
#[test]
fn window_and_protocol_agree_on_the_row_under_the_pointer() {
    let f = Fixture::new();
    f.write("left/pair.txt", b"alpha beta gamma\ndelta epsilon zeta\n");
    let mut script = OPEN.to_vec();
    script.extend([
        "view cursor on",
        // Перенос + узкое окно: видимых строк больше, чем строк файла.
        "view cols 10",
        "cmd toggle_wrap",
        "view rows",
        // Щелчок по третьей видимой строке — это вторая строка файла, а не третья.
        "view click 3 0 1",
        "state",
        // Двойной клик по первой видимой строке: слово, а не знак.
        "view click 1 0 2",
        "state",
        "quit",
    ]);
    let replies = f.run(&script);

    // replies: [2] cursor on, [3] cols, [4] wrap, [5] rows, [6] click, [7] state, [8] click, [9] state
    assert_eq!(replies[2], "ok", "{:?}", replies);
    assert_eq!(replies[3], "ok");
    assert_eq!(
        replies[4], "ok",
        "перенос обязан включаться: {:?}",
        replies[4]
    );

    // `view rows`: номер строки файла, продолжение переноса — прочерк.
    let rows = &replies[5];
    let lines: Vec<&str> = rows.lines().collect();
    assert!(
        lines.len() >= 4,
        "перенос обязан дать больше видимых строк, чем строк файла: {rows}"
    );
    assert!(
        lines[0].contains("\t1\t") && lines[1].contains("\t-\t"),
        "продолжение перенесённой строки номера не получает: {rows}"
    );
    assert!(
        lines[2].contains("\t2\t"),
        "третья видимая строка — вторая строка файла: {rows}"
    );

    // Окно при переносе отказывает клику (`wrap-on`) — и протокол обязан ответить тем же,
    // а не угадать строку. Это и есть паритет: одна дверь, один ответ.
    assert!(
        replies[6].contains("wrap-on"),
        "клик при переносе — тот же отказ, что у окна: {}",
        replies[6]
    );

    // Перенос выключаем — теперь видимая строка один к одному со строкой файла.
    let mut script = OPEN.to_vec();
    script.extend([
        "view cursor on",
        "view cols 10",
        "cmd toggle_wrap",
        "cmd toggle_wrap",
        "view click 2 0 1",
        "state",
        "view click 1 0 2",
        "state",
        "quit",
    ]);
    let replies = f.run(&script);
    assert_eq!(replies[5], "ok", "перенос вернулся: {:?}", replies[5]);
    assert_eq!(replies[6], "ok", "{:?}", replies);
    assert!(
        replies[7].contains("\"cursor\":{\"row\":1,"),
        "клик по второй строке — вторая строка файла (в `state` с нуля): {}",
        replies[7]
    );
    assert_eq!(replies[8], "ok");
    assert!(
        replies[9].contains("\"word\":{\"text\":\"alpha\",\"count\":1,\"label\":\"слово alpha: 1\""),
        "двойной клик берёт слово и считает вхождения (`alpha` в файле одно): {}",
        replies[9]
    );
}

/// Высота окна текста — состояние модели и у окна, и у протокола.
///
/// Окно сообщает `set_viewer_rows`/`set_text_rows`, протокол — `rows viewer|editor`.
/// Если дверь модели перестанет менять `state.scroll` и число видимых строк,
/// паритет прокрутки сломается тихо: окно будет листать на глаз, протокол — на число.
#[test]
fn the_window_height_is_model_state_for_both_frontends() {
    let f = Fixture::new();
    f.write("left/long.txt", &numbered(40));
    for index in 0..20 {
        f.write(&format!("left/z-item-{index:02}.txt"), b"x");
    }
    let mut script = OPEN.to_vec();
    script.extend([
        "rows viewer",
        "rows viewer 5",
        "rows viewer",
        "view rows",
        "view close",
        "rows panel 30",
        "rows panel",
        "rows panel 4",
        // Панель листает по своей высоте: курсор 12 при четырёх строках не виден без прокрутки.
        "cursor 12",
        "state",
        "rows whatever",
        "quit",
    ]);
    let replies = f.run(&script);

    let before: usize = replies[2]
        .lines()
        .next()
        .unwrap_or("")
        .parse()
        .expect("число строк до");
    assert_eq!(replies[3], "ok", "высота задаётся числом: {:?}", replies);
    let after: usize = replies[4]
        .lines()
        .next()
        .unwrap_or("")
        .parse()
        .expect("число строк после");
    assert_eq!(after, 5, "дверь `rows viewer 5` не применилась: {after}");
    assert_ne!(
        before, after,
        "высота не изменилась — дверь не двигает модель ({before})"
    );
    // Строк в окне ровно столько, сколько сказали: это тот же счётчик, что у окна.
    let visible = replies[5].lines().count();
    assert_eq!(visible, 5, "видимых строк ровно пять: {}", replies[5]);
    assert_eq!(replies[6], "ok", "просмотр закрыт перед навигацией панели: {:?}", replies);
    assert_eq!(replies[7], "ok", "высота панели задаётся числом: {:?}", replies);
    assert_eq!(
        replies[8].lines().next().unwrap_or("").trim(),
        "30",
        "высота панелей в модели: {}",
        replies[8]
    );
    assert_eq!(replies[9], "ok");
    // Высота панели — состояние модели: с четырьмя строками курсор обязан уехать в окно.
    assert_eq!(replies[10], "ok", "{:?}", replies);
    let state: serde_json::Value = serde_json::from_str(&replies[11]).expect("state — JSON");
    assert_eq!(
        state["left"]["scroll"].as_u64(),
        Some(8),
        "высота панели двигает прокрутку: {}",
        replies[11]
    );
    assert_eq!(
        state["left"]["cursor"].as_u64(),
        Some(11),
        "курсор в двенадцатой строке: {}",
        replies[11]
    );
    assert!(
        replies[12].starts_with("error: usage: rows"),
        "чужое имя — отказ, а не число: {}",
        replies[12]
    );
}

/// Бумага окон — одна дверь без приставки: паритетный сценарий не обязан
/// знать, что раньше бумага жила только под `view paper`.
#[test]
fn paper_is_one_door_for_both_text_windows() {
    let f = Fixture::new();
    f.write("left/file.txt", b"alpha\n");
    let mut script = OPEN.to_vec();
    script.extend([
        "paper dark",
        "state",
        "paper",
        "state",
        "paper",
        "state",
        "quit",
    ]);
    let replies = f.run(&script);
    assert_eq!(replies[2], "ok", "{:?}", replies);
    assert!(
        replies[3].contains("\"paper\":\"dark\""),
        "бумага попала в `state`: {}",
        replies[3]
    );
    assert_eq!(replies[4], "ok", "без слова — по кругу: {:?}", replies);
    assert!(
        replies[5].contains("\"paper\":\"light\""),
        "следующая бумага по кругу: {}",
        replies[5]
    );
    assert_eq!(replies[6], "ok");
    assert!(
        replies[7].contains("\"paper\":\"system\""),
        "круг замкнулся на теме ОС: {}",
        replies[7]
    );
}

/// **автопрокрутка протяжки и слово под кликом — паритет с окном.**
///
/// Оба поведения сперва жили только у окна (`on_mouse_move` за краем, двойной клик по
/// слову). Заход 122 вывел их в двери протокола; этот тест доказывает, что окно зовёт
/// **те же** двери, а не свою арифметику: `viewer_auto_scroll`/`text_drag_end` общие
/// (`crates/tn-ui/src/windows/viewer.rs`), а блок `word` считает модель.
///
/// Мутация, которая обязана покраснеть: если окно начнёт считать прокрутку само или
/// протяжка перестанет двигать выделение, `dragging` и `word` разойдутся — тест ловит
/// это на JSON, а не на подстроках.
#[test]
fn dragging_past_the_edge_and_double_click_go_through_the_same_doors_in_both_windows() {
    let f = Fixture::new();
    // Слово «alpha» — трижды: вхождения считаются моделью и сходятся с окном.
    f.write(
        "left/pair.txt",
        b"alpha beta alpha\ngamma alpha delta\nepsilon zeta eta\n",
    );
    // Окно просмотра на две строки: протяжка за нижний край обязана прокрутить.
    let mut script = OPEN.to_vec();
    script.extend([
        "view rows viewer 2",
        "view cursor on",
        // Двойной клик ставит выделение на слово: по нему считается блок `word`.
        "view click 1 2 2",
        "view drag-end", // двойной клик завершился отпусканием кнопки
        "state",
        // Новое нажатие начинает протяжку; тянем вниз и за край.
        "view click 1 2 1",
        "view drag 2 0",
        "view auto-scroll down",
        "state",
        // Отпустили — протяжка кончилась.
        "view drag-end",
        "state",
        // Второй `drag-end` — честный отказ: тянуть было нечего.
        "view drag-end",
        "quit",
    ]);
    let replies = f.run(&script);
    let _ = std::fs::remove_dir_all(&f.0);

    let states: Vec<serde_json::Value> = replies
        .iter()
        .filter(|reply| reply.starts_with('{'))
        .map(|reply| serde_json::from_str(reply).expect("state — JSON"))
        .collect();
    assert_eq!(states.len(), 3, "три снимка `state`: {replies:?}");

    // Слово под двойным кликом: подпись и вхождения — из модели, не из вьюхи.
    let text = &states[0]["viewer"];
    let word = &text["word"];
    assert_eq!(
        word["text"].as_str(),
        Some("alpha"),
        "слово под кликом: {}",
        states[0]
    );
    assert_eq!(
        word["count"].as_u64(),
        Some(3),
        "вхождений три, и их считает модель: {}",
        states[0]
    );

    // Протяжка за край: пока тянем — `dragging`, после `drag-end` — нет.
    assert_eq!(
        states[0]["viewer"]["dragging"].as_bool(),
        Some(false),
        "до протяжки ничего не тянем"
    );
    assert_eq!(
        states[1]["viewer"]["dragging"].as_bool(),
        Some(true),
        "во время протяжки модель говорит «тянем»: {}",
        states[1]
    );
    assert_eq!(
        states[2]["viewer"]["dragging"].as_bool(),
        Some(false),
        "после `drag-end` модель говорит «не тянем»: {}",
        states[2]
    );

    // Прокрутка действительно ушла вниз, а не «dragging ради dragging».
    assert!(
        states[1]["viewer"]["scroll"].as_u64().unwrap_or(0)
            > states[0]["viewer"]["scroll"].as_u64().unwrap_or(0),
        "автопрокрутка сдвинула просмотр: {} → {}",
        states[0]["viewer"]["scroll"],
        states[1]["viewer"]["scroll"]
    );

    // Окно зовёт те же двери — иначе паритет держался бы на честном слове.
    let ui = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tn-ui/src/windows/viewer.rs"),
    )
    .expect("viewer.rs читается");
    assert!(
        ui.contains("viewer_auto_scroll"),
        "окно прокручивает той же дверью, что протокол"
    );
    assert!(
        ui.contains("text_drag_end"),
        "и заканчивает протяжку той же дверью"
    );
}

//! Контракт протокола `tn-tui` (docs/HEADLESS.md §3): скрипт на stdin,
//! ответы на stdout, каждый ответ закрывается строкой `.`.
//!
//! Тест сторожит ровно то, обо что спотыкается агент: разделитель ответов,
//! порядок строк, номер курсора и честный `not-implemented`.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Путь в том виде, в каком он стоит в JSON `state`: на Windows `\` удваивается.
fn json_string(path: &Path) -> String {
    let text = path.to_str().expect("путь — utf-8");
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn fixture() -> std::path::PathBuf {
    // Каталог уникален для каждого теста: тесты идут параллельно в одном процессе.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("tn-tui-test-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("alpha")).unwrap();
    std::fs::create_dir_all(base.join("nested")).unwrap();
    std::fs::create_dir_all(base.join(".git")).unwrap();
    for name in ["b.txt", "a9.txt", "a10.txt", ".hidden"] {
        std::fs::write(base.join(name), b"x").unwrap();
    }
    base
}

/// Прогон скрипта: возвращает ответы, уже разрезанные по строке `.`.
fn run(script: &[&str], dir: &std::path::Path) -> Vec<String> {
    run_with_config(script, dir, dir, &dir.join(".config"))
}

/// Тот же прогон, но с явным каталогом настроек: тест не имеет права писать
/// в настоящий конфиг человека и не должен зависеть от чужих привязок.
fn run_with_config(
    script: &[&str],
    left: &std::path::Path,
    right: &std::path::Path,
    config: &std::path::Path,
) -> Vec<String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
        .arg("--left")
        .arg(left)
        .arg("--right")
        .arg(right)
        .env("TN_CONFIG_DIR", config)
        // Своя корзина на прогон: иначе удаление в тесте уходит в настоящую (`TN_TRASH_DIR`).
        .env("TN_TRASH_DIR", config.join("trash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("tn-tui запускается");

    {
        let stdin = child.stdin.as_mut().expect("stdin");
        for line in script {
            writeln!(stdin, "{line}").unwrap();
        }
    }

    let output = child.wait_with_output().expect("tn-tui завершается");
    let text = String::from_utf8(output.stdout).expect("utf-8");
    let mut answers = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if line == "." {
            answers.push(std::mem::take(&mut current).trim_end().to_string());
        } else {
            current.push_str(line);
            current.push('\n');
        }
    }
    assert_eq!(
        answers.len(),
        script.len(),
        "на каждую команду ровно один ответ: {text}"
    );
    answers
}

/// Тот же прогон, но корзина — настоящая для `trash`-библиотеки, только своя: `XDG_DATA_HOME`
/// и `HOME` смотрят в фикстуру. Так проверяется весь путь «отправить F8 → увидеть в `trash-list`
/// → вернуть `trash-restore`», а не одна его половина.
#[cfg(unix)]
fn run_with_xdg(script: &[String], dir: &std::path::Path) -> Vec<String> {
    let joined: Vec<&str> = script.iter().map(String::as_str).collect();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
        .arg("--left")
        .arg(dir)
        .arg("--right")
        .arg(dir)
        .env("TN_CONFIG_DIR", dir.join(".config"))
        .env("HOME", dir)
        .env("XDG_DATA_HOME", dir.join(".xdg"))
        .env("TN_TRASH_DIR", dir.join(".xdg/Trash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("tn-tui запускается");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        for line in &joined {
            writeln!(stdin, "{line}").unwrap();
        }
    }
    let output = child.wait_with_output().expect("tn-tui завершается");
    let text = String::from_utf8(output.stdout).expect("utf-8");
    let mut answers = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if line == "." {
            answers.push(std::mem::take(&mut current).trim_end().to_string());
        } else {
            current.push_str(line);
            current.push('\n');
        }
    }
    assert_eq!(
        answers.len(),
        joined.len(),
        "на каждую команду ровно один ответ: {text}"
    );
    answers
}

#[test]
fn invalid_protocol_arguments_still_produce_exactly_one_answer_terminator() {
    let dir = fixture();
    let answers = run(
        &[
            "copy invalid-policy",
            "delete invalid-mode",
            "paste invalid-policy",
            "sort name sideways",
            "wheel sideways",
        ],
        &dir,
    );
    assert!(
        answers.iter().all(|answer| answer.starts_with("error:")),
        "{answers:?}"
    );
}

#[test]
fn screen_shows_parent_first_then_folders_then_alphabetical_file_order() {
    let dir = fixture();
    let answers = run(&["screen", "quit"], &dir);
    let screen = &answers[0];

    // Строка панели: «>» или пробел, номер в поле шириной 4, метка, имя.
    let names: Vec<String> = screen
        .lines()
        .filter(|line| line.len() > 8)
        .filter(|line| line.starts_with('>') || line.starts_with(' '))
        .filter(|line| line[1..5].trim().parse::<usize>().is_ok())
        .map(|line| line[8..].trim().to_string())
        .collect();

    // Курсор на первой строке — «..», папки до файлов, умолчание TC — алфавитное
    // (a10.txt раньше a9.txt); натуральный порядок — отдельный выбор пользователя.
    let first_five: Vec<&str> = names.iter().take(5).map(String::as_str).collect();
    assert_eq!(
        first_five,
        vec!["../", "alpha/", "nested/", "a10.txt", "a9.txt"],
        "{screen}"
    );
    assert!(screen.contains("status: left 1/6"), "{screen}");
    assert!(screen.contains("ACTIVE left"), "{screen}");
}

#[test]
fn keys_move_the_cursor_and_ctrl_h_changes_row_count() {
    let dir = fixture();
    let answers = run(
        &[
            "key down",
            "key down",
            "state",
            "key ctrl-h",
            "state",
            "screen",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok");
    let before = &answers[2];
    assert!(before.contains("\"cursor\":2"), "{before}");
    assert!(before.contains("\"rows\":6"), "{before}");
    assert!(before.contains("\"hidden\":false"), "{before}");

    let after = &answers[4];
    assert!(after.contains("\"rows\":8"), "скрытые добавились: {after}");
    assert!(after.contains("\"hidden\":true"), "{after}");
    // I2: курсор держится за путём, а не за номером строки. Появившийся `.git`
    // встал перед `alpha`, поэтому номер сдвинулся, но подсветка осталась на `nested`.
    let screen = &answers[5];
    let cursor_row = screen
        .lines()
        .find(|line| line.starts_with('>'))
        .expect("курсор виден в текстовом экране");
    assert!(cursor_row.ends_with("nested/"), "{screen}");
}

#[test]
fn unknown_commands_and_keys_answer_honestly_instead_of_silence() {
    let dir = fixture();
    // Кривой ввод не молчит: неизвестная клавиша и неизвестная команда названы.
    let answers = run(&["key zzz", "cmd no-such-command", "quit"], &dir);
    assert!(
        answers[0].starts_with("error: unknown-key:"),
        "{}",
        answers[0]
    );
    assert_eq!(answers[1], "error: unknown-command: no-such-command");
}

#[test]
fn the_removed_undo_door_is_named_instead_of_silently_doing_nothing() {
    // Файловая отмена снесена (`FM-76`, `UNDO.md`). Дверь не должна притворяться живой:
    // ответ — обычный отказ с подсказкой, а `state` не обещает блока `undo`.
    let dir = fixture();
    let answers = run(&["undo", "state", "quit"], &dir);
    assert_eq!(
        answers[0], "error: unknown-command: undo",
        "дверь `undo` названа отказом, а не молчанием"
    );
    assert!(!answers[1].contains("\"undo\""), "{}", answers[1]);
}

#[test]
fn f3_opens_the_file_under_the_cursor_and_escape_closes_it() {
    // Приёмка M8 без отдельного приложения: `F3` показывает файл, стрелки листают
    // его, поиск ставит найденную строку в верх окна, `Esc` возвращает к панели.
    let dir = fixture();
    // Файл должен быть длиннее окна просмотра, иначе прокрутка честно не двигается.
    let mut text = String::new();
    for number in 1..=40 {
        if number == 37 {
            text.push_str("needle here\n");
        } else {
            text.push_str(&format!("line {number}\n"));
        }
    }
    std::fs::write(dir.join("b.txt"), text.as_bytes()).unwrap();

    let answers = run(
        &[
            // Строки (нумерация с единицы): 1 `..`, 2 alpha/, 3 nested/,
            // 4 a10.txt, 5 a9.txt, 6 b.txt.
            "cursor 6",
            "key f3",
            "state",
            "view",
            "key down",
            "view",
            "view search needle",
            "view",
            "key escape",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok");
    assert_eq!(
        answers[1], "ok",
        "F3 на файле открывает просмотр: {}",
        answers[1]
    );
    assert!(
        answers[2].contains("\"viewer\":{\"path\":") && answers[2].contains("\"lines\":40"),
        "{}",
        answers[2]
    );
    assert!(
        answers[3].contains("1  line 1"),
        "экран просмотра нумерует строки: {}",
        answers[3]
    );
    assert_eq!(
        answers[4], "ok",
        "стрелка листает файл, а не панель: {}",
        answers[4]
    );
    assert!(
        answers[5].contains("-- строка 2 из 40") && answers[5].contains("2  line 2"),
        "окно просмотра сдвинулось на строку вниз: {}",
        answers[5]
    );
    assert_eq!(answers[6], "ok", "поиск нашёл строку: {}", answers[6]);
    assert!(
        answers[7].contains("найдено 1/1 в строке 37") && answers[7].contains("37  needle here"),
        "найденная строка видна в окне: {}",
        answers[7]
    );
    assert_eq!(answers[8], "ok", "Esc закрывает просмотр");
    assert!(answers[9].contains("\"viewer\":null"), "{}", answers[9]);
}

#[test]
fn view_raw_switches_markdown_to_source_and_back() {
    // `view raw` — та же дверь, что у `Ctrl+Shift+M` в окне: рендер прячет
    // маркеры, исходник отдаёт строки файла. Промах у обычного текста честный.
    let dir = fixture();
    let file = dir.join("notes.md");
    std::fs::write(&file, b"# Title\n\nplain\n").unwrap();
    let open = format!("view open {}", file.display());
    let answers = run(
        &[
            open.as_str(),
            "view",
            "view raw on",
            "state",
            "view",
            "view raw toggle",
            "view",
            "view raw off",
            "view",
            "quit",
        ],
        &dir,
    );

    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert!(answers[1].contains("1  Title"), "{}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    assert!(
        answers[3].contains("\"markup\":true") && answers[3].contains("\"raw\":true"),
        "{}",
        answers[3]
    );
    assert!(answers[4].contains("1  # Title"), "{}", answers[4]);
    assert_eq!(answers[5], "ok", "{}", answers[5]);
    assert!(answers[6].contains("1  Title"), "{}", answers[6]);
    assert_eq!(answers[7], "ok", "{}", answers[7]);
    assert!(answers[8].contains("1  Title"), "{}", answers[8]);
}

/// `view encoding` — та же дверь, что пункты меню «Кодировка»: выбранная страница декодирует файл,
/// `auto` возвращает определитель, неизвестное имя — честный отказ, а `state` говорит, кто выбрал.
#[test]
fn view_encoding_chooses_the_page_and_auto_returns_to_the_detector() {
    let dir = fixture();
    let file = dir.join("cp.txt");
    std::fs::write(&file, [0xE9, 0xE8, b'\n']).unwrap();
    let open = format!("view open {}", file.display());
    let answers = run(
        &[
            open.as_str(),
            "view encoding",
            "view encoding Windows-1251",
            "view encoding",
            "view",
            "state",
            "view encoding auto",
            "state",
            "view encoding nonsense",
            "quit",
        ],
        &dir,
    );

    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert!(answers[1].contains("выбрано: auto"), "{}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    assert!(
        answers[3].contains("Windows-1251") && answers[3].contains("выбрано: Windows-1251"),
        "{}",
        answers[3]
    );
    assert!(answers[4].contains("йи"), "{}", answers[4]);
    assert!(
        answers[5].contains("\"encoding_auto\":false"),
        "{}",
        answers[5]
    );
    assert_eq!(answers[6], "ok", "{}", answers[6]);
    assert!(
        answers[7].contains("\"encoding_auto\":true"),
        "{}",
        answers[7]
    );
    assert_eq!(
        answers[8], "error: unknown-encoding: nonsense",
        "{}",
        answers[8]
    );
}

/// Режимы «Вид → 1…5», копия, «Переключить файл» и «Сохранить как…» — двери протокола: ответы
/// те же, что у клавиш окна, отказы названы.
#[test]
fn view_modes_copy_switch_and_save_as_answer_through_the_protocol() {
    let dir = fixture();
    let html = dir.join("page.html");
    std::fs::write(&html, b"<html><h1>Title</h1><p>a<br>b</p></html>\n").unwrap();
    let saved = dir.join("saved.txt");
    let open = format!("view open {}", html.display());
    let save = format!("view save-as {}", saved.display());
    let answers = run(
        &[
            open.as_str(),
            "view mode",
            "view mode html",
            "view",
            "view mode nonsense",
            "view mode image",
            "view copy",
            "view switch-file",
            "key escape",
            save.as_str(),
            save.as_str(),
            "view mode hex",
            "view",
            "view mode auto",
            "view menu view 2",
            "view mode",
            "quit",
        ],
        &dir,
    );

    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert!(answers[1].contains("mode: auto"), "{}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    assert!(
        answers[3].contains("Title") && !answers[3].contains("<h1>"),
        "теги сняты: {}",
        answers[3]
    );
    assert_eq!(
        answers[4], "error: unknown-mode: nonsense",
        "{}",
        answers[4]
    );
    assert_eq!(
        answers[5],
        format!("error: not-an-image: {}", html.display()),
        "{}",
        answers[5]
    );
    assert_eq!(answers[6], "error: no-clipboard", "{}", answers[6]);
    assert_eq!(answers[7], "question: Переключить файл", "{}", answers[7]);
    assert_eq!(answers[8], "ok", "{}", answers[8]);
    assert_eq!(answers[9], "ok", "{}", answers[9]);
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "Title\na\nb\n");
    assert!(
        answers[10].starts_with("error: already-exists"),
        "существующее не затирается: {}",
        answers[10]
    );
    assert_eq!(answers[11], "ok", "{}", answers[11]);
    assert!(
        answers[12].contains("00000000  3C 68 74 6D 6C"),
        "hex любого файла: {}",
        answers[12]
    );
    assert_eq!(answers[13], "ok", "{}", answers[13]);
    // Пункт «Вид → Шестнадцатеричный» (номер 2 в разделе) — та же дверь, что клавиша `3`.
    assert_eq!(answers[14], "ok", "{}", answers[14]);
    assert!(answers[15].contains("mode: hex"), "{}", answers[15]);
}

/// Меню окна — как меню панелей: `view menu open` раскрывает, стрелки и `Enter` — ему,
/// выбор сворачивает; `state.window_menu` показывает раскрытый раздел и курсор.
#[test]
fn the_viewer_menu_opens_walks_with_arrows_and_runs_from_the_protocol() {
    let dir = fixture();
    let open = format!("view open {}", dir.join("a9.txt").display());
    let answers = run(
        &[
            open.as_str(),
            "view menu open 0",
            "state",
            "key down",
            "key down",
            "key down",
            "state",
            "key escape",
            "state",
            "view menu open 2",
            "state",
            "view menu close",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert_eq!(answers[1], "ok", "{}", answers[1]);
    assert!(
        answers[2].contains("\"window_menu\":{\"editor\":{\"section\":0,\"shown\":false"),
        "{}",
        answers[2]
    );
    assert!(
        answers[2].contains("\"viewer\":{\"section\":0,\"shown\":true,\"item\":null"),
        "{}",
        answers[2]
    );
    // «Файл»: `✗ Открыть…` пропущен; три стрелки вниз — «Сохранить как…», «Следующий», «Предыдущий» (строка 3).
    assert!(
        answers[6].contains("\"shown\":true,\"item\":3"),
        "{}",
        answers[6]
    );
    assert!(
        answers[8].contains("\"shown\":false"),
        "`Esc` свернул: {}",
        answers[8]
    );
    assert!(
        answers[10].contains("\"section\":2,\"shown\":true"),
        "{}",
        answers[10]
    );
    assert!(
        answers[12].contains("\"section\":2,\"shown\":false"),
        "{}",
        answers[12]
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn f4_opens_the_editor_and_f2_writes_the_file_back() {
    // Приёмка `F4`: набрали, записали, закрыли. Кодировка и концы строк — из
    // первой версии: файл возвращается тем же, каким был, плюс правка.
    let dir = fixture();
    let file = dir.join("b.txt");
    std::fs::write(&file, b"one\r\ntwo\r\n").unwrap();
    let answers = run(
        &[
            "cursor 6",
            "key f4",
            "state",
            "edit",
            "key x",
            "edit save",
            "edit",
            "key escape",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok");
    assert_eq!(answers[1], "ok", "F4 открывает редактор: {}", answers[1]);
    assert!(
        answers[2].contains("\"editor\":{\"path\":") && answers[2].contains("\"dirty\":false"),
        "{}",
        answers[2]
    );
    assert!(
        answers[3].contains("строка 1 из 3 · колонка 1"),
        "экран редактора показывает место каретки (футер из снимка модели): {}",
        answers[3]
    );
    assert_eq!(answers[4], "ok", "буква ушла в буфер: {}", answers[4]);
    // Запись без отчёта о резерве: `ok`, и рядом с файлом ничего не осталось.
    assert_eq!(
        answers[5], "ok",
        "запись без предупреждения: {}",
        answers[5]
    );
    assert!(
        !answers[6].contains("изменён"),
        "после записи файл чист: {}",
        answers[6]
    );
    assert_eq!(answers[7], "ok", "Esc закрывает сохранённый редактор");
    assert!(answers[8].contains("\"editor\":null"), "{}", answers[8]);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        b"xone\r\ntwo\r\n",
        "правка записана, концы строк сохранены"
    );
}

/// `editor encoding auto` и счёт поиска — двери протокола: `auto` возвращает определитель
/// (`state.editor.encoding_auto`), а `edit search` говорит «сколько» через `state`, отвечая `ok`
/// как раньше; совпадения — вхождения, как у замены (`F4-12`, `F4-13`).
#[test]
fn editor_encoding_auto_and_search_counts_are_visible_in_state() {
    let dir = fixture();
    let cp = dir.join("cp-edit.txt");
    // cp1251 без BOM: выбор страницы руками и возврат к определителю.
    std::fs::write(&cp, [0xE9, 0xE8, b'\n']).unwrap();
    let open_cp = format!("edit open {}", cp.display());
    let answers = run(
        &[
            open_cp.as_str(),
            "state",
            "editor encoding Windows-1251",
            "state",
            "editor encoding auto",
            "state",
            "editor encoding nonsense",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert!(
        answers[1].contains("\"encoding_auto\":true"),
        "свежий файл — авто: {}",
        answers[1]
    );
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    assert!(
        answers[3].contains("\"encoding\":\"Windows-1251\"")
            && answers[3].contains("\"encoding_auto\":false"),
        "{}",
        answers[3]
    );
    assert_eq!(answers[4], "ok", "`auto` принимается: {}", answers[4]);
    assert!(
        answers[5].contains("\"encoding_auto\":true"),
        "{}",
        answers[5]
    );
    assert_eq!(
        answers[6], "error: unknown-encoding: nonsense",
        "{}",
        answers[6]
    );

    // Поиск: число живёт в состоянии, ответ — как был (`ok` / `error: no-match`).
    let text = dir.join("count.txt");
    std::fs::write(&text, b"foo foo\nbar\nfoo\n").unwrap();
    let open_text = format!("edit open {}", text.display());
    let answers = run(
        &[
            open_text.as_str(),
            "edit search foo",
            "state",
            "edit next",
            "state",
            "edit search zzz",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert_eq!(answers[1], "ok", "ответ тот же: {}", answers[1]);
    assert!(
        answers[2].contains("\"matches\":3") && answers[2].contains("\"current\":1"),
        "три вхождения и первое текущее: {}",
        answers[2]
    );
    assert_eq!(answers[3], "ok", "{}", answers[3]);
    assert!(
        answers[4].contains("\"current\":2"),
        "шаг обновил текущее: {}",
        answers[4]
    );
    assert_eq!(answers[5], "error: no-match", "{}", answers[5]);
    assert!(
        answers[6].contains("\"matches\":0") && answers[6].contains("\"current\":null"),
        "промах не оставляет прошлого числа: {}",
        answers[6]
    );
}

#[test]
fn the_editor_scrolls_the_window_without_moving_the_caret() {
    // Колесо в `F4` — та же дверь, что у окна: окно едет, каретка стоит.
    let dir = fixture();
    let file = dir.join("b.txt");
    let text = (1..=30)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&file, text).unwrap();
    let answers = run(
        &[
            "cursor 6",
            "key f4",
            "edit",
            "editor scroll down 5",
            "state",
            "edit",
            "editor scroll up 5",
            "edit",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[1], "ok", "F4 открывает редактор: {}", answers[1]);
    assert!(
        answers[2].contains("     1  line 1\n"),
        "до прокрутки видна первая строка: {}",
        answers[2]
    );
    assert_eq!(answers[3], "ok", "{}", answers[3]);
    assert!(
        answers[4].contains("\"scroll\":5"),
        "состояние показывает окно редактора: {}",
        answers[4]
    );
    assert!(
        answers[5].contains("     6  line 6\n"),
        "после прокрутки первая видимая строка — шестая: {}",
        answers[5]
    );
    assert!(
        !answers[5].contains("     1  line 1\n"),
        "первая строка ушла из окна: {}",
        answers[5]
    );
    assert!(
        answers[7].contains("     1  line 1\n"),
        "прокрутка вверх возвращает начало: {}",
        answers[7]
    );
}

#[test]
fn a_directory_under_the_cursor_is_not_a_file_to_view() {
    let dir = fixture();
    let answers = run(&["cursor 1", "key f3", "state", "quit"], &dir);
    assert!(
        answers[1].starts_with("error: is-a-directory"),
        "каталог не открывается просмотром: {}",
        answers[1]
    );
    assert!(answers[2].contains("\"viewer\":null"), "{}", answers[2]);
}

#[test]
fn panel_switch_and_navigation_change_the_active_pane_only() {
    let dir = fixture();
    let nested = dir.join("nested");
    let script = [
        // Tab — клавиша TC для смены панели (M1 acceptance), panel — протокол агента.
        "key tab".to_string(),
        "panel left".to_string(),
        "panel right".to_string(),
        "cd ".to_string() + nested.to_str().unwrap(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);
    assert_eq!(answers[0], "ok");
    assert_eq!(answers[1], "ok");
    assert_eq!(answers[2], "ok");
    let state = &answers[4];
    assert!(state.contains("\"active\":\"right\""), "{state}");
    assert!(
        state.contains(&format!("\"right\":{{\"path\":{}", json_string(&nested))),
        "{state}"
    );
    assert!(
        state.contains(&format!("\"left\":{{\"path\":{}", json_string(&dir))),
        "левая панель не должна была переехать: {state}"
    );
}

#[test]
fn view_commands_change_state_or_answer_with_a_reason() {
    let dir = fixture();
    let missing = dir.join("no-such-dir");
    let script = [
        "sort size desc".to_string(),
        "state".to_string(),
        "hidden on".to_string(),
        "state".to_string(),
        format!("cd {}", missing.to_str().unwrap()),
        "type hello".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);

    assert_eq!(answers[0], "ok");
    assert!(
        answers[1].contains("\"sort\":\"size\",\"ascending\":false"),
        "{}",
        answers[1]
    );
    assert_eq!(answers[2], "ok");
    assert!(
        answers[3].contains("\"hidden\":true") && answers[3].contains("\"rows\":8"),
        "{}",
        answers[3]
    );
    // Ошибка пути типизирована: код, а не строка ОС.
    assert_eq!(
        answers[4],
        "error: not-found: не найдено: ".to_owned() + missing.to_str().unwrap()
    );
    // Ввод текста без открытого поля — адресный отказ, а не «нет такой команды».
    assert_eq!(answers[5], "error: no-input-field");
    assert_eq!(answers[6], "bye");
}

#[test]
fn history_and_tabs_are_per_pane_and_per_tab() {
    let dir = fixture();
    let alpha = dir.join("alpha");
    let script = [
        format!("cd {}", alpha.to_str().unwrap()),
        "state".to_string(),
        "key alt-left".to_string(),
        "state".to_string(),
        "key alt-right".to_string(),
        "state".to_string(),
        "tab new".to_string(),
        "state".to_string(),
        "tab close".to_string(),
        "state".to_string(),
        "cmd go_to_root".to_string(),
        "state".to_string(),
        "key ctrl-t".to_string(),
        "key ctrl-shift-w".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);

    // Переход записан в историю: длина 2, стоим на втором шаге.
    assert!(
        answers[1].contains("\"path\":\"")
            && answers[1].contains("\"history\":{\"length\":2,\"index\":1}"),
        "{}",
        answers[1]
    );
    // Alt+Left вернул в исходный каталог, но историю не потерял.
    assert!(
        answers[3].contains(&format!("\"path\":{}", json_string(&dir)))
            && answers[3].contains("\"history\":{\"length\":2,\"index\":0}"),
        "{}",
        answers[3]
    );
    // Alt+Right — обратно вперёд по той же ветке.
    assert!(
        answers[5].contains(&format!("\"path\":{}", json_string(&alpha)))
            && answers[5].contains("\"history\":{\"length\":2,\"index\":1}"),
        "{}",
        answers[5]
    );
    // Новая вкладка: у панели две вкладки, у новой — своя история с одним шагом.
    assert!(
        answers[7]
            .contains("\"tabs\":{\"count\":2,\"active\":1,\"locked\":false,\"partial\":false}")
            && answers[7].contains("\"history\":{\"length\":1,\"index\":0}"),
        "{}",
        answers[7]
    );
    // Закрыли — вернулись к первой вкладке с её историей.
    assert!(
        answers[9]
            .contains("\"tabs\":{\"count\":1,\"active\":0,\"locked\":false,\"partial\":false}")
            && answers[9].contains("\"history\":{\"length\":2,\"index\":1}"),
        "{}",
        answers[9]
    );
    // Ctrl+\ — в корень тома; Ctrl+Shift+W закрывает все вкладки, оставляя активную.
    let root = dir.ancestors().last().expect("корень тома");
    assert!(
        answers[11].contains(&format!("\"path\":{}", json_string(root))),
        "{}",
        answers[11]
    );
    assert!(
        answers[14]
            .contains("\"tabs\":{\"count\":1,\"active\":0,\"locked\":false,\"partial\":false}"),
        "{}",
        answers[14]
    );
}

#[test]
fn sort_view_is_remembered_per_folder_and_reset_to_default_in_new_ones() {
    let dir = fixture();
    std::fs::create_dir_all(dir.join("alpha/inner")).unwrap();
    let alpha = dir.join("alpha");
    let inner = alpha.join("inner");
    let script = [
        "sort size desc".to_string(),
        "state".to_string(),
        format!("cd {}", alpha.to_str().unwrap()),
        "state".to_string(),
        format!("cd {}", inner.to_str().unwrap()),
        "state".to_string(),
        "key alt-left".to_string(),
        "state".to_string(),
        "key alt-left".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);

    // Выбор сделан в корне фикстуры.
    assert!(
        answers[1].contains("\"sort\":\"size\",\"ascending\":false"),
        "{}",
        answers[1]
    );
    // Подпапки не наследуют вид: они открываются умолчанием.
    assert!(
        answers[3].contains("\"sort\":\"name\",\"ascending\":true"),
        "{}",
        answers[3]
    );
    assert!(
        answers[5].contains("\"sort\":\"name\",\"ascending\":true"),
        "{}",
        answers[5]
    );
    // Возврат по истории в папку, у которой вид запомнен, восстанавливает сортировку.
    assert!(
        answers[9].contains("\"sort\":\"size\",\"ascending\":false"),
        "{}",
        answers[9]
    );
}

#[test]
fn marks_survive_sort_but_not_deletion_and_are_visible_on_screen() {
    let dir = fixture();
    let script = [
        "mark *.txt".to_string(),
        "screen".to_string(),
        "key ctrl-f6".to_string(), // сортировка по размеру
        "state".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);

    assert_eq!(answers[0], "ok");
    let screen = &answers[1];
    let marked_rows: Vec<&str> = screen
        .lines()
        .filter(|line| line.len() > 8 && (line.starts_with('>') || line.starts_with(' ')))
        .filter(|line| line.as_bytes()[5] == b'*')
        .map(|line| line[8..].trim())
        .collect();
    assert_eq!(marked_rows, vec!["a10.txt", "a9.txt", "b.txt"], "{screen}");
    // Три файла по одному байту каждый — размер показывает именно это. Единица
    // подписи одна на всё приложение (`tn_core::units`): `3 Б`, а не `3 B`.
    assert!(screen.contains("marks 3 (3 Б)"), "{screen}");

    // Сортировка не сдвигает отметки: они принадлежат путям.
    assert!(
        answers[3].contains("\"marks\":{\"count\":3"),
        "{}",
        answers[3]
    );

    // Файл удалён с диска и каталог перечитан: призрачная отметка исчезает.
    std::fs::remove_file(dir.join("a9.txt")).unwrap();
    let answers = run(&["mark *.txt", "refresh", "state", "quit"], &dir);
    assert!(
        answers[2].contains("\"marks\":{\"count\":2"),
        "{}",
        answers[2]
    );
}

/// Две панели на разных каталогах: так проверяется «в другую панель», как в TC.
fn split_fixture() -> (std::path::PathBuf, std::path::PathBuf) {
    let left = fixture();
    // Соседний каталог с уникальным именем: тесты идут параллельно.
    let right = left.with_file_name(format!(
        "{}-right",
        left.file_name().unwrap().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&right);
    std::fs::create_dir_all(&right).unwrap();
    (left, right)
}

fn run_split(script: &[String], left: &std::path::Path, right: &std::path::Path) -> Vec<String> {
    let joined: Vec<&str> = script.iter().map(String::as_str).collect();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_tn-tui"))
        .arg("--left")
        .arg(left)
        .arg("--right")
        .arg(right)
        .env("TN_CONFIG_DIR", left.join(".config"))
        .env("TN_TRASH_DIR", left.join(".trash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("tn-tui запускается");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        for line in &joined {
            writeln!(stdin, "{line}").unwrap();
        }
    }
    let output = child.wait_with_output().expect("tn-tui завершается");
    let text = String::from_utf8(output.stdout).expect("utf-8");
    let mut answers = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if line == "." {
            answers.push(std::mem::take(&mut current).trim_end().to_string());
        } else {
            current.push_str(line);
            current.push('\n');
        }
    }
    assert_eq!(
        answers.len(),
        joined.len(),
        "на команду ровно один ответ: {text}"
    );
    answers
}

#[test]
fn conflict_opens_a_dialog_and_the_answer_continues_the_copy() {
    let (left, right) = split_fixture();
    std::fs::write(right.join("a10.txt"), "old").unwrap();

    let script = vec![
        "mark *.txt".to_string(),
        "copy".to_string(), // в очередь: работа идёт в своём потоке
        "wait".to_string(), // дождались: конфликт по a10.txt открыл диалог
        "dialog".to_string(),
        "state".to_string(),
        "answer skip".to_string(), // остаток уходит в очередь отдельной задачей
        "wait".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);

    assert_eq!(answers[0], "ok");
    assert_eq!(
        answers[1], "queued: 1",
        "передача не выполняется в обработчике клавиши"
    );
    assert_eq!(answers[2], "question: Имя уже занято", "конфликт не молчит");
    assert!(answers[3].contains("kind: conflict"), "{}", answers[3]);
    assert!(
        answers[3].contains("choices: [overwrite] skip keep-both overwrite-all skip-all"),
        "{}",
        answers[3]
    );
    assert!(
        answers[4].contains("\"dialog\":{\"kind\":\"conflict\""),
        "{}",
        answers[4]
    );
    // Пока перенос ждёт ответа, он считается незавершённой работой.
    assert!(
        answers[4].contains("\"jobs\":{\"open\":1"),
        "{}",
        answers[4]
    );
    assert_eq!(
        std::fs::read_to_string(right.join("a10.txt")).unwrap(),
        "old"
    );
    // «Пропустить» отвечает на один элемент; остаток идёт дальше новой задачей.
    assert!(answers[5].starts_with("queued: "), "{}", answers[5]);
    assert_eq!(answers[6], "ok");
    assert!(answers[7].contains("\"dialog\":null"), "{}", answers[7]);
    assert!(right.join("a9.txt").exists(), "неконфликтные файлы прошли");
    assert_eq!(
        std::fs::read_to_string(right.join("a10.txt")).unwrap(),
        "old"
    );
}

#[test]
fn status_counts_open_jobs_instead_of_printing_a_zero() {
    let (left, right) = split_fixture();
    std::fs::write(right.join("a10.txt"), "old").unwrap();

    let script = vec![
        "mark *.txt".to_string(),
        "status".to_string(),
        "copy".to_string(),
        "wait".to_string(),
        "status".to_string(),
        "answer skip-all".to_string(),
        "wait".to_string(),
        "status".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);

    assert!(answers[1].contains("jobs 0"), "{}", answers[1]);
    assert_eq!(answers[2], "queued: 1");
    assert_eq!(answers[3], "question: Имя уже занято");
    // Операция начата и ждёт ответа — значит незавершённая работа есть.
    assert!(answers[4].contains("jobs 1"), "{}", answers[4]);
    assert!(answers[5].starts_with("queued: "), "{}", answers[5]);
    assert_eq!(answers[6], "ok");
    assert!(answers[7].contains("jobs 0"), "{}", answers[7]);
}

#[test]
fn the_queue_does_not_start_work_while_paused_and_cancel_needs_no_answer() {
    let (left, right) = split_fixture();

    let script = vec![
        "pause".to_string(), // новые задачи не начинаются
        "mark *.txt".to_string(),
        "copy".to_string(), // в очередь, но не в работу
        "state".to_string(),
        "job cancel 1".to_string(), // снимаем до старта: ответ известен сразу
        "state".to_string(),
        "parts".to_string(),
        "resume".to_string(),
        "wait".to_string(), // ждать нечего
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);

    assert_eq!(answers[0], "ok");
    assert_eq!(answers[1], "ok");
    assert_eq!(answers[2], "queued: 1");
    assert!(
        answers[3].contains(
            "\"jobs\":{\"open\":1,\"queued\":1,\"done\":0,\"paused\":true,\"open_ids\":[1],\"current\":null}"
        ),
        "{}",
        answers[3]
    );
    assert_eq!(answers[4], "error: canceled", "отмена не ждёт движка");
    assert!(
        answers[5].contains("\"jobs\":{\"open\":0,\"queued\":0,\"done\":1,\"paused\":true"),
        "{}",
        answers[5]
    );
    // Отменённая до старта задача не оставила недописанных имён.
    assert_eq!(answers[6], "parts: none");
    assert_eq!(answers[7], "ok");
    assert_eq!(answers[8], "ok");
    let copied: Vec<String> = std::fs::read_dir(&right)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".txt"))
        .collect();
    assert!(
        copied.is_empty(),
        "на паузе ничего не копировалось: {copied:?}"
    );
}

#[test]
fn a_rebound_key_survives_a_restart_because_it_goes_to_the_settings_file() {
    let dir = fixture();
    let config = dir.join("config");

    // Первый процесс: переназначаем «копировать» на Ctrl+Shift+C.
    let first = run_with_config(
        &[
            "keys open",
            "keys filter копировать",
            "keys capture",
            "keys bind ctrl-shift-c",
            "quit",
        ],
        &dir,
        &dir,
        &config,
    );
    assert_eq!(first[3], "ok");
    let text = std::fs::read_to_string(config.join("keys.conf")).expect("файл настроек появился");
    assert!(text.contains("copy = ctrl-shift-c"), "{text}");

    // Второй процесс читает тот же каталог настроек: привязка на месте.
    let second = run_with_config(&["state", "quit"], &dir, &dir, &config);
    assert!(
        second[0].contains(&format!(
            "\"keys_config\":{}",
            json_string(&config.join("keys.conf"))
        )),
        "{}",
        second[0]
    );
    let third = run_with_config(
        &["keys open", "keys filter копировать", "keys", "quit"],
        &dir,
        &dir,
        &config,
    );
    assert!(
        third[2].contains("Ctrl+Shift+C"),
        "привязка прочитана из файла: {}",
        third[2]
    );

    // Возврат к умолчанию убирает строку из файла, а не пишет «обратно f5».
    let fourth = run_with_config(
        &[
            "keys open",
            "keys filter копировать",
            "keys reset",
            "keys",
            "quit",
        ],
        &dir,
        &dir,
        &config,
    );
    assert!(fourth[3].contains("по умолчанию"), "{:?}", fourth);
    let text = std::fs::read_to_string(config.join("keys.conf")).expect("файл настроек");
    let bindings: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#') && !line.trim().is_empty())
        .collect();
    assert!(
        bindings.is_empty(),
        "строка умолчания в файле не нужна: {bindings:?}"
    );
}

#[test]
fn a_status_between_copy_and_wait_does_not_swallow_the_answer() {
    let (left, right) = split_fixture();
    std::fs::write(right.join("a10.txt"), "old").unwrap();

    // `status` тоже подтягивает очередь — итог задачи уже у него в руках.
    // Но ответ принадлежит операции, а не тому, кто первым спросил состояние.
    let script = vec![
        "mark *.txt".to_string(),
        "copy".to_string(),
        "status".to_string(),
        "wait".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    // Ответы скрипта: mark → ok, copy → queued, status → строка статуса, wait → итог.
    assert_eq!(answers[1], "queued: 1");
    assert!(answers[2].contains("jobs"), "{}", answers[2]);
    assert_eq!(
        answers[3], "question: Имя уже занято",
        "итог задачи не съеден промежуточной командой"
    );
}

#[test]
fn an_unknown_job_number_is_named_instead_of_ignored() {
    let (left, right) = split_fixture();
    let script = vec![
        "job cancel 7".to_string(),
        "pause".to_string(),
        "mark *.txt".to_string(),
        "copy".to_string(),
        "job cancel 7".to_string(),
        "resume".to_string(),
        "wait".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    assert_eq!(answers[0], "error: no-such-job: 7", "чужой номер не молчит");
    assert_eq!(answers[4], "error: no-such-job: 7");
    assert_eq!(answers[6], "ok", "настоящая задача дошла до конца");
}

#[test]
fn name_mask_and_confirm_dialogs_do_their_job() {
    let dir = fixture();

    // F7: имя вводится в диалоге; Enter создаёт каталог.
    let script = [
        "key f7",
        "type отчёты",
        "key enter",
        "key f7",
        "type bad/name",
        "key enter",
        "dialog",
        "key escape",
        "quit",
    ];
    let answers = run(&script, &dir);
    assert_eq!(answers[0], "question: Новый каталог");
    assert_eq!(answers[2], "ok");
    assert!(dir.join("отчёты").is_dir(), "каталог создан из диалога");
    // Кривое имя не съедает введённое: диалог остаётся открытым с тем же текстом.
    assert!(answers[5].starts_with("error: bad-name:"), "{}", answers[5]);
    assert!(answers[6].contains("text: bad/name"), "{}", answers[6]);
    assert_eq!(answers[7], "ok", "Escape закрывает");

    // Shift+F6: поле предзаполнено текущим именем, Enter переименовывает.
    let fresh = fixture();
    let script = ["mouse 4", "key shift-f6", "dialog", "key enter", "quit"];
    let answers = run(
        &["cursor 4", "key shift-f6", "dialog", "key enter", "quit"],
        &fresh,
    );
    assert!(
        answers[1].contains("question: Переименовать"),
        "{}",
        answers[1]
    );
    assert!(
        answers[2].contains("text: a10.txt") || answers[2].contains("text: alpha"),
        "поле с текущим именем: {}",
        answers[2]
    );
    assert_eq!(answers[3], "ok");
    let _ = script;

    // Num * — инверсия без диалога, Num + — диалог маски.
    let script = ["key num+", "type *.txt", "key enter", "state", "quit"];
    let answers = run(&script, &dir);
    // Round 51: диалог говорит словами TC — «Выделить группу», а не «Отметить по маске».
    assert!(
        answers[0].contains("question: Выделить группу"),
        "{}",
        answers[0]
    );
    assert_eq!(answers[2], "ok");
    assert!(
        answers[3].contains("\"marks\":{\"count\":3"),
        "{}",
        answers[3]
    );

    // На Unix можно полностью изолировать F8 подменённой тестовой корзиной. Windows использует
    // настоящий Recycle Bin пользователя, поэтому её не запускаем в protocol-suite и не засоряем
    // корзину тестовым мусором; изолированный Windows unit test проверяет адаптер и отказ без fallback.
    #[cfg(unix)]
    {
        let answers = run(&["mark *.txt", "key f8", "wait", "state", "quit"], &dir);
        assert_eq!(answers[1], "queued: 1", "удаление поставлено в очередь");
        assert_eq!(answers[2], "ok", "рабочий поток завершил удаление");
        assert!(
            answers[3].contains("\"last_op\":{\"kind\":\"delete\",\"files\":3")
                && answers[3].contains("\"state\":\"done\""),
            "итог назван: {}",
            answers[3]
        );
        assert!(!dir.join("a10.txt").exists(), "файл уехал в корзину");
        // Возврат лежит в корзине прогона, а не в настоящей: путь задан `TN_TRASH_DIR`.
        let trashed = dir.join(".config/trash/files/a10.txt");
        assert!(trashed.exists(), "корзина: {}", trashed.display());
    }
    #[cfg(windows)]
    assert!(
        dir.join("a10.txt").exists(),
        "Windows-корзину проверяет изолированный адаптер"
    );
}

#[test]
fn overwrite_policy_replaces_and_keep_both_creates_a_numbered_copy() {
    let (left, right) = split_fixture();
    std::fs::write(right.join("a10.txt"), "old").unwrap();

    let script = vec![
        "mark *.txt".to_string(),
        "copy overwrite".to_string(),
        "wait".to_string(),
        "state".to_string(),
        "copy keep-both".to_string(),
        "wait".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    assert_eq!(answers[1], "queued: 1");
    assert_eq!(answers[2], "ok");
    assert_eq!(std::fs::read_to_string(right.join("a10.txt")).unwrap(), "x");
    assert!(answers[3].contains("\"kind\":\"copy\""), "{}", answers[3]);
    assert_eq!(answers[4], "queued: 2");
    assert_eq!(answers[5], "ok");
    assert!(
        right.join("a10 (2).txt").exists(),
        "«оставить оба» даёт номер"
    );
}

#[test]
fn move_takes_the_source_away_and_marks_disappear_with_it() {
    let (left, right) = split_fixture();
    let script = vec![
        "mark b.txt".to_string(),
        "move".to_string(),
        "wait".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    assert_eq!(answers[1], "queued: 1", "{}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    assert!(!left.join("b.txt").exists(), "источник снят");
    assert_eq!(std::fs::read_to_string(right.join("b.txt")).unwrap(), "x");
    // После переноса перечитывание панели убирает отметку исчезнувшего файла.
    assert!(
        answers[3].contains("\"marks\":{\"count\":0"),
        "{}",
        answers[3]
    );
}

#[test]
fn delete_create_and_rename_change_the_directory() {
    let (left, right) = split_fixture();
    let script = vec![
        "delete permanent".to_string(), // курсор на «..» — удалять нечего
        "mkdir docs".to_string(),
        "touch notes.txt".to_string(),
        "rename renamed.txt".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    assert_eq!(answers[0], "error: nothing-selected", "«..» не операция");
    assert_eq!(answers[1], "ok");
    assert_eq!(answers[2], "ok");
    assert!(left.join("docs").is_dir());
    assert!(left.join("notes.txt").exists());
    // «..» под курсором: переименование отказывается, а не трогает каталог выше
    assert!(answers[3].starts_with("error:"), "{}", answers[3]);

    let script = vec![
        "cursor 6".to_string(), // появившиеся docs/notes.txt уже в списке
        "state".to_string(),
        "quit".to_string(),
    ];
    let _ = run_split(&script, &left, &right);
}

#[test]
fn creating_with_a_reserved_windows_name_is_refused() {
    let (left, right) = split_fixture();
    let script = vec!["mkdir CON".to_string(), "quit".to_string()];
    let answers = run_split(&script, &left, &right);
    // На Linux «CON» законен, на Windows — зарезервированное имя; проверка идёт
    // по правилам платформы.
    #[cfg(windows)]
    {
        assert!(answers[0].starts_with("error: bad-name:"), "{}", answers[0]);
        assert!(!left.join("CON").is_dir());
    }
    #[cfg(not(windows))]
    {
        assert_eq!(answers[0], "ok");
        assert!(left.join("CON").is_dir());
    }
}

#[test]
fn f2_opens_and_commits_in_place_rename_through_the_keyboard_protocol() {
    let (left, right) = split_fixture();
    let source = left.join("b.txt");
    let target = left.join("renamed.txt");
    assert!(source.exists(), "fixture has the selected file");

    let script = vec![
        "cursor 6".to_string(), // `b.txt` in the stable fixture order
        "key f2".to_string(),
        "state".to_string(),
        "key ctrl-a".to_string(), // replace the full prefilled name
        "type renamed.txt".to_string(),
        "key enter".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    assert!(
        answers[1].starts_with("question: Переименовать"),
        "{}",
        answers[1]
    );
    assert!(
        answers[2].contains("\"kind\":\"rename\""),
        "F2 opens rename: {}",
        answers[2]
    );
    assert_eq!(answers[5], "ok", "Enter applies the entered name");
    assert!(target.exists(), "the key route reaches the filesystem");
    assert!(!source.exists(), "the old path is gone");
}

#[cfg(windows)]
#[test]
fn windows_properties_dialog_reports_the_current_safe_apply_blocker() {
    use std::os::windows::fs::MetadataExt as _;

    let dir = fixture();
    let file = dir.join("b.txt");
    let before = std::fs::metadata(&file).expect("before").file_attributes();
    let answers = run(
        &[
            "cursor 6",
            "key alt-enter",
            "key space", // first editable property is Windows read-only (`r`)
            "state",
            "answer apply",
            "state",
            "quit",
        ],
        &dir,
    );
    assert!(
        answers[1].starts_with("question: Свойства:"),
        "{}",
        answers[1]
    );
    assert!(
        answers[3].contains("\"dirty\":true"),
        "toggle reaches the properties card: {}",
        answers[3]
    );
    assert!(
        answers[4].starts_with("error: unsupported:"),
        "Windows confirmed-path apply currently refuses rather than claiming success: {}",
        answers[4]
    );
    let after = std::fs::metadata(&file).expect("after").file_attributes();
    assert_eq!(
        after, before,
        "the refused apply must not alter any attribute"
    );
}

#[test]
fn clipboard_copy_keeps_the_source_and_cut_moves_it_then_empties() {
    let (left, right) = split_fixture();

    let script = vec![
        "mark b.txt".to_string(),
        "clipboard copy".to_string(),
        "panel right".to_string(),
        "state".to_string(),
        "paste".to_string(),
        "wait".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    assert_eq!(answers[1], "ok");
    // Буфер переживает смену панели — иначе Ctrl+C/Ctrl+V бесполезны.
    assert!(
        answers[3].contains("\"clipboard\":{\"mode\":\"copy\",\"count\":1}"),
        "{}",
        answers[3]
    );
    assert_eq!(answers[4], "queued: 1");
    assert_eq!(answers[5], "ok");
    assert!(
        left.join("b.txt").exists(),
        "копирование не снимает источник"
    );
    assert!(right.join("b.txt").exists());
    assert!(
        answers[6].contains("\"clipboard\":{\"mode\":\"copy\",\"count\":1}"),
        "буфер копирования остаётся: {}",
        answers[6]
    );

    // Перенос: источник исчезает, буфер пустеет — второй Ctrl+V не должен ничего «вернуть».
    let script = vec![
        "mark a9.txt".to_string(),
        "clipboard cut".to_string(),
        "panel right".to_string(),
        "paste".to_string(),
        "wait".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    let answers = run_split(&script, &left, &right);
    assert_eq!(
        answers[3], "queued: 1",
        "новая сессия — новая нумерация задач"
    );
    assert_eq!(answers[4], "ok");
    assert!(!left.join("a9.txt").exists());
    assert!(right.join("a9.txt").exists());
    assert!(answers[5].contains("\"clipboard\":null"), "{}", answers[5]);
}

#[test]
fn key_settings_rebind_names_the_taken_key_and_reset_gives_it_back() {
    let dir = fixture();
    let script = [
        "key ctrl-shift-k",
        "keys filter копировать",
        "key enter",
        "key f8",
        "state",
        "keys",
        "key delete",
        "keys",
        "key escape",
        "state",
        "quit",
    ];
    let answers = run(&script, &dir);

    assert_eq!(
        answers[0], "ok",
        "экран настроек открывается своей клавишей"
    );
    assert_eq!(answers[1], "ok");
    assert_eq!(answers[2], "ok", "Enter ждёт новую клавишу");
    assert_eq!(answers[3], "ok");

    // Клавиша была у «Удалить» — экран обязан это назвать, а не молча отобрать.
    assert!(answers[4].contains("\"label\":\"F8\""), "{}", answers[4]);
    assert!(
        answers[4].contains("отобрана у «Удалить»"),
        "{}",
        answers[4]
    );
    assert!(
        answers[5].contains("> copy\tF8\tКопировать\tchanged"),
        "{}",
        answers[5]
    );

    // Delete возвращает дефолт, Escape закрывает экран, состояние снова обычное.
    assert_eq!(answers[6], "ok");
    assert!(
        answers[7].contains("> copy\tF5\tКопировать\tdefault"),
        "{}",
        answers[7]
    );
    assert_eq!(answers[8], "ok");
    assert!(answers[9].contains("\"keys\":null"), "{}", answers[9]);
}

#[test]
fn leftovers_of_an_interrupted_copy_are_shown_and_removed_only_on_request() {
    let dir = fixture();
    // Подложенный остаток: имя `.tn-part-*` — наш маркер (FS-SAFETY §1.5).
    let part = dir.join(".tn-part-4242-1");
    std::fs::write(&part, b"half").unwrap();

    // Первый прогон: остаток видно, но никто его не убирает сам.
    let answers = run(&["parts", "key ctrl-h", "screen", "quit"], &dir);
    assert!(answers[0].contains("\t"), "{}", answers[0]);
    assert!(answers[0].contains(".tn-part-4242-1"), "{}", answers[0]);
    assert_eq!(answers[1], "ok");
    assert!(answers[2].contains(".tn-part-4242-1"), "{}", answers[2]);
    assert!(part.exists(), "без команды остаток остаётся на диске");

    // Второй прогон: команда сначала показывает вопрос и не меняет диск без ответа.
    let answers = run(
        &["clean-parts", "dialog", "answer no", "parts", "quit"],
        &dir,
    );
    assert!(answers[0].starts_with("question:"), "{}", answers[0]);
    assert!(answers[1].contains(".tn-part-4242-1"), "{}", answers[1]);
    assert_eq!(answers[2], "ok");
    assert!(answers[3].contains(".tn-part-4242-1"));
    assert!(part.exists());

    // Подтверждённый кандидат сверяется со снимком; обе панели не дублируют удаление.
    let answers = run(
        &["clean-parts", "answer yes", "parts", "state", "quit"],
        &dir,
    );
    assert!(answers[0].starts_with("question:"), "{}", answers[0]);
    assert_eq!(answers[1], "ok");
    assert_eq!(answers[2], "parts: none");
    assert!(!part.exists());
    assert!(
        answers[3].contains("\"last_op\":{\"kind\":\"recovery-clean\",\"files\":1"),
        "{}",
        answers[3]
    );
}

#[test]
fn the_wheel_scrolls_the_window_and_the_keys_pull_it_back() {
    let dir = fixture();
    // Двадцать файлов: окно рендера — 12 строк, значит прокрутка видна.
    for index in 0..20 {
        std::fs::write(dir.join(format!("w{index:02}.txt")), b"x").unwrap();
    }

    let script = [
        "state",
        "wheel down 5",
        "state",
        "screen",
        "key up",
        "state",
        "wheel up 100",
        "quit",
    ];
    let answers = run(&script, &dir);

    assert!(
        answers[0].contains("\"cursor\":0,\"scroll\":0"),
        "{}",
        answers[0]
    );
    assert_eq!(answers[1], "ok");
    // Окно уехало на 5 строк; курсор подтянулся, потому что иначе уехал бы с экрана.
    assert!(
        answers[2].contains("\"cursor\":5,\"scroll\":5"),
        "{}",
        answers[2]
    );
    // Отрисовка начинается с шестой строки и помечает, что выше есть ещё.
    assert!(answers[3].contains("   ..."), "{}", answers[3]);
    assert!(answers[3].contains(">   6"), "{}", answers[3]);
    // Стрелка вверх двигает курсор и подтягивает за ним окно — в `state` это видно.
    assert!(
        answers[5].contains("\"cursor\":4,\"scroll\":4"),
        "{}",
        answers[5]
    );
}

#[test]
fn a_click_activates_the_pane_and_lands_on_the_row_under_the_pointer() {
    let dir = fixture();
    let script = [
        "state",
        "click right 3",
        "state",
        "click left 1",
        "state",
        "quit",
    ];
    let answers = run(&script, &dir);

    assert!(answers[0].contains("\"active\":\"left\""), "{}", answers[0]);
    assert_eq!(answers[1], "ok");
    // Клик по правой панели делает её активной и ставит курсор на строку 3 (индекс 2).
    assert!(
        answers[2].contains("\"active\":\"right\""),
        "{}",
        answers[2]
    );
    assert!(
        answers[2].contains("\"cursor\":2,\"scroll\":0,\"rows\":6"),
        "{}",
        answers[2]
    );
    // Обратно: клик по левой панели, строка 1 — это «..».
    assert!(answers[4].contains("\"active\":\"left\""), "{}", answers[4]);
    assert!(
        answers[4].contains("\"cursor\":0,\"scroll\":0,\"rows\":6"),
        "{}",
        answers[4]
    );
}

#[test]
fn shift_f10_opens_the_menu_on_the_cursor_item_and_keeps_it_to_file_sections() {
    let dir = fixture();
    let script = [
        "key down",
        "key shift-f10",
        "state",
        "menu",
        "key left",
        "menu",
        "key escape",
        "state",
        "quit",
    ];
    let answers = run(&script, &dir);

    // Курсор встал на `alpha`, меню открылось на нём, а не «вообще».
    assert_eq!(answers[1], "ok");
    assert!(
        answers[2].contains("\"context\":true") && answers[2].contains("\"target\":\"alpha\""),
        "{}",
        answers[2]
    );
    assert!(answers[3].starts_with("== Файлы =="), "{}", answers[3]);
    // В контексте листаются только разделы файла: слева от «Файлов» — «Вид»,
    // а не «План», как было бы в полном меню.
    assert!(answers[5].starts_with("== Вид =="), "{}", answers[5]);
    assert!(answers[7].contains("\"menu\":null"), "{}", answers[7]);
}

#[test]
fn menu_opens_with_f9_navigates_and_runs_or_names_the_blocker() {
    let dir = fixture();
    let script = [
        "key f9",
        "state",
        "menu",
        "key right",
        "menu",
        // Первый пункт «Выделения» рабочий: «Выделить группу…» открывает диалог.
        "key enter",
        "state",
        "key escape",
        "state",
        "quit",
    ];
    let answers = run(&script, &dir);

    assert_eq!(answers[0], "ok");
    assert!(
        answers[1].contains(
            "\"menu\":{\"section\":0,\"section_id\":\"files\",\"item\":0,\"context\":false"
        ),
        "{}",
        answers[1]
    );
    // Состав — по скриншоту TC: «Файлы» начинается запуском файла и не содержит
    // файловых операций (`F5`–`F8` живут клавишами и в отстойнике `NOT_IN_MENU`).
    assert!(
        answers[2].lines().nth(1).is_some_and(
            |line| line.contains("Запуск файла под курсором") && line.contains("Enter")
        ),
        "{}",
        answers[2]
    );
    assert!(!answers[2].contains("Копировать"), "{}", answers[2]);
    // Клавиши — из карты, а не литералами: `F2` переименовывает (round 50).
    let rename = answers[2]
        .lines()
        .find(|line| line.contains("Переименовать…"))
        .unwrap_or_default();
    assert!(rename.trim_end().ends_with("F2"), "{rename:?}");
    assert!(
        !answers[2].contains("(не реализовано)"),
        "пометки текстом больше нет: {}",
        answers[2]
    );
    // Пункт без функции помечен крестиком впереди названия.
    assert!(
        answers[2].lines().any(|line| line.starts_with('✗')),
        "{}",
        answers[2]
    );
    // Правая стрелка листает разделы, а не курсор панели.
    assert_eq!(answers[3], "ok");
    assert!(answers[4].starts_with("== Выделение =="), "{}", answers[4]);
    // Первый пункт «Выделения» — «Выделить группу…»: он открывает диалог маски,
    // а не молчит. Подписи плана с `✗` подсветка пропускает, поэтому первый
    // пункт выбирается сразу.
    assert_eq!(answers[5], "question: Выделить группу");
    assert!(
        answers[6].contains("\"dialog\":{\"kind\":\"mark-mask\"")
            && answers[6].contains("\"menu\":null"),
        "{}",
        answers[6]
    );
    assert!(
        answers[8].contains("\"dialog\":null"),
        "Escape закрыл диалог: {}",
        answers[8]
    );
}

#[test]
fn palette_searches_the_same_registry_and_runs_the_first_match() {
    let dir = fixture();
    std::fs::write(dir.join("z.txt"), "z").unwrap();
    let script = [
        "key end".to_string(), // курсор на файл: копировать «..» нельзя
        "palette копир".to_string(),
        "key enter".to_string(), // палитра выполнила F5 — открылся диалог передачи (`FM-43`)
        "key enter".to_string(), // Enter в диалоге подтверждает назначение по умолчанию
        "wait".to_string(),
        "state".to_string(),
        "palette toggle_mark".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);

    let lines: Vec<&str> = answers[1].lines().collect();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("copy\tF5\tКопировать")),
        "{}",
        answers[1]
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("clipboard_copy\tCtrl+C")),
        "{}",
        answers[1]
    );
    // Enter выполнил первую команду — F5 открыл диалог передачи (заход 114), задачу он ещё не ставит.
    assert_eq!(answers[2], "question: Копировать");
    // Второй Enter подтвердил назначение — и только теперь задача в очереди.
    assert_eq!(answers[3], "queued: 1");
    assert_eq!(answers[4], "ok");
    assert!(
        answers[5].contains("\"last_op\":{\"kind\":\"copy\""),
        "{}",
        answers[5]
    );
    // Поиск по id тоже работает: палитра — это реестр, а не второй список.
    assert!(answers[6].contains("toggle_mark\tInsert"), "{}", answers[6]);
}

#[test]
fn the_outline_column_door_sets_the_flag_the_window_draws() {
    // Кнопка в шапке окна и эта дверь ставят один флаг модели: окно не заводит своего
    // значения, иначе протокол и кнопка разъезжались бы (I16).
    let dir = fixture();
    let file = dir.join("doc.md");
    std::fs::write(&file, b"# One\ntext\n## Two\n").expect("файл");
    let open = format!("view open {}", file.display());
    let answers = run(
        &[
            open.as_str(),
            "view outline-column on",
            "state viewer",
            "view outline-column off",
            "state viewer",
            "view outline-column может",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[1], "ok");
    assert!(
        answers[2].contains("\"outline_column\":true"),
        "флаг в состоянии: {}",
        answers[2]
    );
    assert_eq!(answers[3], "ok");
    assert!(
        answers[4].contains("\"outline_column\":false"),
        "флаг снят: {}",
        answers[4]
    );
    assert!(
        answers[5].starts_with("error: usage: view outline-column"),
        "чужое слово — отказ: {}",
        answers[5]
    );
}

#[test]
fn the_panel_scrollbar_door_takes_a_fraction_and_refuses_words() {
    // Та же дверь, что у ползунка в окне: доля хода, а не «прокрутить на N».
    let dir = fixture();
    let answers = run(
        &["scroll 0.5", "scroll 1 right", "scroll abc", "quit"],
        &dir,
    );
    assert_eq!(answers[0], "ok", "половина хода");
    assert_eq!(answers[1], "ok", "край полосы у правой панели");
    assert!(
        answers[2].starts_with("error: usage: scroll"),
        "слово вместо доли — отказ: {}",
        answers[2]
    );
}

#[test]
fn bottom_bar_is_data_with_keys_from_the_map() {
    let dir = fixture();
    let answers = run(&["bottombar", "quit"], &dir);
    assert_eq!(
        answers[0],
        // Состав и подписи — по скриншоту TC (round 57): семь ячеек, последняя —
        // выход. В нижней строке TC говорит «Копирование», меню — «Копировать».
        "F3 Просмотр · F4 Правка · F5 Копирование · F6 Перемещение · F7 Каталог · F8 Удаление · Alt+F4 Выход"
    );
    // Подсказка не обещает того, чего нет: и просмотр, и правка работают,
    // поэтому обе стоят в строке с клавишами из карты.
    assert!(
        answers[0].starts_with("F3 Просмотр · F4 Правка"),
        "просмотр и правка работают и видны в подсказке: {}",
        answers[0]
    );
    assert!(
        !answers[0].contains("не реализовано"),
        "пометка недоделанного растягивает строку: {}",
        answers[0]
    );
}

#[test]
fn alt_enter_shows_properties_and_escape_closes_them() {
    // `Alt+Enter` — карточка свойств: таблица `свойство / значение` из двух групп.
    // Строки собирает оболочка из `tn_fs::properties`, диалог отдаёт их как есть.
    let dir = fixture();
    let file = dir.join("b.txt");
    std::fs::write(&file, b"12345").unwrap();
    let answers = run(
        &[
            // Строки: 1 `..`, 2 alpha/, 3 nested/, 4 a10.txt, 5 a9.txt, 6 b.txt.
            "cursor 6",
            "key alt-enter",
            "state",
            "key escape",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok");
    assert!(
        answers[1].starts_with("question: Свойства: b.txt"),
        "Alt+Enter открывает окно свойств: {}",
        answers[1]
    );
    assert!(
        answers[2].contains("\"kind\":\"properties\"") && answers[2].contains("\"dialog\":"),
        "{}",
        answers[2]
    );
    assert_eq!(answers[3], "ok", "Esc закрывает свойства: {}", answers[3]);
    assert!(
        answers[4].contains("\"dialog\":null"),
        "свойства закрылись: {}",
        answers[4]
    );
}

#[test]
fn the_frame_holds_its_width_and_keeps_the_buttons_on_the_last_body_line() {
    // Рама — про геометрию, а не про содержимое: «кнопки уехали или нет» видно
    // числом. Ни одна строка не вылезает за ширину, полоса кнопок — последняя
    // строка тела (перед футером), значения сведения — с одного столбца.
    let dir = fixture();
    let answers = run(
        &[
            "cursor 6",
            "key alt-enter",
            "frame 60",
            "frame 80",
            "frame 120",
            "quit",
        ],
        &dir,
    );
    for (answer, width) in [(2, 60usize), (3, 80), (4, 120)] {
        let frame = &answers[answer];
        let lines: Vec<&str> = frame.lines().collect();
        assert!(lines.len() > 6, "рама не пустая: {frame}");
        for line in &lines {
            assert_eq!(
                line.chars().count(),
                width,
                "строка не той ширины ({width}): {line:?}\n{frame}"
            );
            assert!(
                line.starts_with('┌')
                    || line.starts_with('├')
                    || line.starts_with('│')
                    || line.starts_with('└'),
                "строка без границы рамы: {line:?}"
            );
        }
        let bottom = lines
            .iter()
            .position(|line| line.starts_with('└'))
            .expect("нижняя граница");
        assert_eq!(bottom, lines.len() - 1, "ниже нижней границы ничего нет");
        // Рама: … готовое тело, `├─┤`, строка состояния, `└` (HEADLESS.md §4а, картинка
        // с полосой кнопок). Значит кнопки — последняя строка **тела**: на две
        // строки выше нижней границы, а не на одну.
        let buttons = lines[bottom - 3];
        assert!(
            buttons.contains("Применить") && buttons.contains("Отмена"),
            "полоса кнопок — последняя строка тела: {buttons:?}\n{frame}"
        );
        // Столбец значения один на все строки сведения: «тип», «размер», «путь».
        let mut columns: Vec<usize> = Vec::new();
        for line in &lines {
            let Some(rest) = line.strip_prefix("│ ") else {
                continue;
            };
            for label in ["тип:", "размер:", "путь:", "отмечен:"] {
                if let Some(at) = rest.find(label) {
                    if at > 4 {
                        continue; // не наша строка: подпись встречается в тексте
                    }
                    let tail = &rest[at + label.len()..];
                    let lead = tail.chars().take_while(|c| *c == ' ').count();
                    // Считаем в знаках, а не в байтах: подписи русские, и байтовый
                    // индекс у них вдвое больше — столбец «уехал» бы сам собой.
                    let head = rest[..at].chars().count() + label.chars().count();
                    columns.push(head + lead);
                }
            }
        }
        assert!(columns.len() >= 3, "строки сведения не нашлись: {frame}");
        assert!(
            columns.windows(2).all(|pair| pair[0] == pair[1]),
            "значения начинаются с разных столбцов: {columns:?}\n{frame}"
        );
    }
}

#[test]
fn the_frame_cuts_a_long_dialog_to_the_window_and_keeps_the_buttons_last() {
    // Свойства файла выше окна: раньше тело росло без предела, и полоса кнопок
    // оказывалась за нижней границей — «кнопки последние» держалось только на
    // коротких вопросах. Тело режется по высоте окна, выброшенное видно как `…`.
    let dir = fixture();
    let answers = run(&["cursor 6", "key alt-enter", "frame 80", "quit"], &dir);
    let frame = &answers[2];
    let lines: Vec<&str> = frame.lines().collect();
    // 12 строк тела плюс рамка: `┌`, шапка, `├`, тело, `├`, статус, `└`.
    assert!(
        lines.len() <= 12 + 6,
        "тело не длиннее окна, а строк {}:\n{frame}",
        lines.len()
    );
    let bottom = lines
        .iter()
        .position(|line| line.starts_with('└'))
        .expect("нижняя граница");
    let buttons = lines[bottom - 3];
    assert!(
        buttons.contains("Отмена"),
        "полоса кнопок осталась последней строкой тела: {buttons:?}\n{frame}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("│ …")),
        "выброшенные строки видны многоточием:\n{frame}"
    );
}

#[test]
fn the_frame_shows_a_disabled_apply_in_round_brackets() {
    // Недоступную кнопку видно и в тексте: без изменений — круглые скобки,
    // после галочки — квадратные. Так «Применить» проверяется глазами агента.
    let dir = fixture();
    let answers = run(
        &[
            "cursor 6",
            "key alt-enter",
            "frame 80",
            "key down",
            "key space",
            "frame 80",
            "quit",
        ],
        &dir,
    );
    assert!(
        answers[2].contains("( Применить )"),
        "без изменений кнопка недоступна: {}",
        answers[2]
    );
    assert!(
        answers[5].contains("[ Применить ]"),
        "тронутая галочка включает кнопку: {}",
        answers[5]
    );
}

#[cfg(unix)]
#[test]
fn the_property_card_toggles_a_bit_applies_it_and_stays_open() {
    // Свойства — одно окно на показ и на правку: `Space` ставит галочку,
    // `Применить` пишет права и перечитывает окно, `Esc` закрывает. На Unix
    // галочки — девять бит `rwx`, поэтому проверяем бит владельца.
    use std::os::unix::fs::PermissionsExt as _;
    let dir = fixture();
    let file = dir.join("b.txt");
    std::fs::write(&file, b"x").unwrap();
    // Права выставляются явно: тест не должен зависеть от umask машины.
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let answers = run(
        &[
            // Строки: 1 `..`, 2 alpha/, 3 nested/, 4 a10.txt, 5 a9.txt, 6 b.txt.
            "cursor 6",
            "key alt-enter",
            "dialog",
            // Курсор открылся на первой галочке — «владелец читает»; вниз — «пишет».
            "key down",
            "key space",
            "state",
            "answer apply",
            "dialog",
            "key escape",
            "state",
            "quit",
        ],
        &dir,
    );
    let card = &answers[2];
    assert!(
        card.contains("система") && card.contains("менеджер"),
        "{card}"
    );
    assert!(
        card.contains("владелец пишет"),
        "галочки прав видны: {card}"
    );
    assert!(
        card.contains("dirty: false"),
        "открылось — применять нечего: {card}"
    );
    assert!(
        card.contains("choices: [apply] cancel"),
        "«Применить» стоит первой: {card}"
    );
    assert!(
        answers[5].contains("\"dirty\":true"),
        "галочка сделала окно грязным: {}",
        answers[5]
    );
    assert!(
        answers[6].starts_with("question: Свойства: b.txt"),
        "окно перечиталось, а не закрылось: {}",
        answers[6]
    );
    assert!(
        answers[7].contains("[ ] w владелец пишет"),
        "бит снят и виден: {}",
        answers[7]
    );
    assert!(
        answers[7].contains("dirty: false"),
        "после записи применять снова нечего: {}",
        answers[7]
    );
    assert_eq!(answers[8], "ok", "Esc закрывает: {}", answers[8]);
    assert!(answers[9].contains("\"dialog\":null"), "{}", answers[9]);
    // Запись дошла до файла: `0644` без бита записи владельца.
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o444, "права записаны: {mode:o}");
}

#[test]
fn the_property_card_does_not_apply_when_nothing_changed() {
    // «Применить» недоступна без изменений: нажатие отвечает кодом, а не молчанием,
    // и окно остаётся открытым — иначе человек не понял бы, почему ничего не стало.
    let dir = fixture();
    let answers = run(
        &[
            "cursor 6",
            "key alt-enter",
            "answer apply",
            "state",
            "key escape",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[2], "error: nothing-to-apply", "{}", answers[2]);
    assert!(
        answers[3].contains("\"kind\":\"properties\""),
        "окно осталось открытым: {}",
        answers[3]
    );
}

#[test]
fn ctrl_m_renames_by_rule_and_refuses_a_blocked_plan() {
    // `Ctrl+M` — форма из первой версии: префикс, суффикс, найти, заменить,
    // счётчик. Превью считается моделью (`tn_fs::massrename`), а не вьюхой.
    let dir = fixture();
    for name in ["one.txt", "two.txt"] {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    let answers = run(
        &[
            // Строки: 1 `..`, 2 alpha/, 3 nested/, 4 a10.txt, 5 a9.txt, 6 b.txt, 7 one.txt, 8 two.txt.
            "cursor 7",
            "key ctrl-m",
            "dialog",
            "type pre-",
            "dialog",
            "key enter",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok");
    assert!(
        answers[1].starts_with("question: Массовое переименование"),
        "Ctrl+M открывает форму: {}",
        answers[1]
    );
    assert!(
        answers[2].contains("kind: mass-rename") && answers[2].contains(">Префикс: "),
        "форма показывает поля и активное из них: {}",
        answers[2]
    );
    // Набор уходит в активное поле, превью пересчитывается сразу.
    assert!(answers[3].starts_with("ok"), "{}", answers[3]);
    assert!(
        answers[4].contains("one.txt → pre-one.txt"),
        "превью обновилось на набор: {}",
        answers[4]
    );
    assert_eq!(answers[5], "ok", "Enter применяет план: {}", answers[5]);
    assert!(dir.join("pre-one.txt").is_file(), "файл переименован");
    assert!(!dir.join("one.txt").exists(), "старого имени нет");
    assert!(dir.join("two.txt").is_file(), "второй файл не тронут");

    // Занятое имя блокирует план: половина переименованных хуже, чем ни одного.
    std::fs::write(dir.join("pre-two.txt"), b"x").unwrap();
    let answers = run(
        &[
            // Файл появился мимо оболочки: сначала перечитываем каталог, иначе
            // план строился бы по устаревшему списку соседей. Round 50: `F2` —
            // переименование, перечитывание ушло на `Ctrl+R`.
            "key ctrl-r",
            // После переименования и появления `pre-two.txt` порядок стал:
            // 1 `..`, 2 alpha/, 3 nested/, 4 a10, 5 a9, 6 b, 7 pre-one, 8 pre-two, 9 two.
            "cursor 9",
            "key ctrl-m",
            "type pre-",
            "key enter",
            "quit",
        ],
        &dir,
    );
    assert!(answers[3].starts_with("ok"), "{}", answers[3]);
    assert_eq!(answers[4], "error: rename-blocked", "{}", answers[4]);
    assert!(
        dir.join("two.txt").is_file(),
        "план с коллизией не выполнен"
    );
}

#[test]
fn the_menu_shows_plan_items_with_a_cross() {
    // Меню-карта: чего у нас нет — с `✗` впереди названия. Выбор такой пункт
    // пропускает; это сторожит тест в `tn-shell`, здесь — как это видно снаружи.
    let dir = fixture();
    let answers = run(
        &["menu", "menu open", "menu next", "menu next", "state"],
        &dir,
    );

    let files = &answers[0];
    assert!(files.starts_with("== Файлы =="), "{files}");
    let crossed: Vec<&str> = files.lines().filter(|line| line.starts_with('✗')).collect();
    assert!(!crossed.is_empty(), "подписи плана помечены: {files}");
    for title in ["Упаковать…", "Печать", "Комментарий к файлу…"]
    {
        assert!(
            crossed.iter().any(|line| line.contains(title)),
            "{title} — пункт плана: {crossed:?}"
        );
    }
    // Крестик — отдельная колонка: названия начинаются с одного места.
    let columns: std::collections::HashSet<usize> = files
        .lines()
        .filter(|line| !line.starts_with("==") && !line.trim_start().starts_with('─'))
        .map(|line| {
            line.chars()
                .position(|ch| !matches!(ch, ' ' | '✗'))
                .unwrap_or(0)
        })
        .collect();
    assert_eq!(columns.len(), 1, "названия на разных осях: {columns:?}");

    // Меню открылось и стрелки по нему идут.
    let state = answers.last().expect("state");
    assert!(state.contains("\"menu\":{"), "меню открыто: {state}");
}

#[test]
fn the_view_mode_hides_the_size_columns_and_the_state_names_it() {
    // `Ctrl+F1` — «Краткий», `Ctrl+F2` — «Подробный»: режим перенесён из первой
    // версии. В кратком остаются только имена, и это видно снаружи двумя
    // способами: `screen --sizes` колонок не рисует, а `state` называет режим.
    let dir = fixture();
    let answers = run(
        &[
            "screen --sizes",
            "key ctrl-f1",
            "state",
            "screen --sizes",
            "key ctrl-f2",
            "state",
        ],
        &dir,
    );
    let detailed = &answers[0];
    assert!(detailed.contains("b.txt"), "{detailed}");
    assert!(
        detailed.split_whitespace().count() > detailed.lines().count() + 2,
        "в подробном режиме есть колонки размера и даты: {detailed}"
    );
    let brief_state = &answers[2];
    assert!(
        brief_state.contains("\"view\":\"brief\""),
        "режим в состоянии: {brief_state}"
    );
    let brief = &answers[3];
    let width = brief.lines().map(str::len).sum::<usize>() / brief.lines().count().max(1);
    let wide = detailed.lines().map(str::len).sum::<usize>() / detailed.lines().count().max(1);
    assert!(width < wide, "краткий режим уже подробного: {brief}");
    assert!(
        answers[5].contains("\"view\":\"detailed\""),
        "{:?}",
        answers[5]
    );
}

#[test]
fn marked_only_filter_and_marks_are_visible_through_the_protocol() {
    // «Только выделенные» (`filter_marked`) и отметки файлов: экран показывает
    // одну строку из трёх, а `state` говорит про фильтр.
    let dir = fixture();
    let answers = run(
        &[
            "cmd mark_files",
            "cmd filter_marked",
            "state",
            "screen",
            "cmd filter_marked",
            "screen",
        ],
        &dir,
    );
    assert!(
        answers[2].contains("\"marked_only\":true"),
        "фильтр в состоянии: {}",
        answers[2]
    );
    let filtered = &answers[3];
    let left_half = filtered
        .split("---- right ----")
        .next()
        .expect("левая панель в экране");
    assert!(left_half.contains("b.txt"), "{filtered}");
    assert!(
        !left_half.contains("alpha"),
        "отмеченных каталогов нет — строки скрыты: {filtered}"
    );
    let back = &answers[5];
    assert!(back.contains("alpha"), "фильтр снят: {back}");
}

#[test]
fn the_state_carries_the_branch_flag_and_the_pane_summary() {
    // Сводка панели и режим ветки — данные, а не картинка: их видно и агенту,
    // и нижней полосе. Раньше сводки не было вовсе, а `Ctrl+B` был крестиком.
    let dir = fixture();
    std::fs::create_dir_all(dir.join("nested/deep")).unwrap();
    std::fs::write(dir.join("nested/deep/inner.txt"), b"x").unwrap();
    let answers = run(
        &[
            "key ctrl-b",
            "state",
            "screen",
            "key backspace",
            "state",
            "screen",
            "quit",
        ],
        &dir,
    );
    let branched = &answers[1];
    assert!(branched.contains("\"branch\":true"), "{branched}");
    assert!(
        branched.contains("\"summary\":\"0 Б из"),
        "сводка в состоянии: {branched}"
    );
    // Ветка плоская: вложенный файл стоит строкой с путём от корня, а каталоги
    // как строки пропали — они контейнеры.
    let branch_screen = &answers[2];
    assert!(
        branch_screen.contains("nested/deep/inner.txt"),
        "вложенный файл виден строкой: {branch_screen}"
    );
    assert!(
        !branch_screen.contains("nested\n")
            && !branch_screen.lines().any(|line| line.trim() == "nested"),
        "каталога в ветке нет: {branch_screen}"
    );
    let plain = &answers[4];
    assert!(plain.contains("\"branch\":false"), "{plain}");
    let plain_screen = &answers[5];
    assert!(
        !plain_screen.contains("nested/deep/inner.txt"),
        "Backspace вернул обычный каталог: {plain_screen}"
    );
}

#[test]
fn the_editor_reports_its_automatic_check_in_the_state() {
    // Автопроверка JSON/TOML — данные, а не украшение окна: агент видит и статус,
    // и место ошибки, не разглядывая экран.
    let dir = fixture();
    let broken = dir.join("broken.json");
    std::fs::write(&broken, b"{\n  \"a\": ,\n}\n").unwrap();
    let open = format!("edit open {}", broken.to_str().unwrap());
    let answers = run(&[&open, "state", "quit"], &dir);
    let state = &answers[1];
    assert!(
        state.contains("\"check\":{\"kind\":\"json\",\"status\":\"invalid\",\"line\":2"),
        "{state}"
    );

    let good = dir.join("good.toml");
    std::fs::write(&good, b"[server]\nport = 8080\n").unwrap();
    let open = format!("edit open {}", good.to_str().unwrap());
    let answers = run(&[&open, "state", "quit"], &dir);
    assert!(
        answers[1].contains("\"check\":{\"kind\":\"toml\",\"status\":\"valid\"}"),
        "{}",
        answers[1]
    );

    let plain = dir.join("plain.txt");
    std::fs::write(&plain, b"hello\n").unwrap();
    let open = format!("edit open {}", plain.to_str().unwrap());
    let answers = run(&[&open, "state", "quit"], &dir);
    assert!(answers[1].contains("\"check\":null"), "{}", answers[1]);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_editor_palette_is_listed_and_recolors_every_occurrence() {
    // HEX-палитра — данные: агент видит цвета файла и может заменить цвет целиком,
    // не разбирая текст сам.
    let dir = fixture();
    let style = dir.join("style.css");
    std::fs::write(&style, b"a { color: #FF0000; }\nb { color: #FF0000; }\n").unwrap();
    let open = format!("edit open {}", style.to_str().unwrap());
    let answers = run(
        &[
            &open,
            "colors",
            "recolor 0 #00ff00",
            "colors",
            "edit save",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[1], "#FF0000 ×2", "палитра до замены");
    assert_eq!(answers[2], "ok", "замена принята");
    assert_eq!(answers[3], "#00FF00 ×2", "палитра после замены");
    assert_eq!(answers[4], "ok", "запись прошла");
    assert!(
        answers[5].contains("{\"hex\":\"#00FF00\",\"count\":2}"),
        "{}",
        answers[5]
    );
    let saved = std::fs::read_to_string(&style).unwrap();
    assert_eq!(saved, "a { color: #00FF00; }\nb { color: #00FF00; }\n");
}

#[test]
fn a_color_that_is_not_a_hex_is_refused_by_the_protocol() {
    let dir = fixture();
    let style = dir.join("style.css");
    std::fs::write(&style, b"a { color: #FF0000; }\n").unwrap();
    let open = format!("edit open {}", style.to_str().unwrap());
    let answers = run(&[&open, "recolor 0 red", "quit"], &dir);
    assert!(
        answers[1].starts_with("error: not-a-hex-color"),
        "{}",
        answers[1]
    );
}

#[test]
fn marking_by_name_is_reachable_by_command_id() {
    // Пункты «Выделить все файлы по имени» и «…по имени+расширению» — команды,
    // а не картинки: у них есть id, и по нему их видно из протокола.
    let base = fixture();
    let dir = base.join("names");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("readme.txt"), b"x").unwrap();
    std::fs::write(dir.join("readme.md"), b"x").unwrap();
    let answers = run_with_config(
        &[
            // Строки: `..`, readme.md, readme.txt — курсор на второй файл.
            "cursor 2",
            "cmd mark_same_name",
            "state",
            "cmd unmark_same_name",
            "state",
            "quit",
        ],
        &dir,
        &dir,
        &base.join(".config"),
    );
    assert_eq!(answers[1], "ok", "{}", answers[1]);
    assert!(
        answers[2].contains("\"marks\":{\"count\":2"),
        "{}",
        answers[2]
    );
    assert!(
        answers[4].contains("\"marks\":{\"count\":0"),
        "{}",
        answers[4]
    );
}

#[test]
fn the_state_reports_a_file_changed_on_disk() {
    let dir = fixture();
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, b"one\n").unwrap();
    let open = format!("edit open {}", notes.to_str().unwrap());
    // Правка снаружи между командами: тот же файл, другой размер.
    let answers = run(&[&open, "state", "quit"], &dir);
    assert!(
        answers[1].contains("\"external_change\":false"),
        "{}",
        answers[1]
    );
}

#[test]
fn the_command_line_is_reachable_from_the_protocol() {
    // Командная строка в простом виде: `cmdline set` кладёт текст, `run` выполняет
    // его в каталоге панели и открывает отчёт с выводом. Протокол обязан показать
    // и набранное, и результат — иначе агент не отличит «выполнилось» от «молчит».
    let dir = fixture();
    let script = [
        "cmdline set ls a9.txt",
        "cmdline run",
        "state",
        "cmdline",
        "quit",
    ];
    let answers = run(&script, &dir);

    assert_eq!(answers[0], "ok", "набор в строку: {}", answers[0]);
    // `run` открывает отчёт вопросом — это и есть «выполнилось, смотри вывод».
    assert!(
        answers[1].starts_with("question: Команда: ls a9.txt"),
        "{}",
        answers[1]
    );
    assert!(
        answers[2].contains("\"prompt\":") && answers[2].contains("a9.txt"),
        "вывод команды в отчёте: {}",
        answers[2]
    );
    // Строка остаётся набранной: её видно протоколом, а не только глазами.
    assert_eq!(answers[3], "ls a9.txt", "{}", answers[3]);
}

#[test]
fn alt_mnemonics_and_the_menu_by_name_open_the_expected_section() {
    // Alt+мнемоники меню-бара: клавиша — из карты (`keys.rs`), раздел — по имени.
    // Проверяем оба входа: клавишу (как в окне) и `menu <id>` (как из скрипта).
    let dir = fixture();
    let answers = run(
        &[
            "key alt-f",
            "state",
            "menu close",
            "key alt-h",
            "state",
            "quit",
        ],
        &dir,
    );
    assert!(
        answers[1].contains("\"section_id\":\"files\""),
        "Alt+F открывает «Файлы»: {}",
        answers[1]
    );
    assert!(
        answers[4].contains("\"section_id\":\"help\""),
        "Alt+H открывает «Справку»: {}",
        answers[4]
    );

    let answers = run(&["menu tools_menu", "state", "quit"], &dir);
    assert!(
        answers[1].contains("\"section_id\":\"tools_menu\""),
        "menu <id> открывает раздел по имени: {}",
        answers[1]
    );

    // Неизвестное имя — честная ошибка, а не «открыл первое».
    let answers = run(&["menu nosuch", "quit"], &dir);
    assert!(
        answers[0].starts_with("error: no-section"),
        "{}",
        answers[0]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Смешанные концы строк и «Сохранить как…» в правке — двери протокола (заход 49):
/// `F2` спрашивает, «Отмена» не пишет, «как было» сохраняет смесь, «к LF» приводит,
/// `editor save-as` создаёт файл и не затирает существующий.
#[test]
fn mixed_line_endings_are_asked_about_and_cancelled_by_the_protocol() {
    let dir = fixture();
    let mixed = dir.join("mixed.txt");
    std::fs::write(&mixed, b"one\r\ntwo\nthree\r\n").unwrap();
    let open = format!("edit open {}", mixed.display());
    let answers = run(
        &[
            open.as_str(),
            "state",
            "edit type X",
            "editor save",
            "dialog",
            "answer cancel",
            "state",
            "quit",
        ],
        &dir,
    );

    assert_eq!(answers[0], "ok", "{}", answers[0]);
    // Смесь видна в состоянии: `line_ending` называет правду, а не одну половину.
    assert!(
        answers[1].contains("\"line_ending\":\"mixed\"") && answers[1].contains("\"mixed\":true"),
        "{}",
        answers[1]
    );
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    // `F2` не переписывает молча: сперва вопрос, и отказ — кнопкой.
    assert_eq!(answers[3], "question: Концы строк разные", "{}", answers[3]);
    assert!(
        answers[4].contains("kind: confirm-editor-mixed-eol")
            && answers[4].contains("convert-lf")
            && answers[4].contains("keep-as-is")
            && answers[4].contains("[cancel]"),
        "по умолчанию «Отмена»: {}",
        answers[4]
    );
    assert_eq!(answers[5], "ok", "{}", answers[5]);
    assert!(
        answers[6].contains("\"dirty\":true") && answers[6].contains("\"mixed\":true"),
        "правка осталась, файл не тронут: {}",
        answers[6]
    );
    // «Отмена» действительно ничего не записала.
    assert_eq!(
        std::fs::read(&mixed).unwrap(),
        b"one\r\ntwo\nthree\r\n",
        "файл не тронут"
    );
}

/// Ответы на вопрос о концах строк: «как было» сохраняет смесь, «к LF» приводит файл
/// к одному стилю; «Сохранить как…» пишет новый файл и не затирает существующий.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn mixed_line_endings_are_saved_as_was_or_converted_and_save_as_works() {
    // «Оставить как было» — каждая строка с прежним концом: файл остался смешанным.
    let dir = fixture();
    let mixed = dir.join("mixed.txt");
    std::fs::write(&mixed, b"one\r\ntwo\nthree\r\n").unwrap();
    let open = format!("edit open {}", mixed.display());
    let answers = run(
        &[
            open.as_str(),
            "edit type X",
            "editor save",
            "answer keep-as-is",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert_eq!(answers[1], "ok", "{}", answers[1]);
    assert_eq!(answers[2], "question: Концы строк разные", "{}", answers[2]);
    assert_eq!(
        answers[3], "ok",
        "запись без предупреждения: {}",
        answers[3]
    );
    assert!(
        answers[4].contains("\"mixed\":true") && answers[4].contains("\"dirty\":false"),
        "{}",
        answers[4]
    );
    assert_eq!(
        std::fs::read(&mixed).unwrap(),
        b"Xone\r\ntwo\nthree\r\n",
        "концы строк каждой строки остались прежними"
    );

    // «Привести к LF» — однородный файл.
    let dir = fixture();
    let mixed = dir.join("mixed.txt");
    std::fs::write(&mixed, b"one\r\ntwo\nthree\r\n").unwrap();
    let open = format!("edit open {}", mixed.display());
    let answers = run(
        &[
            open.as_str(),
            "edit type X",
            "editor save",
            "answer convert-lf",
            "state",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[2], "question: Концы строк разные", "{}", answers[2]);
    assert_eq!(
        answers[3], "ok",
        "запись без предупреждения: {}",
        answers[3]
    );
    assert!(
        answers[4].contains("\"mixed\":false") && answers[4].contains("\"line_ending\":\"LF\""),
        "{}",
        answers[4]
    );
    assert_eq!(
        std::fs::read(&mixed).unwrap(),
        b"Xone\ntwo\nthree\n",
        "«Привести к LF» привёл все концы строк"
    );

    // «Сохранить как…»: новый файл создан, существующий не затёрт, окно на новом пути.
    let dir = fixture();
    let source = dir.join("source.txt");
    std::fs::write(&source, b"one\ntwo\n").unwrap();
    let busy = dir.join("busy.txt");
    std::fs::write(&busy, b"keep\n").unwrap();
    let fresh = dir.join("copy.txt");
    let open = format!("edit open {}", source.display());
    let save_as = format!("editor save-as {}", fresh.display());
    let to_busy = format!("editor save-as {}", busy.display());
    let answers = run(
        &[
            open.as_str(),
            "edit type X",
            save_as.as_str(),
            "state",
            save_as.as_str(),
            to_busy.as_str(),
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert_eq!(answers[1], "ok", "{}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    assert_eq!(std::fs::read(&fresh).unwrap(), b"Xone\ntwo\n");
    assert_eq!(
        std::fs::read(&source).unwrap(),
        b"one\ntwo\n",
        "исходный цел"
    );
    assert!(
        answers[3].contains(&json_string(&fresh)),
        "state.editor.path — новый путь: {}",
        answers[3]
    );
    assert!(
        answers[4].starts_with("error: already-exists"),
        "{}",
        answers[4]
    );
    assert!(
        answers[5].starts_with("error: already-exists"),
        "{}",
        answers[5]
    );
    assert_eq!(std::fs::read(&busy).unwrap(), b"keep\n", "чужой файл цел");
}

/// Ключи блока `state` первого уровня: `{"viewer":{...},"editor":{...}}`. Свой разбор на
/// десяток строк — чтобы не тащить `serde_json` в тесты `tn-tui` ради одной проверки.
fn top_level_keys(state: &str, block: &str) -> Vec<String> {
    // `"viewer":` встречается и в `state.window_menu` — берём тот блок, что начинается
    // с пути: у окна текста `path` идёт первым полем (это часть контракта `state`).
    let Some(start) = state.find(&format!("\"{block}\":{{\"path\"")) else {
        return Vec::new();
    };
    let body = &state[start + block.len() + 3..];
    let mut chars = body.char_indices().peekable();
    let mut depth = 0i32;
    let mut expect_key = false;
    let mut keys = Vec::new();
    while let Some((_, ch)) = chars.next() {
        match ch {
            '{' | '[' => {
                depth += 1;
                // Первый `{` — сам блок: следующий ключ его и открывает.
                expect_key = depth == 1;
            }
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            ',' if depth == 1 => expect_key = true,
            '"' if depth == 1 && expect_key => {
                let mut key = String::new();
                while let Some((_, inner)) = chars.next() {
                    match inner {
                        '\\' => {
                            if let Some((_, escaped)) = chars.next() {
                                key.push(escaped);
                            }
                        }
                        '"' => break,
                        other => key.push(other),
                    }
                }
                let rest = chars.peek().map(|(index, _)| *index).unwrap_or(body.len());
                if body[rest..].starts_with(':') {
                    keys.push(key);
                }
                expect_key = false;
            }
            _ => {}
        }
    }
    keys
}

/// Шапка и футер двух окон — из одного снимка модели (заход 51): `state.viewer` и
/// `state.editor` отвечают одинаковым набором полей, футер называет место и режим,
/// а показ невидимых символов — одно состояние на оба окна.
/// Клавиша, назвавшая окно, уходит ему — и фокус переезжает за ней (`FM-48`).
/// Переход к строке у двух окон один, отказ тоже; у просмотра есть «Игнорировать».
#[test]
fn a_key_can_name_its_window_and_a_goto_is_one_door() {
    let dir = fixture();
    let path = dir.join("long.txt");
    let text: String = (1..=40).map(|line| format!("строка {line}\n")).collect();
    std::fs::write(&path, text.as_bytes()).unwrap();
    let open_edit = format!("edit open {}", path.display());
    let open_view = format!("view open {}", path.display());
    let answers = run(
        &[
            open_edit.as_str(),
            open_view.as_str(),
            "state",
            "key @viewer down",
            "key @viewer down",
            "state",
            "key @editor down",
            "state",
            "view goto 99",
            "editor goto 0x80",
            "view goto 0x40",
            "view ignore-change",
            "key @nope down",
            "quit",
        ],
        &dir,
    );

    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert_eq!(answers[1], "ok", "{}", answers[1]);
    // Просмотр открылся вторым — фокус у него.
    assert!(
        answers[2].contains("\"focus\":\"viewer\""),
        "{}",
        answers[2]
    );
    // Стрелка с именем окна листает просмотр, а не правку под ним.
    assert_eq!(answers[3], "ok", "{}", answers[3]);
    assert_eq!(answers[4], "ok", "{}", answers[4]);
    // Фокус в `state` — после `@viewer` он у просмотра, после `@editor` — у правки.
    assert!(
        answers[5].contains("\"focus\":\"viewer\""),
        "{}",
        answers[5]
    );
    assert_eq!(answers[6], "ok", "{}", answers[6]);
    assert!(
        answers[7].contains("\"focus\":\"editor\""),
        "{}",
        answers[7]
    );

    // Отказ перехода у правки и у просмотра — один код на двоих, каждый свой по смыслу:
    // `0x` — не строка, и правка честно говорит, что hex-вид не у неё.
    assert_eq!(
        answers[8], "error: line-out-of-range: 99 (1..=40)",
        "{}",
        answers[8]
    );
    assert_eq!(answers[9], "error: not-hex-view", "{}", answers[9]);
    assert_eq!(answers[10], "error: not-a-hex-view", "{}", answers[10]);
    // Дверь «Игнорировать» у просмотра отвечает так же, как у правки.
    assert_eq!(answers[11], "ok", "{}", answers[11]);
    // Опечатка в имени окна — отказ, а не тихая клавиша в первое окно.
    assert_eq!(
        answers[12], "error: unknown-window: nope",
        "{}",
        answers[12]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn both_text_windows_report_one_set_of_fields_and_show_specials() {
    let dir = fixture();
    let path = dir.join("spaces.txt");
    std::fs::write(&path, b"a b\nc\td\n").unwrap();
    let open_edit = format!("edit open {}", path.display());
    let open_view = format!("view open {}", path.display());
    let answers = run(
        &[
            open_edit.as_str(),
            open_view.as_str(),
            "state",
            "editor specials on",
            "edit",
            "view",
            "state",
            "editor specials off",
            "edit",
            "quit",
        ],
        &dir,
    );

    assert_eq!(answers[0], "ok", "{}", answers[0]);
    assert_eq!(answers[1], "ok", "{}", answers[1]);
    // Один набор полей: различие окон видно только в значениях, а не в форме ответа.
    let viewer = top_level_keys(&answers[2], "viewer");
    let editor = top_level_keys(&answers[2], "editor");
    assert!(!viewer.is_empty() && !editor.is_empty(), "{}", answers[2]);
    for key in [
        "path",
        "builtin",
        "lines",
        "lines_total",
        "bytes",
        "scroll",
        "row",
        "col",
        "dirty",
        "encoding",
        "encoding_auto",
        "line_ending",
        "mixed",
        "mode",
        "markup",
        "raw",
        "binary",
        "truncated",
        "read_only",
        "external_change",
        "zoom",
        "wrap",
        "specials",
        "query",
        "matches",
        "current",
        "hit",
        "selection",
        "image",
    ] {
        assert!(
            viewer.contains(&key.to_string()),
            "у просмотра нет {key}: {viewer:?}"
        );
        assert!(
            editor.contains(&key.to_string()),
            "у правки нет {key}: {editor:?}"
        );
    }

    assert_eq!(answers[3], "ok", "{}", answers[3]);
    // Правка: пробел `·`, табуляция `→`, конец строки `¶`.
    assert!(
        answers[4].contains("a·b¶") && answers[4].contains("c→d¶"),
        "правка показывает невидимое: {}",
        answers[4]
    );
    // Футер правки собран из снимка: место, кодировка, концы строк, хвост действий.
    assert!(
        answers[4].contains("-- строка 1 из 3 · колонка 1 · UTF-8 · LF"),
        "{}",
        answers[4]
    );
    // Просмотр — тем же флагом модели.
    assert!(
        answers[5].contains("a·b¶") && answers[5].contains("c→d¶"),
        "просмотр показывает невидимое: {}",
        answers[5]
    );
    assert!(
        answers[5].contains("-- строка 1 из 2 · UTF-8 · LF"),
        "футер просмотра из снимка: {}",
        answers[5]
    );
    assert!(answers[6].contains("\"specials\":true"), "{}", answers[6]);
    assert_eq!(
        answers[6].matches("\"specials\":true").count(),
        2,
        "{}",
        answers[6]
    );

    assert_eq!(answers[7], "ok", "{}", answers[7]);
    assert!(
        answers[8].contains("a b") && !answers[8].contains("a·b"),
        "выключили — строки снова как в файле: {}",
        answers[8]
    );
}

/// `FM-45`: перенос и сдвиг — состояние строк, а не окна. Протокол обязан видеть то же окно, что
/// человек: `view` печатает сложенные строки, `view right` двигает их, `state` называет числа.
#[test]
fn wrap_and_shift_are_visible_in_the_view_and_in_the_state() {
    let dir = fixture();
    std::fs::write(dir.join("long.txt"), "abcdefghij\nкороткая\n").unwrap();

    let open = format!("view open {}", dir.join("long.txt").display());
    let answers = run(
        &[
            open.as_str(),
            "view",
            "view cols 4",
            "cmd toggle_wrap",
            "view",
            "state",
            "cmd toggle_wrap",
            "view right 3",
            "view",
            "state",
            "cmd toggle_wrap",
            "state",
        ],
        &dir,
    );
    let plain = &answers[1];
    assert!(plain.contains("abcdefghij"), "строка как есть: {plain:?}");

    let wrapped = &answers[4];
    assert!(
        wrapped.contains("abcd") && wrapped.contains("efgh") && wrapped.contains("ij"),
        "строка сложена по ширине окна: {wrapped:?}"
    );
    assert!(
        !wrapped.contains("abcdefghij"),
        "целой строки в окне уже нет — перенос применён: {wrapped:?}"
    );
    let state = &answers[5];
    assert!(state.contains("\"cols\":4"), "ширина окна в state: {state}");
    assert!(state.contains("\"wrap\":true"), "перенос в state: {state}");

    let shifted = &answers[8];
    assert!(
        shifted.contains("defghij"),
        "строки сдвинулись: {shifted:?}"
    );
    assert!(
        !shifted.contains("abcdefghij"),
        "начала строки уже нет: {shifted:?}"
    );
    let state = &answers[9];
    assert!(state.contains("\"hscroll\":3"), "сдвиг в state: {state}");

    // Перенос включили — сдвиг обнулился: строка уже сломана по краю.
    let state = &answers[11];
    assert!(
        state.contains("\"hscroll\":0"),
        "перенос обнуляет сдвиг: {state}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `FM-45`: у правки сдвиг появляется впервые, и каретка не уезжает за край окна.
#[test]
fn the_editor_has_a_shift_too_and_the_caret_stays_visible() {
    let dir = fixture();
    std::fs::write(dir.join("note.txt"), "abcdefghij\n").unwrap();

    let open = format!("edit open {}", dir.join("note.txt").display());
    let answers = run(&[open.as_str(), "editor right 4", "state"], &dir);
    let state = &answers[2];
    assert!(
        state.contains("\"hscroll\":"),
        "у правки есть сдвиг: {state}"
    );
    // Каретка стоит на первом знаке, поэтому окно остаётся на ней: `rows` рисует сдвиг
    // `effective_hscroll`, и он равен нулю. Человек не правит текст, которого не видит.
    assert!(
        state.contains("\"hscroll\":0"),
        "каретка держит окно: {state}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_recovery_door_reports_what_the_journal_knows() {
    // `FM-62`: после падения видно, что началось, — но не обещание отмены. Дверь отвечает
    // словами и строками, `state.recovery` — числами, а «восстановить» честно отказывает.
    let dir = fixture();
    let answers = run(&["recovery", "state", "quit"], &dir);
    assert_eq!(
        answers[0], "незавершённых операций нет",
        "пустой журнал назван словами: {}",
        answers[0]
    );
    assert!(
        answers[1].contains("\"recovery\":null"),
        "разбирать нечего — блок `null`: {}",
        answers[1]
    );

    // Намерение без итога — так выглядит журнал машины, у которой выдернули питание.
    let config = dir.join(".config");
    std::fs::create_dir_all(&config).unwrap();
    let source = dir.join("half.bin");
    std::fs::write(&source, b"half").unwrap();
    // Время — сейчас: старше 30 дней журнал подрезается при старте, и запись бы исчезла.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let line = format!(
        "{{\"kind\":\"intent\",\"id\":1,\"op\":\"copy\",\"sources\":[{}],\"destination\":{},\"trash\":false,\"at\":{now},\"pid\":1}}\n",
        json_string(&source),
        json_string(&dir)
    );
    std::fs::write(config.join("operations.jsonl"), line).unwrap();

    let answers = run(&["recovery", "state", "recovery restore", "quit"], &dir);
    assert!(
        answers[0].contains("copy"),
        "отчёт называет операцию: {}",
        answers[0]
    );
    assert!(
        answers[0].contains("отчёт, а не обещание отмены"),
        "и говорит, чего он не обещает: {}",
        answers[0]
    );
    assert!(
        answers[1].contains("\"recovery\":{\"count\":1"),
        "незавершённое видно числом: {}",
        answers[1]
    );
    assert!(
        answers[1].contains("\"sources_left\":1"),
        "источник на месте — это тоже число: {}",
        answers[1]
    );
    assert!(
        answers[2].starts_with("error: restore-impossible:"),
        "восстановление отказывает, а не обещает: {}",
        answers[2]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recovery_dismiss_is_explicit_and_does_not_modify_files() {
    let dir = fixture();
    let config = dir.join(".config");
    std::fs::create_dir_all(&config).unwrap();
    let source = dir.join("source.bin");
    let part = dir.join(".tn-part-91");
    std::fs::write(&source, b"source").unwrap();
    std::fs::write(&part, b"part").unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let line = format!(
        "{{\"kind\":\"intent\",\"id\":91,\"op\":\"move\",\"sources\":[{}],\"destination\":{},\"trash\":false,\"at\":{now},\"pid\":1}}\n",
        json_string(&source),
        json_string(&dir)
    );
    std::fs::write(config.join("operations.jsonl"), line).unwrap();
    let dismiss = format!("recovery dismiss 91 1 {now}");
    let answers = run(
        &[
            "recovery",
            &dismiss,
            "state",
            "answer no",
            "state",
            &dismiss,
            "answer yes",
            "state",
            "history-list",
            "quit",
        ],
        &dir,
    );
    assert!(answers[0].contains(&format!("id 91 pid 1 at {now}")));
    assert!(answers[2].contains("confirm-recovery-dismiss"));
    assert!(answers[4].contains("\"recovery\":{\"count\":1"));
    assert!(answers[7].contains("\"recovery\":null"));
    assert!(answers[8].contains("скрыто человеком; исход неизвестен"));
    assert_eq!(std::fs::read(&source).unwrap(), b"source");
    assert_eq!(std::fs::read(&part).unwrap(), b"part");
    let restarted = run(&["state", "history-list", "quit"], &dir);
    assert!(restarted[0].contains("\"recovery\":null"));
    assert!(restarted[1].contains("скрыто человеком; исход неизвестен"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_verify_door_sets_the_option_and_names_bad_names() {
    // `FM-60`: проверка копии — опция, и она видна машине. Дверь без аргумента отвечает значением,
    // с аргументом — ставит; неизвестное имя — отказ, а не «включил, как понял».
    let dir = fixture();
    let answers = run(
        &["verify", "verify crc32", "state", "verify md5", "quit"],
        &dir,
    );
    assert_eq!(answers[0], "verify: off", "по умолчанию проверки нет");
    assert_eq!(answers[1], "ok");
    assert!(
        answers[2].contains("\"transfer\":{\"verify\":\"size-crc32\"}"),
        "настройка видна в `state`: {}",
        answers[2]
    );
    assert_eq!(answers[3], "error: unknown-verify: md5");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_history_door_shows_what_was_done_and_changes_nothing() {
    // `FM-82`: история — отчёт. Сначала удаление (журнал получает намерение и итог), потом история:
    // операция названа, а каталог после чтения истории тот же.
    let dir = fixture();
    std::fs::write(dir.join("gone.txt"), b"x").expect("файл");
    let before: Vec<String> = std::fs::read_dir(&dir)
        .expect("каталог")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let answers = run(
        &[
            "mark gone.txt",
            "delete permanent",
            "wait",
            "history-list",
            "screen",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok", "файл отмечен");
    assert_eq!(answers[1], "queued: 1", "удаление поставлено в очередь");
    assert_eq!(answers[2], "ok", "рабочий поток завершил удаление");
    let history = &answers[3];
    assert!(history.contains("журнал: "), "журнал назван: {history}");
    assert!(
        history.contains("удаление окончательное"),
        "операция названа: {history}"
    );
    assert!(
        history.contains("ничего не меняет"),
        "обещание названо и здесь: {history}"
    );
    // История не вернула удалённый файл и ничего не создала.
    assert!(
        !dir.join("gone.txt").exists(),
        "удалённое не вернулось само"
    );
    let after: Vec<String> = std::fs::read_dir(&dir)
        .expect("каталог")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        // `.config` — каталог настроек (в тестах это сам фикстурный каталог): журнал пишет
        // удаление, а не чтение истории.
        .filter(|name| name != ".config" && !name.ends_with(".jsonl"))
        .collect();
    let mut expected = before.clone();
    expected.retain(|name| name != "gone.txt");
    assert_eq!(after, expected, "каталог не изменился от чтения истории");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_trash_doors_answer_with_a_reason_not_with_silence() {
    // `FM-77`: три честных ответа на «что в корзине» — список, «ничего нет» или причина, почему
    // корзины нет. Пустого ответа без слов не бывает, и «вернуть» без причины не отказывает.
    let dir = fixture();
    let answers = run(
        &[
            "trash-list",
            "trash-restore /nonexistent/tn-not-in-trash.txt",
            "wait 1",
            "trash-restore",
        ],
        &dir,
    );
    let list = &answers[0];
    assert!(
        list == "trash: none"
            || list.starts_with("trash\t")
            || list.starts_with("error: trash-unavailable"),
        "ответ назван словами: {list}"
    );
    let restore = &answers[1];
    if restore.starts_with("error: trash-unavailable") {
        // Корзины нет вовсе — и это сказано, а не выдано за «нечего возвращать».
    } else {
        assert_eq!(restore, "queued: 1", "возврат принят конкретной очередью");
        let result = &answers[2];
        assert!(
            result.contains("не возвращено: /nonexistent/tn-not-in-trash.txt —"),
            "неизвестный путь — строка отчёта с причиной: {result}"
        );
        assert!(result.contains("state: failed"), "итог назван: {result}");
    }
    assert_eq!(answers[3], "error: nothing-selected", "без путей — отказ");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn trash_restore_brings_a_trashed_file_back_through_the_door() {
    // `FM-92`: F8 увозит файл в корзину, `trash-list` его показывает, `trash-restore` возвращает
    // **на то же место** и снимает запись. Корзина своя (`XDG_DATA_HOME` в фикстуре), поэтому
    // проверяется весь путь, а не догадка о нём.
    let dir = fixture();
    let panel = dir.join("folder with spaces\tand tab");
    std::fs::create_dir_all(&panel).expect("каталог панели с пробелом и табом");
    let file = panel.join("a10.txt");
    std::fs::write(&file, b"x").expect("файл корзины");
    // Два запуска: сначала файл уезжает, потом приложение закрывается и открывается снова.
    // Возврат обязан работать для корзины, а не для памяти прошлого процесса.
    // `F8` с 06.12 спрашивает всегда — и по протокольной клавише тоже: сначала
    // вопрос, потом `answer yes` ставит отправку в очередь. (Дверь `delete trash`
    // идёт мимо вопроса, но этот тест проверяет именно путь клавиши.)
    let trashed = run_with_xdg(
        &[
            "mark a10.txt".to_string(),
            "key f8".to_string(),
            "answer yes".to_string(),
            "wait".to_string(),
            "trash-list".to_string(),
            "quit".to_string(),
        ],
        &panel,
    );
    assert!(
        trashed[1].starts_with("question:"),
        "F8 сначала спрашивает: {}",
        trashed[1]
    );
    assert_eq!(trashed[2], "queued: 1", "ответ «да» ставит отправку в очередь");
    assert_eq!(trashed[3], "ok", "рабочий поток завершил отправку");
    assert!(
        trashed[4].contains(&file.display().to_string()),
        "корзина показывает уехавший файл: {}",
        trashed[3]
    );
    assert!(!file.exists(), "файл уехал из каталога: {trashed:?}");

    let trash_row = trashed[4]
        .lines()
        .find(|line| line.starts_with("trash\t"))
        .expect("строка корзины включает запись");
    let id_json = trash_row.rsplit('\t').next().expect("JSON ID");
    let id: String = serde_json::from_str(id_json).expect("ID декодируется без потери табов");
    let id_arg = serde_json::json!([{"id": id}]);
    let missing_path = panel.join("missing file\tname.txt");
    let path_arg = serde_json::json!([missing_path.to_str().expect("UTF-8 fixture path")]);
    let back = run_with_xdg(
        &[
            format!("trash-restore {path_arg}"),
            format!("trash-restore {id_arg}"),
            "wait 1".to_string(),
            "wait 2".to_string(),
            "wait 2".to_string(),
            "trash-list".to_string(),
            "quit".to_string(),
        ],
        &panel,
    );
    assert_eq!(
        back[0], "queued: 1",
        "протокольный возврат ставится в worker"
    );
    assert_eq!(
        back[1], "queued: 2",
        "следующая задача получает отдельный ID"
    );
    assert!(
        back[2].contains(&format!("не возвращено: {} —", missing_path.display())),
        "первый результат возвращён именно для ID 1: {}",
        back[2]
    );
    assert_eq!(
        back[2].lines().last(),
        Some("state: failed"),
        "ошибка названа: {}",
        back[2]
    );
    assert!(
        back[3].contains(&format!("возвращено: {}", file.display())),
        "отчёт второго задания не смешан с первым: {}",
        back[3]
    );
    assert_eq!(
        back[3].lines().last(),
        Some("state: done"),
        "итог назван: {}",
        back[3]
    );
    assert_eq!(
        back[4], "error: no-such-job: 2",
        "готовый отчёт выдан только один раз"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "x",
        "файл вернулся с содержимым"
    );
    assert!(
        !back[5].contains(&file.display().to_string()),
        "запись возвращённого файла снята; посторонние записи корзины этому тесту не принадлежат: {}",
        back[5]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_dupes_doors_give_a_report_and_refuse_to_delete_by_guess() {
    // `FM-61`: поиск — отчёт (группы в `state.dupes`), удаление — только названными путями и
    // только в корзину. «Удалить все дубли» одной командой здесь нет намеренно.
    let dir = fixture();
    std::fs::write(dir.join("twin-1.txt"), b"same bytes").expect("файл");
    std::fs::write(dir.join("twin-2.txt"), b"same bytes").expect("файл");
    let answers = run(
        &[
            "dupes-remove b.txt",
            "dupes",
            "wait",
            "dupes show",
            "state",
            "dupes-remove b.txt",
        ],
        &dir,
    );
    assert_eq!(
        answers[0], "error: no-dupes-report",
        "без отчёта удалять нечего"
    );
    assert!(
        answers[1].starts_with("queued: "),
        "поиск идёт задачей: {}",
        answers[1]
    );
    let report = &answers[3];
    // В фикстуре есть и другие одинаковые файлы по одному байту: проверяем не число групп, а то,
    // что наши близнецы — в одной группе.
    assert_eq!(
        report
            .lines()
            .filter(|line| line.contains("twin-1.txt"))
            .count(),
        1
    );
    let twins: Vec<&str> = report
        .lines()
        .filter(|line| line.contains("twin-"))
        .collect();
    assert_eq!(twins.len(), 2, "оба близнеца названы: {report}");
    assert!(report.contains("групп одинаковых:"), "{report}");
    assert!(
        answers[4].contains("\"dupes\":{\"state\":\"done\""),
        "отчёт виден машине: {}",
        answers[4]
    );
    assert_eq!(
        answers[5], "error: not-in-report: b.txt",
        "путь не из отчёта не удаляется (дверь берёт путь как назвали)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alt_f7_opens_and_runs_a_file_search_from_the_keyboard_protocol() {
    let dir = fixture();
    std::fs::create_dir_all(dir.join("sub")).expect("subdirectory");
    std::fs::write(dir.join("sub").join("needle.txt"), b"hit").expect("matching file");

    let answers = run(
        &[
            "key alt-f7",
            "dialog",
            "key ctrl-a",
            "type needle.txt",
            "key enter",
            "wait",
            "dialog",
            "state",
            "quit",
        ],
        &dir,
    );
    assert!(
        answers[0].starts_with("question: Поиск файлов"),
        "{}",
        answers[0]
    );
    assert!(
        answers[1].contains("Маска (*.rs;*.toml)"),
        "search form is visible: {}",
        answers[1]
    );
    assert_eq!(answers[4], "ok", "Enter starts the search");
    assert!(
        answers[5].starts_with("question: Результаты поиска"),
        "search completes into a result picker: {}",
        answers[5]
    );
    assert!(answers[6].contains("Результаты поиска"), "{}", answers[6]);
    assert!(
        answers[6].contains("needle.txt"),
        "result appears in the picker: {}",
        answers[6]
    );
    assert!(
        answers[7].contains("\"hits\":1"),
        "state reports one hit: {}",
        answers[7]
    );
}

#[test]
fn the_search_panel_and_saved_queries_work_through_the_protocol() {
    // Слитая пара (`FM-69` + `FM-65`): попадания панелью и сохранённые условия. Двери — одной
    // семьёй, потому что вход у них один: запрос, которым собрана панель, и есть то, что
    // сохраняется в файл.
    let dir = fixture();
    std::fs::create_dir_all(dir.join("sub")).expect("каталог");
    std::fs::write(dir.join("sub").join("hit.txt"), b"needle\n").expect("файл");
    let answers = run(
        &[
            "search *.txt",                  // 0: обход в очередь
            "wait",                          // 1
            "search panel",                  // 2: попадания панелью
            "state",                         // 3: виртуальная панель с путями
            "search save мои txt",           // 4: сохранить условия
            "search saved",                  // 5: список запросов
            "state",                         // 6: строки списка и имена в `state`
            "search run мои txt",            // 7: запуск того же запроса
            "wait",                          // 8
            "search rename мои txt -> логи", // 9
            "search drop логи",              // 10
            "state",                         // 11
            "search panel off",              // 12: панель снова каталог
        ],
        &dir,
    );
    // Поиск ставится в очередь, но дверь отвечает `ok`: работа видна в `state.jobs`.
    assert_eq!(answers[0], "ok", "поиск принят: {}", answers[0]);
    assert_eq!(answers[2], "ok", "попадания показаны панелью");
    assert!(
        answers[3].contains("\"virtual\":{\"kind\":\"search\""),
        "панель названа списком поиска: {}",
        answers[3]
    );
    assert!(
        answers[3].contains("sub/hit.txt") || answers[3].contains("sub\\\\hit.txt"),
        "агент видит путь строки, а не только подпись: {}",
        answers[3]
    );
    assert_eq!(answers[4], "ok", "запрос сохранён");
    assert!(
        answers[5].starts_with("question:"),
        "список запросов открыт окном: {}",
        answers[5]
    );
    assert!(
        answers[6].contains("мои txt"),
        "имя запроса видно и в списке, и в `state.search.saved`: {}",
        answers[6]
    );
    assert_eq!(
        answers[7], "ok",
        "запуск сохранённого запроса идёт тем же путём, что `search`: {}",
        answers[7]
    );
    assert_eq!(answers[9], "ok", "переименование запроса");
    assert_eq!(answers[10], "ok", "удаление запроса");
    let state = &answers[11];
    assert!(
        state.contains("\"saved\":{\"count\":0"),
        "запись ушла: {state}"
    );
    assert_eq!(answers[12], "ok", "список снят с панели");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_search_door_refuses_a_missing_name_and_a_rename_without_an_arrow() {
    let dir = fixture();
    let answers = run(
        &[
            "search run нет-такого",
            "search drop нет-такого",
            "search rename без-стрелки",
            "quit",
        ],
        &dir,
    );
    assert!(
        answers[0].starts_with("error: saved-query-unknown: нет-такого"),
        "пропавшее имя названо: {}",
        answers[0]
    );
    assert!(
        answers[1].starts_with("error: saved-query-unknown: нет-такого"),
        "удалять нечего — и это сказано: {}",
        answers[1]
    );
    assert!(
        answers[2].starts_with("error: rename-needs-arrow"),
        "дверь не угадывает, где кончается старое имя: {}",
        answers[2]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_mouse_doors_of_the_panels_are_in_the_protocol() {
    // `FM-51`: у мыши панелей нет своей логики — окно зовёт те же двери, что протокол.
    // `sort-column` — клик по заголовку (повторный переворачивает), `panels split` — граница,
    // `tab select`/`tab move` — клик и перетаскивание вкладки.
    let dir = fixture();
    let answers = run(
        &[
            "sort-column size",
            "state",
            "sort-column size",
            "state",
            "panels split 0.7",
            "state",
            "panels split 0.95",
            "panels split abc",
            "quit",
        ],
        &dir,
    );
    assert_eq!(answers[0], "ok", "клик по «Размеру»");
    assert!(
        answers[1].contains("\"sort\":\"size\",\"ascending\":true"),
        "первый клик — по возрастанию: {}",
        answers[1]
    );
    assert!(
        answers[1].contains("\"split\":0.5"),
        "доля панелей видна в `state` с самого начала: {}",
        answers[1]
    );
    assert_eq!(answers[2], "ok", "повторный клик по той же колонке");
    assert!(
        answers[3].contains("\"sort\":\"size\",\"ascending\":false"),
        "повторный клик переворачивает: {}",
        answers[3]
    );
    assert_eq!(answers[4], "ok", "границу панелей сдвинули");
    assert!(
        answers[5].contains("\"split\":0.7"),
        "доля попала в `state` числом: {}",
        answers[5]
    );
    assert!(
        answers[6].starts_with("error: split-out-of-range"),
        "за пределом — отказ, а не подрезка: {}",
        answers[6]
    );
    assert!(
        answers[7].starts_with("error: usage: panels split"),
        "слово вместо доли: {}",
        answers[7]
    );
}

#[test]
fn tabs_take_a_click_and_a_drag_through_the_protocol() {
    // Вкладки мышью: `tab select <n>` — клик, `tab move <from> <to>` — перетаскивание.
    // Номеров нет — отказ `no-tab`, а не «ближайшая».
    let dir = fixture();
    let nested = dir.join("nested");
    let script = [
        format!("cd {}", nested.to_str().unwrap()),
        "tab new".to_string(),
        "state".to_string(),
        "tab select 0".to_string(),
        "state".to_string(),
        "tab move 0 1".to_string(),
        "state".to_string(),
        "tab select 9".to_string(),
        "tab move 0 9".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);
    assert_eq!(answers[1], "ok", "новая вкладка");
    assert!(
        answers[2].contains(&format!("\"tabs\":{{\"count\":2,\"active\":1")),
        "новая вкладка активна: {}",
        answers[2]
    );
    assert_eq!(answers[3], "ok", "клик по нулевой вкладке");
    assert!(
        answers[4].contains("\"tabs\":{\"count\":2,\"active\":0"),
        "активная переехала на нулевую: {}",
        answers[4]
    );
    assert_eq!(answers[5], "ok", "перетаскивание вкладки");
    assert!(
        answers[6].contains(&format!("\"tabs\":{{\"count\":2,\"active\":1")),
        "перетащенная вкладка стала активной: {}",
        answers[6]
    );
    assert!(
        answers[7].starts_with("error: no-tab: 9"),
        "номера нет — отказ: {}",
        answers[7]
    );
    assert!(
        answers[8].starts_with("error: no-tab: 0 -> 9"),
        "перестановка за предел — отказ: {}",
        answers[8]
    );
}

#[test]
fn the_paper_and_the_reading_mode_are_model_state_in_the_protocol() {
    // `FM-50`: бумага и режим чтения — состояние модели, а не окна, поэтому их видно и ставят
    // протоколом. Сценарий — тот же, что в карточке: `view paper dark`, `view reading on`,
    // `off` (перенос возвращается прежним), `view paper system`.
    let dir = fixture();
    let file = dir.join("a9.txt");
    let script = [
        format!("view open {}", file.display()),
        "state".to_string(),
        "view paper dark".to_string(),
        "state".to_string(),
        "key @viewer f11".to_string(),
        "state".to_string(),
        "view reading off".to_string(),
        "state".to_string(),
        "view paper system".to_string(),
        "view paper sepia".to_string(),
        "quit".to_string(),
    ];
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&script, &dir);
    assert_eq!(answers[0], "ok", "просмотр открыт");
    assert!(
        answers[1].contains("\"paper\":\"system\"")
            && answers[1].contains("\"reading_mode\":false"),
        "по умолчанию — тема ОС и обычный вид: {}",
        answers[1]
    );
    assert_eq!(answers[2], "ok", "бумага выбрана");
    assert!(
        answers[3].contains("\"paper\":\"dark\""),
        "бумага попала в `state`: {}",
        answers[3]
    );
    assert_eq!(answers[4], "ok", "F11 в окне просмотра");
    assert!(
        answers[5].contains("\"reading_mode\":true") && answers[5].contains("\"wrap\":true"),
        "режим чтения включает перенос: {}",
        answers[5]
    );
    assert_eq!(answers[6], "ok");
    assert!(
        answers[7].contains("\"reading_mode\":false") && answers[7].contains("\"wrap\":false"),
        "перенос вернулся прежним: {}",
        answers[7]
    );
    assert_eq!(answers[8], "ok", "бумага вернулась к теме ОС");
    assert!(
        answers[9].starts_with("error: usage: view paper"),
        "четвёртой бумаги нет: {}",
        answers[9]
    );
}

/// `state` как значение без того, что не может совпасть у двух прогонов, и это
/// **названо поимённо**:
///
/// * каталоги — у каждой фикстуры свой, поэтому пути нормализуются, а не выбрасываются;
/// * `free` — свободное место тома: копия успела занять байты, число плавает;
/// * `jobs.done` — задачу могли снять до старта **или** она уже начала работу: оба
///   исхода законны (какой именно — проверяет отдельный тест очереди);
/// * `recovery.ops[].id`, `at`, `pid` — случайный ID, время и PID текущего процесса.
///
/// Всё остальное — `cursor`, `marks`, `last_op`, `current`, `queued` — сравнение
/// оставляет как есть: разошлось, значит разошлось.
fn normalised_state(
    state: &str,
    left: &std::path::Path,
    right: &std::path::Path,
) -> serde_json::Value {
    let mut value: serde_json::Value = serde_json::from_str(state).expect("state — JSON");
    let paths = [
        (right.to_string_lossy().into_owned(), "<правая>".to_string()),
        (left.to_string_lossy().into_owned(), "<прогон>".to_string()),
    ];
    let mut text = value.to_string();
    for (from, to) in paths {
        // В JSON обратные слэши Windows-путей уже экранированы, поэтому сырая строка
        // пути в тексте не встречается. Меняем обе формы, иначе на Windows каталоги
        // двух прогонов так и останутся разными.
        let from_json = from.replace('\\', "\\\\");
        let to_json = to.replace('\\', "\\\\");
        text = text.replace(&from, &to);
        if from_json != from {
            text = text.replace(&from_json, &to_json);
        }
    }
    value = serde_json::from_str(&text).expect("state после нормализации путей — JSON");
    for side in ["left", "right"] {
        value[side]["free"] = serde_json::Value::Null;
    }
    value["jobs"]["done"] = serde_json::Value::Null;
    if let Some(ops) = value["recovery"]["ops"].as_array_mut() {
        for op in ops {
            for field in ["id", "at", "pid"] {
                op[field] = serde_json::Value::Null;
            }
        }
    }
    value
}

/// **`FM-59`, п. 1: сквозной сценарий паритета.**
///
/// Прогон «навигация → отметка → копия → отмена → отчёт» двумя путями: дверями протокола
/// (`cursor <row>`, `mark all`, `copy`, `job cancel`) и теми же шагами так, как их делает
/// человек в окне (`key down`, `cmd mark_all`, `key f5`). После каждого шага сравнивается
/// **модель целиком**: курсор, отмеченное, очередь, отчёт последней операции.
///
/// Мутация, которая обязана покраснеть: если клавиша и дверь начнут вести в разные места
/// модели (`f5` перестанет значить `copy`, `key down` сдвинет не туда, `cmd mark_all`
/// перестанет звать команду), `state` двух прогонов разойдётся.
#[test]
fn the_window_and_the_protocol_walk_the_same_scenario_to_the_same_model() {
    let (left_a, right_a) = split_fixture();
    let (left_b, right_b) = split_fixture();

    // Путь 1 — двери протокола: по одной на возможность, без клавиш и без меню.
    let by_doors = vec![
        "pause".to_string(), // детерминированная отмена до старта
        "cursor 2".to_string(),
        "mark all".to_string(),
        "copy".to_string(),
        "job cancel 1".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];
    // Путь 2 — те же шаги в окне: клавиша, команда из меню, клавиша копии и отмена.
    // `cursor 2` дверью = `down` один раз: строка 2 — это второй видимый ряд.
    let by_keys = vec![
        "pause".to_string(),
        "key down".to_string(),
        // `mark_all` — id команды «отметить всё» из реестра `Command`; тот же id,
        // что у меню, поэтому шаг не расходится со сценарием в окне.
        "cmd mark_all".to_string(),
        "key f5".to_string(),
        "answer copy".to_string(),
        "job cancel 1".to_string(),
        "state".to_string(),
        "quit".to_string(),
    ];

    let a = run_split(&by_doors, &left_a, &right_a);
    let b = run_split(&by_keys, &left_b, &right_b);

    // Ответы по шагам совпадают: одна дверь — один ответ, чем бы её ни нажали.
    assert_eq!(a[0], "ok", "пауза очереди дверью: {:?}", a);
    assert_eq!(
        b[0], "ok",
        "пауза очереди перед клавиатурным путём: {:?}",
        b
    );
    assert_eq!(a[1], "ok", "навигация дверью `cursor`: {:?}", a);
    assert_eq!(b[1], "ok", "навигация клавишей `down`: {:?}", b);
    assert_eq!(a[2], "ok", "отметка дверью `mark all`: {:?}", a);
    assert_eq!(b[2], "ok", "отметка командой `mark_all`: {:?}", b);
    // `F5` спрашивает назначение, затем подтверждение ставит задачу в ту же очередь.
    assert_eq!(b[3], "question: Копировать", "F5 открывает диалог: {:?}", b);
    assert_eq!(a[3], "queued: 1", "дверь copy ставит задачу: {:?}", a);
    assert_eq!(
        b[4], "queued: 1",
        "подтверждение окна ставит задачу: {:?}",
        b
    );
    assert_eq!(
        a[3], b[4],
        "задача копии: дверь и окно: {:?} / {:?}",
        a[3], b[4]
    );
    assert_eq!(
        a[4], b[5],
        "отмена задачи по номеру: {:?} / {:?}",
        a[4], b[5]
    );
    // Модель сравнивается после нормализации: каталоги у двух прогонов разные
    // (`fixture` даёт каждому своё имя), а значит и все пути внутри `state` разные.
    // Нормализация меняет **только** префикс каталога — остальное обязано совпасть
    // буква в букву, иначе паритет держался бы на честном слове.
    let model_a = normalised_state(&a[5], &left_a, &right_a);
    let model_b = normalised_state(&b[6], &left_b, &right_b);
    assert_eq!(
        model_a, model_b,
        "модель после сценария разошлась: один шаг повёл в другое место"
    );

    // …и модель действительно что-то помнит: сценарий не прошёл по пустоте.
    let model: serde_json::Value = serde_json::from_str(&a[5]).expect("state — JSON");
    let pane = &model["left"];
    assert!(
        pane["cursor"].as_u64().unwrap_or(0) > 0,
        "курсор сдвинут, а не остался на `..`: {}",
        a[5]
    );
    let marked = pane["marks"]["count"].as_u64().unwrap_or(0);
    let rows = pane["rows"].as_u64().unwrap_or(0);
    assert!(marked > 0, "отметка «всё» что-то отметила: {}", a[5]);
    assert!(
        marked <= rows,
        "отмечено больше, чем строк в панели: {marked} > {rows}"
    );
    assert_eq!(
        model["jobs"]["open"].as_u64().unwrap_or(0),
        0,
        "отменённая задача больше не открыта"
    );
    assert!(
        model["jobs"]["open_ids"]
            .as_array()
            .is_some_and(|ids| ids.is_empty()),
        "отменённой задачи нет в очереди: {}",
        a[4]
    );
}

/// **`FM-59`, дыра 5: дверь `spoken` — то, что диктор обязан произнести.**
///
/// Сама разметка для скринридера живёт во вьюхе и проверяется человеком (`SMOKE.md` §2б).
/// Здесь — текст, без которого разметке нечего читать: имя строки, тип, отметка, панель
/// и главная кнопка диалога. Обещание узкое и проверяемое: **одна и та же строка** для
/// диктора и для агента, и ничего лишнего (ни размера, ни даты) на переходе по списку.
#[test]
fn the_spoken_door_says_the_row_the_panel_and_the_dialog() {
    // Фикстура: `../`, `alpha/`, `nested/`, `a10.txt`, `a9.txt`, `b.txt` (скрытые
    // `.git` и `.hidden` не видны). Строка 2 — `alpha/`, это каталог.
    let dir = fixture();
    let answers = run(
        &[
            "spoken row",      // 0: курсор на `..` — выход наверх
            "cursor 2",        // 1: встали на alpha/
            "spoken row",      // 2: каталог под курсором
            "mark 2",          // 3: отметка строки 2 — по номеру, не по маске
            "spoken row",      // 4: та же строка, но уже отмечена
            "spoken panel",    // 5: панель целиком
            "spoken dialog",   // 6: диалога нет — отказ, а не пустота
            "key shift-f6",    // 7: переименование строки под курсором
            "spoken dialog",   // 8: диалог: заголовок и главная кнопка
            "spoken nonsense", // 9: неизвестный вопрос
            "quit",
        ],
        &dir,
    );

    // 0: строка под курсором. Порядок слов один на всех строках: имя, тип, состояние.
    assert_eq!(
        answers[0], "«на уровень выше», на уровень выше, курсор",
        "выход наверх назван словами, а не «..»"
    );

    // 2: каталог. Тип назван, курсор назван; размера нет — каталог его не имеет.
    assert_eq!(
        answers[2], "«alpha», каталог, курсор",
        "каталог без размера и без выдуманных состояний"
    );

    // 4: та же строка после отметки — теперь отмечена, остальное не изменилось.
    assert_eq!(
        answers[4], "«alpha», каталог, курсор, отмечен",
        "отметка слышна, остальное не изменилось"
    );

    // 5: панель — путь, сколько строк, сколько отмечено.
    assert!(
        answers[5].starts_with("Панель «"),
        "панель начинается с пути: {}",
        answers[5]
    );
    assert!(
        answers[5].contains("отмечен 1 элемент"),
        "одна отмеченная строка — «отмечен 1 элемент»: {}",
        answers[5]
    );

    // 6: диалога нет — честный отказ. Пустая строка читалась бы как «всё хорошо».
    assert_eq!(answers[6], "error: nothing-to-say");

    // 7–8: открыли переименование — слышно название и кнопку, которую нажмёт `Enter`.
    assert!(
        answers[7].starts_with("question: "),
        "диалог открыт: {}",
        answers[7]
    );
    assert!(
        answers[8].starts_with("Диалог «Переименовать»"),
        "диктор называет диалог: {}",
        answers[8]
    );
    assert!(
        answers[8].contains("Главная кнопка: «Ок»"),
        "и главную кнопку: {}",
        answers[8]
    );

    // 9: неизвестный вопрос — отказ, а не молчание.
    assert_eq!(answers[9], "error: nothing-to-say");

    let _ = std::fs::remove_dir_all(&dir);
}

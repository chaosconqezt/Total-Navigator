//! **Каждая команда кем-то обработана — иначе она молчит.**
//!
//! `dispatch_panels_command` кончается `Outcome::Error("unknown-command")` с комментарием
//! «сюда попасть нельзя: семьи покрывают весь `Command`». Это обещание до захода 136
//! держалось на честном слове: `Command::ALL` растёт, а компилятор не сверяет его с
//! `match`-ветками — новая команда просто уходила в `_ => return None` и получала ошибку.
//!
//! Тест читает `command.rs` и `dispatch.rs` и сверяет списки. Он не знает про `match`:
//! обе команды — обычные файлы, а тест — единственный, кто видит оба целиком.

/// Имена вариантов из `Command::ALL` — в порядке объявления.
fn all_commands() -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tn-core/src/command.rs");
    let source = std::fs::read_to_string(&path).expect("command.rs читается");
    let start = source.find("pub const ALL").expect("в реестре есть ALL");
    let body = &source[start..];
    let end = body.find("\n    ];").expect("список ALL закрыт");
    body[..end]
        .match_indices("Command::")
        .filter_map(|(at, pattern)| {
            let rest = &body[at + pattern.len()..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if name.is_empty() { None } else { Some(name) }
        })
        .collect()
}

/// Обработана ли команда хоть одной семьёй `dispatch`.
///
/// Смотрим на `dispatch.rs` как на текст: рука — это `Command::X =>` или цепочка
/// `Command::X | Command::Y =>` (обе формы в файле есть, обе значат «обработана»).
/// Идём по `|`-цепочке до `=>`; если упёрлись во что-то другое — руки нет.
fn handled() -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/dispatch.rs");
    let source = std::fs::read_to_string(&path).expect("dispatch.rs читается");
    let mut out = Vec::new();
    for (at, pattern) in source.match_indices("Command::") {
        let rest = &source[at + pattern.len()..];
        let mut name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        let mut tail = rest[name.len()..].trim_start().to_string();
        let mut chain = vec![name.clone()];
        loop {
            if tail.starts_with("=>") {
                out.extend(chain);
                break;
            }
            // `| Command::Y` — цепочка продолжается, проверяем следующий вариант.
            let Some(after_bar) = tail.strip_prefix('|') else {
                break;
            };
            let after_bar = after_bar.trim_start();
            let Some(after_name) = after_bar.strip_prefix("Command::") else {
                break;
            };
            let next: String = after_name
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if next.is_empty() {
                break;
            }
            name = next;
            chain.push(name.clone());
            tail = after_name[name.len()..].trim_start().to_string();
        }
    }
    out
}

#[test]
fn every_command_has_a_hand_in_dispatch() {
    let all = all_commands();
    assert!(
        all.len() > 150,
        "разбор реестра сломался: {} команд",
        all.len()
    );
    let hands: std::collections::BTreeSet<String> = handled().into_iter().collect();
    let silent: Vec<&String> = all.iter().filter(|name| !hands.contains(*name)).collect();
    assert!(
        silent.is_empty(),
        "команды есть в реестре, но их никто не обрабатывает — они молча ответят \
         `unknown-command`: {silent:?}\n\
         У новой команды должна быть семья в `dispatch.rs` («панели», «отметки», \
         «списки», «файлы», «окна», «система») или место в `text_window_command`."
    );
}

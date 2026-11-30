# Карточка: системный буфер (10 пунктов «Инструментов»)

**Зачем:** «Копировать имена/пути/колонки» кладут текст в системный буфер.

## Адреса

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-core/src/menu.rs` | раздел «Инструменты», `MenuEntry::Missing(...)` с «буфер» | ~250–270 |
| `crates/tn-shell/src/lib.rs` | `pub struct Clipboard`, `clipboard_set`, `dispatch` | искать по имени |
| `crates/tn-core/src/command.rs` | список вариантов и `id()` | ~220–240 |

## Что сделать

1. `crates/tn-core/src/clipboard.rs`: `trait SystemClipboard { set_text/get_text }`,
   `NullClipboard`, `MemoryClipboard` (для тестов).
2. Новый крейт `crates/tn-platform`: `clipboard.rs` на `arboard` под фичей `system`,
   `terminal.rs` (`open_terminal(dir)`).
3. `tn-app/src/main.rs`: инжекция `Shell::with_clipboard(Box::new(ArboardClipboard::default()))`.
4. Десять команд (`clipboard_names`, `clipboard_names_unc`, `clipboard_target_path`,
   `columns_save_ansi`, …) — полный список и содержимое буфера в `docs/KEYS.md` §7a.
5. Пункты меню: `MenuEntry::Missing` → `MenuEntry::Item`.

## Чего не трогать

- внутренний буфер файловых операций (`Ctrl+C`/`Ctrl+V`) — он работает и остаётся.

## Проверка

```bash
cargo test -p tn-shell clipboard
cargo check -p tn-app --features gui
```

## Приёмка

- [ ] без системного буфера — `error: no-clipboard`, а не тишина;
- [ ] `clipboard_target_path` кладёт каталог **второй** панели;
- [ ] ANSI-файл: `\r\n`, байтов >127 нет.

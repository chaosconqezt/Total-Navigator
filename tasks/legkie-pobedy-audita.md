# Карточка FM-48: лёгкие победы аудита `F3`/`F4` — фокус окна, один переход к строке, слежение

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает строкой «Заход N» в `PLAN.md`, а файл удаляется).

**Статус:** [ ]

**Заход:** 52 · аудит F3/F4 (находки B3, M1, M2 отчёта `/home/user/audit-f3-f4-2026-12-02.md`).

**Зачем:** три вещи, которые чинятся механически, но каждый день мешают:
с клавиатуры протокола до просмотра не достучаться, если открыта правка (`key down` двигает каретку
правки, а `Esc` закрывает просмотр — «наполовину»); переход к строке живёт тремя правилами и в
просмотре по-разному понимает `0x` из двери и из диалога; слежение за внешней правкой написано
дважды, и у просмотра из-за этого нет кнопки «Игнорировать».

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-shell/src/press.rs` | `Shell::press` — фиксированный порядок «правка, потом просмотр» | — |
| `crates/tn-shell/src/lib.rs` | `press_in` (его зовёт окно), `last_viewer_watch`, `last_editor_watch` | — |
| `crates/tn-shell/src/viewer.rs` | `watch_viewer_now`, `poll_viewer_watch`, `viewer_goto`, `viewer_goto_line` | — |
| `crates/tn-shell/src/editor.rs` | `watch_editor_now`, `poll_editor_watch`, `editor_goto_line`, `editor_ignore_external_change` | — |
| `crates/tn-shell/src/textwindow.rs` | `TextWindow` — сюда `ignored_stamp` из двух окон | — |
| `crates/tn-shell/src/state.rs` | блоки `viewer`/`editor` (`external_change`) | — |
| `crates/tn-tui/src/protocol/*.rs` | разбор `key` — сюда форма `key @viewer <клавиша>`, `view goto <место>` | — |
| `crates/tn-tui/tests/protocol.rs` | тесты клавиш в окнах и перехода к строке | — |
| `docs/HEADLESS.md`, `docs/KEYS.md` | формы `key @<окно>` и переход к строке | — |

Больше в коде ничего не открывать. Нужен адрес, которого нет в таблице — вопрос человеку.

## Что сделать

1. **Фокус окна в протоколе (B3).** `key @viewer down` / `key @editor down` — клавиша уходит в
   названное окно (тот же `press_in`, что у окон GPUI, второго пути поведения нет); без приставки —
   прежнее правило «правка, потом просмотр». `Esc` в форме `@viewer` закрывает просмотр, а не правит
   буфер. Состояние фокуса — `state.text.focus` (`viewer` | `editor` | `null`), его же ставит `view open`
   и `edit open`.
2. **Один переход к строке (M2).** `Shell::goto_text(kind, input)`: `12` — строка, `0x1A40` — смещение
   у просмотра (в правке честный отказ `not-hex-view`), отказ `line-out-of-range` один на оба окна;
   двери `view goto`/`editor goto` и диалог `Ctrl+G` идут в него же.
3. **Слежение за внешней правкой — один код (M1).** `Shell::watch_text_now(kind)` и
   `Shell::poll_text_watch(kind)`; `ignored_stamp` переезжает в `TextWindow`, поэтому у просмотра
   появляется `viewer_ignore_external_change` и третья кнопка в баннере, как у правки.
4. `state.viewer.external_change` ведёт себя как у правки: `true`, пока файл изменён снаружи и метка
   не принята кнопкой «Игнорировать».

## Чего не трогать

- выделение, мышь, буфер обмена — **второй агент**;
- форму `state.viewer`/`state.editor` в целом — её сводит `F4-19` (заход 51), здесь только
  `external_change` и `text.focus`;
- тесты, которых нет в таблице адресов (`AGENTS.md` §5.9).

## Проверка

```bash
cargo test -p tn-shell viewer
cargo test -p tn-shell editor
cargo test -p tn-tui --test protocol
```

## Приёмка (что должно быть видно)

- [ ] `edit open a.txt`, `view open a.txt`, `key @viewer down` листает просмотр, а буфер правки стоит;
- [ ] `key esc` после этого закрывает просмотр, правка остаётся;
- [ ] `view goto 0x40` и `Ctrl+G` дают один и тот же отказ/переход, у правки `0x80` — `not-hex-view`;
- [ ] у просмотра есть «Игнорировать» (дверь `view ignore-change`), баннер гаснет, `state` это видит;
- [ ] `state.text.focus` называет окно, куда уйдёт клавиша.

## Доки, которые надо поправить

- `docs/HEADLESS.md` — `key @<окно>`, `view goto`, `view ignore-change`, `state.text.focus`.
- `docs/KEYS.md` — переход к строке: `0x` только в просмотре.
- `roadmap/FM_roadmap.md` — `FM-48`.

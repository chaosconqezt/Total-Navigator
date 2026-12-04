use super::*;

    use super::*;

    #[test]
    fn click_height_and_paint_height_are_the_same_number() {
        // Клик считает строку по `ROW_HEIGHT`, отрисовка задаёт ту же высоту:
        // разойтись они не имеют права, иначе мышь попадает не в ту строку.
        let visible = visible_rows(760.0);
        let rows = crate::input::click_row(ROW_HEIGHT * 2.5, ROW_HEIGHT, 0, visible, 100);
        assert_eq!(rows, Some(2));
        assert_eq!(
            crate::input::click_row(ROW_HEIGHT * 2.5, ROW_HEIGHT, 0, visible, 100),
            Some(2),
            "клик считается тем же числом строк, что и отрисовка"
        );
    }

    fn scroll_event(delta: gpui_kit::ScrollDelta) -> gpui_kit::ScrollEvent {
        gpui_kit::ScrollEvent {
            delta,
            ..Default::default()
        }
    }

    #[test]
    fn a_wheel_notch_is_three_rows_and_a_trackpad_is_counted_in_pixels() {
        // Знак и величина платформы: X11-бэкенд шлёт ровно `+3` строки на одно
        // деление колеса вверх, `-3` — вниз. Значит, умножать нечего, только
        // перевернуть знак: вниз по списку — плюс.
        let up = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., 3.)));
        assert_eq!(wheel_rows(&up), -3, "колесо вверх — три строки вверх по списку");
        let down = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -3.)));
        assert_eq!(wheel_rows(&down), 3, "колесо вниз — три строки вниз");
        let one = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -1.)));
        assert_eq!(wheel_rows(&one), 1, "строки не множатся на три ещё раз");

        // Тачпад приходит пикселями: 20 пикселей — строка, знак тот же платформенный.
        let pixels_down = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-40.),
        )));
        assert_eq!(wheel_rows(&pixels_down), 2, "40 пикселей вниз — две строки вниз");
        let tiny = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-5.),
        )));
        assert_eq!(wheel_rows(&tiny), 0, "полстроки — ещё не прокрутка");
    }

    #[test]
    fn progress_is_a_percentage_and_never_a_division_by_zero() {
        assert_eq!(percent_of(0, 0), None, "нечего измерять");
        assert_eq!(percent_of(2, 5), Some(40));
        assert_eq!(percent_of(5, 5), Some(100));
        assert_eq!(percent_of(7, 5), Some(100), "больше ста не бывает");
        assert_eq!(percent_of(u64::MAX, 3), Some(100), "переполнение не паникует");
    }

    #[test]
    fn the_visible_row_count_comes_from_the_window_height() {
        // Высокое окно показывает больше строк, низкое — меньше, но никогда ноль:
        // пустой список без причины хуже, чем одна строка и прокрутка.
        assert_eq!(visible_rows(200.0), 1, "низкое окно всё равно что-то показывает");
        let small = visible_rows(600.0);
        let large = visible_rows(1000.0);
        assert!(small >= 20, "{small}");
        assert!(large > small, "высокое окно вмещает больше: {large} > {small}");
        assert_eq!(
            large,
            ((1000.0 - CHROME_HEIGHT) / ROW_HEIGHT).floor() as usize,
            "число строк = остаток высоты после хрома, делённый на высоту строки"
        );
        assert!(visible_rows(0.0) >= 1);
    }

    #[test]
    fn the_window_title_shows_the_active_pane_and_follows_tab() {
        // Заголовок окна — место, где человек ищет «где я». Он обязан меняться
        // вместе с панелью, иначе свёрнутое окно врёт.
        let dir = std::env::temp_dir().join(format!("tn-title-{}", std::process::id()));
        let other = dir.join("other");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&other).expect("каталог");
        let shell = Shell::new_at(&dir, &other).expect("оболочка");
        let title = window_title(&shell);
        assert!(title.starts_with(&dir.display().to_string()), "{title}");
        assert!(title.ends_with("Total Navigator"), "{title}");

        let mut shell = shell;
        shell.dispatch_switch(Side::Right);
        let other_title = window_title(&shell);
        assert!(
            other_title.starts_with(&other.display().to_string()),
            "заголовок следует за активной панелью: {other_title}"
        );
    }

    #[test]
    fn a_queued_outcome_names_the_job_number() {
        assert_eq!(status_text(&Outcome::Queued(3)), "в очередь: задача 3");
    }

    #[test]
    fn status_text_names_the_blocker_instead_of_silence() {
        // Пометку «не реализовано» строка состояния ещё умеет — но команд без
        // реализации в оболочке больше нет, поэтому этот путь и есть заглушка
        // на будущее, а не ответ для `F4` или `Alt+Enter`.
        let outcome = Outcome::NotImplemented(tn_core::command::Command::View);
        assert!(status_text(&outcome).contains("не реализовано"), "{}", status_text(&outcome));
        let question = Outcome::Question("Новый каталог".to_string());
        assert!(status_text(&question).contains("Новый каталог"));
        let error = Outcome::Error("bad-name".to_string());
        assert!(status_text(&error).contains("bad-name"));
    }
}


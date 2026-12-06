use super::*;

    #[test]
    fn click_height_and_paint_height_are_the_same_number() {
        // Клик считает строку по той же высоте, что и отрисовка (токен `ROW_HEIGHT`,
        // переведённый в пиксели окна): разойтись они не имеют права.
        let row = 20.0;
        let visible = visible_rows_for(760.0, row, 32.0);
        let rows = crate::input::click_row(row * 2.5, row, 0, visible, 100);
        assert_eq!(rows, Some(2));
        assert_eq!(
            crate::input::click_row(row * 2.5, row, 0, visible, 100),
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
        let row = 20.0;
        let up = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., 3.)));
        assert_eq!(wheel_rows(&up, row), -3, "колесо вверх — три строки вверх по списку");
        let down = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -3.)));
        assert_eq!(wheel_rows(&down, row), 3, "колесо вниз — три строки вниз");
        let one = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -1.)));
        assert_eq!(wheel_rows(&one, row), 1, "строки не множатся на три ещё раз");

        // Тачпад приходит пикселями: 20 пикселей — строка, знак тот же платформенный.
        let pixels_down = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-40.),
        )));
        assert_eq!(wheel_rows(&pixels_down, row), 2, "40 пикселей вниз — две строки вниз");
        let tiny = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-5.),
        )));
        assert_eq!(wheel_rows(&tiny, row), 0, "полстроки — ещё не прокрутка");
    }

    #[test]
    fn trackpad_pixel_deltas_accumulate_until_a_whole_row() {
        let row = 20.0;
        let mut remainder = 0.0;
        let quarter_row = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-5.),
        )));
        assert_eq!(wheel_rows_accumulated(&quarter_row, row, &mut remainder), 0);
        assert_eq!(wheel_rows_accumulated(&quarter_row, row, &mut remainder), 0);
        assert_eq!(wheel_rows_accumulated(&quarter_row, row, &mut remainder), 0);
        assert_eq!(wheel_rows_accumulated(&quarter_row, row, &mut remainder), 1);
        assert!(remainder.abs() < f32::EPSILON);

        let quarter_up = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(5.),
        )));
        assert_eq!(wheel_rows_accumulated(&quarter_up, row, &mut remainder), 0);
        assert_eq!(wheel_rows_accumulated(&quarter_up, row, &mut remainder), 0);
        assert_eq!(wheel_rows_accumulated(&quarter_up, row, &mut remainder), 0);
        assert_eq!(wheel_rows_accumulated(&quarter_up, row, &mut remainder), -1);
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
    fn conditional_filter_and_status_rows_reduce_the_visible_row_budget() {
        let row = 20.0;
        let bar = 32.0;
        let base = visible_rows_for_reserved(1000.0, row, row, bar, 0.0);
        let status = visible_rows_for_reserved(1000.0, row, row, bar, 22.0);
        let two_filters = visible_rows_for_reserved(1000.0, row, row, bar, row * 2.0);
        assert!(status < base, "строка статуса должна уменьшать бюджет: {status} < {base}");
        assert!(two_filters < base, "фильтры обеих панелей должны уменьшать бюджет: {two_filters} < {base}");
    }

    #[test]
    fn the_visible_row_count_comes_from_the_window_height() {
        // Высокое окно показывает больше строк, низкое — меньше, но никогда ноль:
        // пустой список без причины хуже, чем одна строка и прокрутка.
        let row = 20.0;
        let bar = 32.0;
        assert_eq!(visible_rows_for(200.0, row, bar), 1, "низкое окно всё равно что-то показывает");
        let small = visible_rows_for(600.0, row, bar);
        let large = visible_rows_for(1000.0, row, bar);
        assert!(small >= 19, "{small}");
        assert!(large > small, "высокое окно вмещает больше: {large} > {small}");
        // Хром формулы — семь строк (заголовок, вкладки, шапка панели, колонки, строка
        // сводки и две служебные полосы), одна панель инструментов и 8 px воздуха:
        // `visible_rows_for_reserved` считает именно так, и тест обязан считать так же —
        // иначе он сторожит не код, а свою копию.
        let chrome = row * 7.0 + bar + 8.0;
        assert_eq!(
            large,
            ((1000.0 - chrome) / row).floor() as usize,
            "число строк = остаток высоты после хрома, делённый на высоту строки"
        );
        assert!(visible_rows_for(0.0, row, bar) >= 1);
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

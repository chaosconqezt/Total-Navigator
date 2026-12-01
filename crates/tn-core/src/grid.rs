//! Раскладка сетки эскизов: арифметика, а не рисование.
//!
//! Сетка — это не «красиво», а правило: сколько ячеек в строке, где курсор,
//! куда он идёт от стрелки и какая ячейка под мышью. Ошибка здесь видна как
//! «стрелка вниз увела на два файла» и ловится только тестом, поэтому вся
//! арифметика живёт в одном месте — `tn-core`, без окна и без диска.
//!
//! Модель панели (`Pane`) хранит `grid_columns`: 0 — обычный список, больше
//! нуля — сетка. Ширину окна знает вьюха, а не модель, поэтому число колонок
//! приходит снаружи (`Shell::set_grid_columns`).

/// Сколько ячеек в строке помещается в такую ширину.
///
/// `>= 1` всегда: сетка в одну колонку — это тоже сетка, а не пустой экран.
pub fn columns_for(width: u32, cell: u32) -> usize {
    if cell == 0 {
        return 1;
    }
    ((width / cell) as usize).max(1)
}

/// Строка сетки, в которой стоит курсор (`0` — верхняя).
pub fn row_of(index: usize, columns: usize) -> usize {
    if columns == 0 {
        return index;
    }
    index / columns
}

/// Колонка сетки, в которой стоит курсор (`0` — левая).
pub fn column_of(index: usize, columns: usize) -> usize {
    if columns == 0 {
        return 0;
    }
    index % columns
}

/// Индекс ячейки по строке и колонке. За пределами списка — `None`: пустая
/// клетка сетки не должна двигать курсор на несуществующий файл.
pub fn index_of(row: usize, column: usize, columns: usize, total: usize) -> Option<usize> {
    if columns == 0 || total == 0 {
        return None;
    }
    let index = row * columns + column;
    (index < total).then_some(index)
}

/// Куда уйдёт курсор от стрелки.
///
/// Правила (как в TC и в любом файловом менеджере с сеткой):
/// - влево/вправо — на одну ячейку, но не за край **списка**;
/// - вверх/вниз — на строку сетки, то есть на `columns` ячеек;
/// - вниз в последней неполной строке курсор остаётся в той же колонке, а если
///   такой колонки в последней строке нет — встаёт на последнюю ячейку списка.
pub fn step(
    cursor: usize,
    dx: isize,
    dy: isize,
    columns: usize,
    total: usize,
) -> usize {
    if total == 0 {
        return 0;
    }
    let columns = columns.max(1);
    let last = total - 1;
    let cursor = cursor.min(last);
    let row = row_of(cursor, columns) as isize;
    let column = column_of(cursor, columns) as isize;

    if dx != 0 {
        let target = cursor as isize + dx;
        return target.clamp(0, last as isize) as usize;
    }
    if dy == 0 {
        return cursor;
    }
    let target_row = (row + dy).max(0) as usize;
    match index_of(target_row, column as usize, columns, total) {
        Some(index) => index,
        // В последней строке этой колонки нет — встаём на её последнюю ячейку,
        // но только если идём вниз: вверх так делать незачем, там строка полная.
        None if dy > 0 => last,
        None => cursor,
    }
}

/// Ячейка под мышью: `(x, y)` от левого верхнего угла сетки.
#[allow(clippy::too_many_arguments)]
pub fn cell_at(
    x: f32,
    y: f32,
    cell_width: f32,
    cell_height: f32,
    columns: usize,
    scroll: usize,
    visible_rows: usize,
    total: usize,
) -> Option<usize> {
    if total == 0 || cell_width <= 0.0 || cell_height <= 0.0 || columns == 0 {
        return None;
    }
    if x < 0.0 || y < 0.0 {
        return None;
    }
    let column = (x / cell_width).floor() as usize;
    if column >= columns {
        // Правее последней колонки — пустое место, а не «последняя ячейка».
        return None;
    }
    let row = (y / cell_height).floor() as usize;
    if row >= visible_rows.max(1) {
        return None;
    }
    index_of(scroll / columns + row, column, columns, total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_come_from_width_and_never_drop_to_zero() {
        assert_eq!(columns_for(800, 100), 8);
        assert_eq!(columns_for(99, 100), 1, "уже ячейки — одна колонка");
        assert_eq!(columns_for(0, 100), 1, "нулевая ширина — всё равно одна");
        assert_eq!(columns_for(800, 0), 1, "нулевая ячейка не делит на ноль");
    }

    #[test]
    fn row_and_column_are_the_division_by_columns() {
        assert_eq!((row_of(0, 4), column_of(0, 4)), (0, 0));
        assert_eq!((row_of(3, 4), column_of(3, 4)), (0, 3));
        assert_eq!((row_of(4, 4), column_of(4, 4)), (1, 0));
        assert_eq!((row_of(5, 4), column_of(5, 4)), (1, 1));
    }

    #[test]
    fn index_beyond_the_list_is_none() {
        assert_eq!(index_of(0, 0, 4, 10), Some(0));
        assert_eq!(index_of(2, 1, 4, 10), Some(9));
        assert_eq!(index_of(3, 0, 4, 10), None, "десятого файла нет");
        assert_eq!(index_of(0, 0, 4, 0), None, "пустой каталог");
    }

    #[test]
    fn vertical_step_moves_by_a_whole_grid_row() {
        // 10 файлов, 4 колонки: курсор 1 → вниз это 5, вверх — снова 1.
        assert_eq!(step(1, 0, 1, 4, 10), 5);
        assert_eq!(step(5, 0, -1, 4, 10), 1);
        // 1 → вправо 2, влево 0; за края не выходит.
        assert_eq!(step(1, 1, 0, 4, 10), 2);
        assert_eq!(step(0, -1, 0, 4, 10), 0);
        assert_eq!(step(9, 1, 0, 4, 10), 9, "правее последнего — он же");
    }

    #[test]
    fn last_partial_row_keeps_the_column_or_lands_on_the_last_file() {
        // 10 файлов, 4 колонки: последняя строка — 8 и 9 (колонки 0 и 1).
        assert_eq!(step(4, 0, 1, 4, 10), 8, "колонка 0 есть и в последней строке");
        assert_eq!(step(6, 0, 1, 4, 10), 9, "колонки 2 нет — встаём на 9");
        // 6 файлов, 4 колонки: вторая строка — 4 и 5, колонки 2 в ней нет.
        assert_eq!(step(2, 0, 1, 4, 6), 5, "вниз из первой строки в короткую");
        // А если она есть — встаём строго под собой.
        assert_eq!(step(2, 0, 1, 4, 10), 6);
        // Вверх из последней строки — по той же колонке.
        assert_eq!(step(9, 0, -1, 4, 10), 5);
        assert_eq!(step(8, 0, -1, 4, 10), 4);
    }

    #[test]
    fn one_column_grid_is_a_list() {
        assert_eq!(step(3, 0, 1, 1, 10), 4);
        assert_eq!(step(3, 0, -1, 1, 10), 2);
        assert_eq!(step(3, 1, 0, 1, 10), 4, "вправо в сетке из одной колонки — тот же список");
    }

    #[test]
    fn empty_list_has_no_step() {
        assert_eq!(step(0, 0, 1, 4, 0), 0);
        assert_eq!(step(5, 1, 1, 4, 0), 0);
    }

    #[test]
    fn click_finds_the_cell_under_the_pointer() {
        // Ячейка 100×120, 4 колонки, прокрутки нет.
        assert_eq!(cell_at(0.0, 0.0, 100.0, 120.0, 4, 0, 3, 10), Some(0));
        assert_eq!(cell_at(250.0, 10.0, 100.0, 120.0, 4, 0, 3, 10), Some(2));
        assert_eq!(cell_at(10.0, 130.0, 100.0, 120.0, 4, 0, 3, 10), Some(4));
        // Правее сетки — не ячейка.
        assert_eq!(cell_at(450.0, 10.0, 100.0, 120.0, 4, 0, 3, 10), None);
        // Ниже окна — тоже.
        assert_eq!(cell_at(10.0, 400.0, 100.0, 120.0, 4, 0, 3, 10), None);
        // Пустая клетка последней строки — `None`, а не последний файл.
        assert_eq!(cell_at(310.0, 250.0, 100.0, 120.0, 4, 0, 3, 10), None);
    }

    #[test]
    fn click_respects_scroll_by_whole_grid_rows() {
        // Прокручено на две строки сетки: первая видимая ячейка — 8.
        assert_eq!(cell_at(10.0, 10.0, 100.0, 120.0, 4, 8, 3, 20), Some(8));
        assert_eq!(cell_at(110.0, 10.0, 100.0, 120.0, 4, 8, 3, 20), Some(9));
    }
}

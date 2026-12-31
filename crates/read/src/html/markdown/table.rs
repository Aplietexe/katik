use super::inline;
use super::outline::{Kind, Outline};
use dom_query::NodeId;

const LONGEST_VALUE: usize = 1500;

struct Row {
    group: Option<NodeId>,
    header: bool,
    cells: Vec<Cell>,
}

struct Cell {
    node: usize,
    header: bool,
    columns: usize,
    rows: usize,
}

fn rows_and_captions(outline: &Outline, table: usize) -> impl Iterator<Item = usize> {
    outline.outermost(table, |kind| matches!(kind, Kind::Row { .. } | Kind::Caption))
}

fn rows(outline: &Outline, table: usize) -> impl Iterator<Item = Row> {
    rows_and_captions(outline, table).filter_map(|row| {
        let Kind::Row { group, header } = outline.nodes[row].kind else { return None };
        let cells = outline.outermost(row, |kind| matches!(kind, Kind::Cell { .. })).filter_map(|node| {
            let Kind::Cell { header, columns, rows } = outline.nodes[node].kind else { return None };
            Some(Cell { node, header, columns, rows })
        });
        Some(Row { group, header, cells: cells.collect() })
    })
}

pub fn is_data(outline: &Outline, node: usize) -> bool {
    if !matches!(outline.nodes[node].kind, Kind::Table { layout: false }) {
        return false;
    }
    let (mut filled_cells, mut most_side_by_side, mut unfit_cells, mut characters_in_long_cells) = (0, 0, 0, 0);
    for row in rows(outline, node) {
        let mut side_by_side = 0;
        for cell in row.cells {
            let characters = outline.characters(cell.node);
            side_by_side += usize::from(characters > 0);
            unfit_cells += usize::from(characters > LONGEST_VALUE || outline.overflows_a_cell(cell.node));
            characters_in_long_cells += if characters > LONGEST_VALUE { characters } else { 0 };
        }
        filled_cells += side_by_side;
        most_side_by_side = most_side_by_side.max(side_by_side);
    }
    most_side_by_side >= 2 && unfit_cells * 4 < filled_cells && characters_in_long_cells * 2 <= outline.characters(node)
}

pub fn titles_and_rows(outline: &Outline, table: usize) -> [Vec<String>; 2] {
    let rows: Vec<Row> = rows(outline, table).collect();
    let width = |row: &Row| row.cells.iter().map(|cell| cell.columns).sum();
    let widest = rows.iter().filter(|row| row.cells.len() > 1).map(width).max().unwrap_or(1);

    let mut cells: Vec<(usize, String)> = Vec::new();
    let mut grid: Vec<Vec<Option<usize>>> = vec![Vec::new(); rows.len()];
    let mut starts_text: Vec<bool> = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        let mut x = 0;
        for cell in &row.cells {
            while grid[y].get(x).is_some_and(Option::is_some) {
                x += 1;
            }
            let end = x + cell.columns.min(widest);
            // Merged cells don't reach into another group.
            let high = rows[y..].iter().take(cell.rows).take_while(|below| below.group == row.group).count();
            for line in &mut grid[y..y + high] {
                line.resize(line.len().max(end), None);
                for slot in &mut line[x..end] {
                    slot.get_or_insert(cells.len());
                }
            }
            let text = inline::cell(outline, cell.node);
            starts_text.resize(starts_text.len().max(end), false);
            starts_text[x] |= !text.is_empty();
            cells.push((cell.node, text));
            x = end;
        }
    }

    let columns_with_text: Vec<usize> = (0..starts_text.len()).filter(|x| starts_text[*x]).collect();
    let captions = rows_and_captions(outline, table)
        .filter(|node| matches!(outline.nodes[*node].kind, Kind::Caption))
        .map(|caption| inline::one_line(outline, caption, " "));
    let mut titles: Vec<String> = captions.filter(|caption| !caption.is_empty()).collect();
    let mut lines: Vec<String> = Vec::new();
    for (row, slots) in rows.iter().zip(&grid) {
        let slot = |x: &usize| slots.get(*x).copied().flatten();
        let text = |x: &usize| slot(x).map_or("", |cell| cells[cell].1.as_str());
        if columns_with_text.iter().all(|x| text(x).is_empty()) {
            continue;
        }
        let across_the_table = columns_with_text
            .first()
            .and_then(slot)
            .filter(|first| columns_with_text.len() > 1 && columns_with_text.iter().all(|x| slot(x) == Some(*first)));
        if let Some(cell) = across_the_table {
            let (node, text) = &cells[cell];
            if lines.is_empty() {
                titles.push(inline::one_line(outline, *node, " "));
            } else {
                lines.push(format!("| {text} |"));
            }
            continue;
        }
        let mut line = String::from("|");
        for x in &columns_with_text {
            let text = text(x);
            line.extend([if text.is_empty() { "" } else { " " }, text, " |"]);
        }
        if lines.is_empty() {
            let separator = format!("|{}", " --- |".repeat(columns_with_text.len()));
            if row.header || row.cells.iter().all(|cell| cell.header) {
                lines.extend([line, separator]);
                continue;
            }
            // Without a heading row, Markdown takes the lines for a paragraph.
            lines.extend([format!("|{}", " |".repeat(columns_with_text.len())), separator]);
        }
        lines.push(line);
    }
    [titles, lines]
}

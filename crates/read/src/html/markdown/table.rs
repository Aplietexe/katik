//! Pipe tables, with merged cells repeated wherever they reach.

use super::inline;
use super::outline::{Kind, Outline};

/// A longer cell holds an article rather than a value.
const LONGEST_VALUE: usize = 1500;

struct Row {
    node: usize,
    cells: Vec<usize>,
}

/// Tables inside a cell or the caption keep their own rows.
fn rows(outline: &Outline, table: usize) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut at = table + 1;
    while at < outline.nodes[table].end {
        match outline.nodes[at].kind {
            Kind::Row { .. } => rows.push(Row { node: at, cells: Vec::new() }),
            Kind::Cell { .. } => {
                if let Some(row) = rows.last_mut() {
                    row.cells.push(at);
                }
                at = outline.nodes[at].end;
                continue;
            }
            Kind::Caption => {
                at = outline.nodes[at].end;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    rows
}

/// Tells data from page layout: values side by side, few of them long or made of blocks.
pub fn is_data(outline: &Outline, node: usize) -> bool {
    if !matches!(outline.nodes[node].kind, Kind::Table { layout: false }) {
        return false;
    }
    let (mut filled, mut widest, mut unfit, mut long) = (0, 0, 0, 0);
    for row in rows(outline, node) {
        let mut width = 0;
        for cell in row.cells {
            let text = outline.text(cell);
            width += usize::from(text > 0);
            unfit += usize::from(text > LONGEST_VALUE || outline.is_heavy(cell));
            long += if text > LONGEST_VALUE { text } else { 0 };
        }
        filled += width;
        widest = widest.max(width);
    }
    widest >= 2 && unfit * 4 < filled && long * 2 <= outline.text(node)
}

/// The lines of a table with data. `repeats` is how much text merged cells may still repeat on this page.
pub fn lines(outline: &Outline, table: usize, repeats: &mut usize) -> Vec<String> {
    let rows = rows(outline, table);
    let group_ends = group_ends(outline, &rows);
    let widest = rows.iter().filter(|row| row.cells.len() > 1).map(|row| width(outline, row)).max().unwrap_or(1);

    let mut texts: Vec<String> = Vec::new();
    let mut grid: Vec<Vec<Option<usize>>> = vec![Vec::new(); rows.len()];
    // Columns where a cell with text starts. The others are padding.
    let mut used: Vec<bool> = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        let mut x = 0;
        for cell in &row.cells {
            while grid[y].get(x).is_some_and(Option::is_some) {
                x += 1;
            }
            let Kind::Cell { columns, rows: down, .. } = outline.nodes[*cell].kind else { continue };
            let text = inline::cell(outline, *cell);
            let most = group_ends[y] - y;
            let (mut wide, mut high) = (columns.clamp(1, widest), if down == 0 { most } else { down.min(most) });
            let cost = (wide * high - 1) * (text.len() + 3) + (high - 1) * x;
            match repeats.checked_sub(cost) {
                Some(left) => *repeats = left,
                None => (wide, high) = (1, 1),
            }
            for line in &mut grid[y..y + high] {
                line.resize(line.len().max(x + wide), None);
                for slot in &mut line[x..x + wide] {
                    slot.get_or_insert(texts.len());
                }
            }
            used.resize(used.len().max(x + wide), false);
            used[x] |= !text.is_empty();
            texts.push(text);
            x += wide;
        }
    }

    let columns: Vec<usize> = (0..used.len()).filter(|x| used[*x]).collect();
    let mut lines = Vec::new();
    let mut started = false;
    for (row, slots) in rows.iter().zip(&grid) {
        let slot = |x: &usize| slots.get(*x).copied().flatten();
        let text = |x: &usize| slot(x).map_or("", |text| texts[text].as_str());
        // A row that ends early has no empty cells after its last one.
        let own = &columns[..columns.partition_point(|x| *x < slots.len())];
        if own.iter().all(|x| text(x).is_empty()) {
            continue;
        }
        let first = columns.first().and_then(slot);
        if columns.len() > 1 && first.is_some() && columns.iter().all(|x| slot(x) == first) {
            // One cell across the whole table is a title or a remark, not a value in every column.
            let text = columns.first().map_or("", text);
            lines.push(if started { format!("| {text} |") } else { text.to_owned() });
            continue;
        }
        let mut line = String::from("|");
        for x in own {
            let text = text(x);
            line.extend([if text.is_empty() { "" } else { " " }, text, " |"]);
        }
        lines.push(line);
        if !started && is_header(outline, row) {
            lines.push(format!("|{}", " --- |".repeat(columns.len())));
        }
        started = true;
    }
    lines
}

fn width(outline: &Outline, row: &Row) -> usize {
    let columns = |cell: &usize| match outline.nodes[*cell].kind {
        Kind::Cell { columns, .. } => columns.max(1),
        _ => 1,
    };
    row.cells.iter().map(columns).sum()
}

/// For each row, the first row after its group.
fn group_ends(outline: &Outline, rows: &[Row]) -> Vec<usize> {
    let group = |row: &Row| match outline.nodes[row.node].kind {
        Kind::Row { group, .. } => group,
        _ => None,
    };
    let mut ends = vec![rows.len(); rows.len()];
    for y in (1..rows.len()).rev() {
        ends[y - 1] = if group(&rows[y - 1]) == group(&rows[y]) { ends[y] } else { y };
    }
    ends
}

fn is_header(outline: &Outline, row: &Row) -> bool {
    let header_cell = |cell: &usize| matches!(outline.nodes[*cell].kind, Kind::Cell { header: true, .. });
    matches!(outline.nodes[row.node].kind, Kind::Row { header: true, .. }) || row.cells.iter().all(header_cell)
}

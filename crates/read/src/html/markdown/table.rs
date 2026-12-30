//! Pipe tables, with merged cells repeated wherever they reach.

use super::inline;
use super::outline::{Kind, Outline};
use dom_query::NodeId;

/// A longer cell holds an article rather than a value.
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

/// Tables inside a cell or the caption keep their own.
fn rows_and_captions(outline: &Outline, table: usize) -> impl Iterator<Item = usize> {
    outline.find(table, |kind| matches!(kind, Kind::Row { .. } | Kind::Caption))
}

fn rows(outline: &Outline, table: usize) -> impl Iterator<Item = Row> {
    rows_and_captions(outline, table).filter_map(|row| {
        let Kind::Row { group, header } = outline.nodes[row].kind else { return None };
        let cells = outline.find(row, |kind| matches!(kind, Kind::Cell { .. })).filter_map(|node| {
            let Kind::Cell { header, columns, rows } = outline.nodes[node].kind else { return None };
            Some(Cell { node, header, columns, rows })
        });
        Some(Row { group, header, cells: cells.collect() })
    })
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
            let text = outline.text(cell.node);
            width += usize::from(text > 0);
            unfit += usize::from(text > LONGEST_VALUE || outline.is_heavy(cell.node));
            long += if text > LONGEST_VALUE { text } else { 0 };
        }
        filled += width;
        widest = widest.max(width);
    }
    widest >= 2 && unfit * 4 < filled && long * 2 <= outline.text(node)
}

/// The caption and the rows of a table with data.
pub fn lines(outline: &Outline, table: usize) -> Vec<String> {
    let rows: Vec<Row> = rows(outline, table).collect();
    let width = |row: &Row| row.cells.iter().map(|cell| cell.columns).sum();
    let widest = rows.iter().filter(|row| row.cells.len() > 1).map(width).max().unwrap_or(1);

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
            let end = x + cell.columns.min(widest);
            // Merged cells don't reach into another group.
            let high = rows[y..].iter().take(cell.rows).take_while(|below| below.group == row.group).count();
            for line in &mut grid[y..y + high] {
                line.resize(line.len().max(end), None);
                for slot in &mut line[x..end] {
                    slot.get_or_insert(texts.len());
                }
            }
            let text = inline::cell(outline, cell.node);
            used.resize(used.len().max(end), false);
            used[x] |= !text.is_empty();
            texts.push(text);
            x = end;
        }
    }

    let columns: Vec<usize> = (0..used.len()).filter(|x| used[*x]).collect();
    let captions = rows_and_captions(outline, table)
        .take_while(|node| matches!(outline.nodes[*node].kind, Kind::Caption))
        .map(|caption| inline::one_line(outline, caption, " "));
    let mut lines: Vec<String> = captions.filter(|caption| !caption.is_empty()).collect();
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
        if !started && (row.header || row.cells.iter().all(|cell| cell.header)) {
            lines.push(format!("|{}", " --- |".repeat(columns.len())));
        }
        started = true;
    }
    lines
}

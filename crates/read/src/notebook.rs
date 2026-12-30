//! Jupyter notebooks.

use katik_core::listing::{Listing, Remote};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::Value;

/// The cells as Markdown. Where a cell has outputs, a line of Katik's says how many. `None` if this isn't a notebook.
pub fn cells(text: &str) -> Option<Listing> {
    let notebook: Notebook = serde_json::from_str(text).ok()?;
    let language = ["/language_info/name", "/kernelspec/language"]
        .into_iter()
        .find_map(|path| notebook.metadata.pointer(path)?.as_str())
        .unwrap_or_default();
    let mut listing = Listing::default();
    for cell in notebook.cells {
        if listing.total() > 0 {
            listing.push_site(&Remote::new("\n"));
        }
        let source = match cell.source {
            Source::Whole(source) => source,
            Source::Lines(lines) => lines.concat(),
        };
        if cell.cell_type == "code" {
            let fence = fence(&source);
            listing.push_site(&Remote::new(&format!("{fence}{language}\n{}\n{fence}", source.trim_end())));
        } else {
            listing.push_site(&Remote::new(source.trim_end()));
        }
        match cell.outputs.len() {
            0 => {}
            1 => listing.push_katik("1 output, only in raw"),
            count => listing.push_katik(&format!("{count} outputs, only in raw")),
        }
    }
    Some(listing)
}

/// Longer than any run of backticks in the code.
fn fence(code: &str) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(3.max(longest + 1))
}

#[derive(Deserialize)]
struct Notebook {
    #[serde(rename = "nbformat")]
    _format: IgnoredAny,
    cells: Vec<Cell>,
    #[serde(default)]
    metadata: Value,
}

#[derive(Deserialize)]
struct Cell {
    cell_type: String,
    source: Source,
    #[serde(default)]
    outputs: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Source {
    Whole(String),
    Lines(Vec<String>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use katik_core::listing::Line::{Katik, Site};

    #[test]
    fn cells_keep_their_order_and_outputs_leave_a_count() {
        let notebook = r##"{
            "nbformat": 4, "nbformat_minor": 5, "metadata": {"language_info": {"name": "julia"}},
            "cells": [
                {"cell_type": "markdown", "metadata": {}, "source": ["# River\n", "Two stations."]},
                {"cell_type": "code", "source": "s = \"```\"\nprint(s)\n", "outputs": [{"text": "x"}, {}], "execution_count": 1},
                {"cell_type": "code", "source": [], "outputs": []},
                {"cell_type": "raw", "source": "1 output, only in raw"}
            ]
        }"##;
        let listing = cells(notebook).expect("a notebook");
        let lines: Vec<_> = (1..=listing.total()).filter_map(|number| listing.line(number)).collect();
        let expected = [
            Site("# River"),
            Site("Two stations."),
            Site(""),
            Site("````julia"),
            Site("s = \"```\""),
            Site("print(s)"),
            Site("````"),
            Katik("2 outputs, only in raw"),
            Site(""),
            Site("```julia"),
            Site(""),
            Site("```"),
            Site(""),
            Site("1 output, only in raw"),
        ];
        assert_eq!(lines, expected);
    }
}

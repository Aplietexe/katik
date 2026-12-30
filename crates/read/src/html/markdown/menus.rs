//! Finds the menus that can go to the end of the page.

use super::outline::{Kind, Outline, Region};

/// A list of links this long in the header of an article leads elsewhere, such as to its translations.
const LONG_LIST: usize = 10;

/// Marked blocks with hardly any running text and no data. The rest of the page must still hold something.
pub fn find(outline: &Outline) -> Vec<usize> {
    let mut menus = Vec::new();
    let (mut article_end, mut main_end, mut header_end, mut list_end) = (0, 0, 0, 0);
    let mut moved = 0;
    let mut at = 0;
    while at < outline.nodes.len() {
        let node = &outline.nodes[at];
        let movable = match node.region {
            None if at < header_end && at >= list_end && matches!(node.kind, Kind::List) => {
                list_end = node.end;
                is_long_menu(outline, at)
            }
            None => false,
            Some(Region::Article) => {
                article_end = article_end.max(node.end);
                false
            }
            Some(Region::Main) => {
                main_end = main_end.max(node.end);
                false
            }
            Some(Region::Navigation) => true,
            // Inside an article these hold its author, its date or a remark about the text next to them.
            Some(Region::Aside | Region::Footer) => at >= article_end,
            Some(Region::Header) => {
                header_end = header_end.max(node.end);
                at >= article_end.max(main_end) && !outline.has_title(at)
            }
        };
        let text = outline.text(at);
        if movable && text > 0 && outline.running(at) * 10 <= text && !outline.has_data(at) {
            menus.push(at);
            moved += text;
            at = node.end;
        } else {
            at += 1;
        }
    }
    if moved == outline.text(0) {
        menus.clear();
    }
    menus
}

fn is_long_menu(outline: &Outline, list: usize) -> bool {
    let (mut links, mut at) = (0, list + 1);
    while at < outline.nodes[list].end {
        match &outline.nodes[at].kind {
            Kind::Link(_) => {
                links += 1;
                at = outline.nodes[at].end;
                continue;
            }
            Kind::Text(text) if !text.trim().is_empty() => return false,
            _ => at += 1,
        }
    }
    links >= LONG_LIST
}

use super::outline::{Kind, Outline, Region};

const LONG_LIST: usize = 10;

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
                at >= article_end.max(main_end) && !outline.headings(at).any(|level| level == 1)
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
    let links: Vec<usize> = outline.find(list, |kind| matches!(kind, Kind::Link(_))).collect();
    links.len() >= LONG_LIST && links.iter().map(|link| outline.text(*link)).sum::<usize>() == outline.text(list)
}

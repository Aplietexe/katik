use super::outline::{Kind, Outline, Region};

const MIN_MENU_LINKS: usize = 10;

pub fn find(outline: &Outline) -> Vec<usize> {
    let mut menus = Vec::new();
    let (mut article_end, mut main_end, mut header_end, mut list_end) = (0, 0, 0, 0);
    let mut moved_characters = 0;
    let mut at = 0;
    while at < outline.nodes.len() {
        let node = &outline.nodes[at];
        let movable = match node.region {
            None if at < header_end && at >= list_end && matches!(node.kind, Kind::List) => {
                list_end = node.subtree_end;
                is_long_menu(outline, at)
            }
            None => false,
            Some(Region::Article) => {
                article_end = article_end.max(node.subtree_end);
                false
            }
            Some(Region::Main) => {
                main_end = main_end.max(node.subtree_end);
                false
            }
            Some(Region::Navigation) => true,
            // Inside an article these hold its author, its date or a remark about the text next to them.
            Some(Region::Aside | Region::Footer) => at >= article_end,
            Some(Region::Header) => {
                header_end = header_end.max(node.subtree_end);
                at >= article_end.max(main_end) && !outline.heading_levels(at).any(|level| level == 1)
            }
        };
        let characters = outline.characters(at);
        if movable
            && characters > 0
            && outline.running_characters(at) * 10 <= characters
            && !outline.has_table_or_code(at)
        {
            menus.push(at);
            moved_characters += characters;
            at = node.subtree_end;
        } else {
            at += 1;
        }
    }
    let nothing_else_is_left = moved_characters == outline.characters(0);
    if nothing_else_is_left {
        menus.clear();
    }
    menus
}

fn is_long_menu(outline: &Outline, list: usize) -> bool {
    let links: Vec<usize> = outline.outermost(list, |kind| matches!(kind, Kind::Link(_))).collect();
    links.len() >= MIN_MENU_LINKS
        && links.iter().map(|link| outline.characters(*link)).sum::<usize>() == outline.characters(list)
}

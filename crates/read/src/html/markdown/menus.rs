use super::outline::{Kind, Outline, Region};
use super::table;

const MIN_MENU_LINKS: usize = 10;
/// Django's documentation has `Language: en` and `Documentation version: 6.1` between its short links.
const FEW_CHARACTERS: usize = 40;

pub fn find(outline: &Outline) -> Vec<usize> {
    let mut menus = Vec::new();
    let mut menu_end = 0;
    let is_main_heading = |at: &usize| {
        let node = &outline.nodes[*at];
        if matches!(node.region, Some(Region::Navigation | Region::Dropdown)) {
            menu_end = menu_end.max(node.subtree_end);
        }
        *at >= menu_end && matches!(node.kind, Kind::Heading(1)) && outline.characters(*at) > 0
    };
    let main_headings: Vec<usize> = (0..outline.nodes.len()).filter(is_main_heading).collect();
    let holds_one = |node: usize| {
        let inside = node..outline.nodes[node].subtree_end;
        main_headings.iter().any(|heading| inside.contains(heading))
    };
    let content_start = main_headings.first().copied().unwrap_or_default();
    let (mut article_end, mut main_end, mut header_end) = (0, 0, 0);
    let mut at = 0;
    while at < outline.nodes.len() {
        let node = &outline.nodes[at];
        let in_head = at < header_end.max(content_start);
        let movable = match node.region {
            None => in_head && !holds_one(at) && is_menu(outline, at),
            // Further down, such a menu belongs to what's next to it.
            Some(Region::Dropdown) => in_head || outline.starts_before_running_text(at),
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
                at >= article_end.max(main_end) && !holds_one(at)
            }
        };
        let characters = outline.characters(at);
        if movable
            && characters > 0
            && outline.running_characters(at) * 10 <= characters
            && !outline.has_table_or_code(at)
        {
            menus.push(at);
            at = node.subtree_end;
        } else if table::is_data(outline, at) {
            // It's written with everything in its cells.
            at = node.subtree_end;
        } else {
            at += 1;
        }
    }
    menus
}

/// Is it a block of many links with few words between them?
fn is_menu(outline: &Outline, node: usize) -> bool {
    if !matches!(outline.nodes[node].kind, Kind::List | Kind::Block | Kind::Paragraph) {
        return false;
    }
    let links: Vec<usize> = outline
        .outermost(node, |kind| matches!(kind, Kind::Link(_) | Kind::LinkedBlocks(_) | Kind::LinkedPicture(_)))
        .collect();
    let linked: usize = links.iter().map(|link| outline.characters(*link)).sum();
    let between = outline.characters(node) - linked;
    links.len() >= MIN_MENU_LINKS && (between <= FEW_CHARACTERS || 4 * between <= linked)
}

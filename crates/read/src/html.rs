mod data;
mod facts;
mod late_parts;
mod markdown;

use dom_query::NodeRef;
use html5ever::{ParseOpts, parse_document, tendril::TendrilSink, tree_builder::TreeBuilderOpts};

pub use markdown::Markdown;

pub struct Html {
    document: dom_query::Document,
}

impl Html {
    /// Reads `noscript` as a browser with scripts does: its content isn't part of the page.
    pub fn parse(html: &str) -> Self {
        let tree_builder = TreeBuilderOpts { scripting_enabled: true, ..Default::default() };
        let options = ParseOpts { tree_builder, ..Default::default() };
        let document = parse_document(dom_query::Document::default(), options).one(html);
        late_parts::put_in_place(document.root());
        Self { document }
    }

    fn elements(&self, name: &str) -> impl Iterator<Item = NodeRef<'_>> {
        let tree = &self.document.tree;
        tree.descendant_ids_of_it(&tree.root().id)
            .map(|id| NodeRef::new(id, tree))
            .filter(move |node| node.has_name(name))
    }
}

/// Does an element's own style hold one of these declarations, written without spaces?
fn declares(style: &str, wanted: &[&str]) -> bool {
    let style: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    style.split(';').any(|declaration| wanted.iter().any(|wanted| declaration.starts_with(wanted)))
}

/// Do these classes hide an element on a wide screen? They are those of Bootstrap, Tailwind and GitHub, as in `hidden`,
/// `d-none` and `lg:hidden`. The one for the widest screen decides.
fn class_hides(class: &str) -> bool {
    const WIDTHS: [&str; 5] = ["", "sm", "md", "lg", "xl"];
    const STATES: [&str; 7] = ["active", "checked", "dark", "focus", "hover", "open", "print"];
    const SHOWN: [&str; 10] = [
        "block",
        "inline",
        "inline-block",
        "flex",
        "inline-flex",
        "grid",
        "table",
        "table-row",
        "table-cell",
        "contents",
    ];
    // As in `tablet:flex` and `min-[900px]:flex`, but not in `group-hover:flex`.
    let is_own_width = |name: &str| {
        name.starts_with("min-")
            || name.starts_with('@')
            || name.chars().all(char::is_alphanumeric) && !STATES.contains(&name)
    };
    let display = |name: &str| {
        let of_bootstrap = name.strip_prefix("d-");
        let (width, display) = match of_bootstrap {
            Some(display) => {
                display.split_once('-').filter(|(width, _)| WIDTHS.contains(width)).unwrap_or(("", display))
            }
            None => name.rsplit_once(':').unwrap_or(("", name)),
        };
        let display = ["tw-", "gl-"].iter().find_map(|prefix| display.strip_prefix(prefix)).unwrap_or(display);
        let hides = display == if of_bootstrap.is_some() { "none" } else { "hidden" };
        let known = WIDTHS.iter().position(|known| *known == width);
        let place = known.or_else(|| (!hides && is_own_width(width)).then_some(WIDTHS.len()))?;
        (hides || SHOWN.contains(&display)).then_some((place, hides))
    };
    class.split_whitespace().filter_map(display).max().is_some_and(|(_, hides)| hides)
}

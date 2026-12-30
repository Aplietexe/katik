use dom_query::{NodeData, NodeRef};
use std::collections::HashMap;

/// React sends what takes long at the end, in hidden blocks such as `S:1f`. A script moves each to the template `B:1f`,
/// where it replaces what stands there until the comment `/$`, or to the template `P:1f`.
pub fn put_in_place(root: NodeRef<'_>) {
    let mut places = Vec::new();
    let mut parts = HashMap::new();
    for node in root.descendants_it() {
        let Some(id) = node.attr("id") else { continue };
        match id.split_once(':') {
            Some((kind @ ("B" | "P"), number)) if node.has_name("template") => {
                places.push((node, kind == "B", number.to_owned()));
            }
            Some(("S", number)) if node.has_name("div") => {
                parts.insert(number.to_owned(), node);
            }
            _ => {}
        }
    }
    for (place, has_placeholder, number) in places {
        let Some(part) = parts.remove(&number) else { continue };
        if has_placeholder {
            remove_placeholder(place);
        }
        for child in part.children() {
            place.insert_before(&child);
        }
        part.remove_from_parent();
    }
}

fn remove_placeholder(place: NodeRef<'_>) {
    let mut open = 1;
    while let Some(next) = place.next_sibling() {
        open += next.query_or(0, |node| match &node.data {
            NodeData::Comment { contents } if &**contents == "/$" => -1,
            NodeData::Comment { contents } if contents.starts_with('$') => 1,
            _ => 0,
        });
        if open == 0 {
            break;
        }
        next.remove_from_parent();
    }
}

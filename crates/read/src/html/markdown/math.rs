//! Formulas, as TeX if the page carries it.

use super::reader::Step;
use super::values;
use dom_query::{Element, NodeRef};

/// Reads a MathML formula. Without TeX, its parts stay in order with signs that say how they relate.
pub fn read<'a>(math: NodeRef<'a>, element: &Element, steps: &mut Vec<Step<'a>>) {
    let display = element.attr("display").is_some_and(|display| &*display == "block");
    let semantics = math.children_it(false).filter(|child| child.has_name("semantics"));
    let noted = semantics.flat_map(|semantics| semantics.children_it(false)).find(|node| {
        node.has_name("annotation")
            && node.attr("encoding").is_some_and(|encoding| encoding.to_ascii_lowercase().contains("tex"))
    });
    let tex = noted
        .map(|note| note.text().to_string())
        .or_else(|| element.attr("alttext").map(|text| text.to_string()))
        .or_else(|| wiki_source(element));
    match tex.filter(|tex| !tex.trim().is_empty()) {
        Some(tex) => steps.push(Step::Say(in_dollars(&tex, display).into())),
        None => steps.extend(math.children_it(true).map(Step::Visit)),
    }
}

/// The TeX that Wikipedia keeps for its editor.
fn wiki_source(math: &Element) -> Option<String> {
    let data: serde_json::Value = serde_json::from_str(&math.attr("data-mw")?).ok()?;
    data["body"]["extsrc"].as_str().map(str::to_owned)
}

/// `$x^2$`, or `$$x^2$$` for a formula on its own line.
pub fn in_dollars(tex: &str, display: bool) -> String {
    let tex = tex.replace("%\n", "");
    let tex = values::flat(&tex);
    let inner = tex.strip_prefix("{\\displaystyle ").and_then(|tex| tex.strip_suffix('}')).unwrap_or(&tex);
    let sign = if display { "$$" } else { "$" };
    format!("{sign}{}{sign}", inner.trim())
}

/// Puts the parts of a formula on the steps, last first, with a sign between them that says how they relate.
pub fn parts<'a>(name: &str, node: NodeRef<'a>, steps: &mut Vec<Step<'a>>) {
    let children: Vec<NodeRef<'a>> = node.children_it(false).filter(|child| child.is_element()).collect();
    let mut order: Vec<Step<'a>> = Vec::new();
    let say = |order: &mut Vec<Step<'a>>, text: &'static str| order.push(Step::Say(text.into()));
    let grouped = |order: &mut Vec<Step<'a>>, node: NodeRef<'a>| {
        if is_single(node) {
            order.push(Step::Visit(node));
        } else {
            order.extend([Step::Say("(".into()), Step::Visit(node), Step::Say(")".into())]);
        }
    };
    let signs: &[&'static str] = match name {
        "msup" | "mover" => &["", "^"],
        "msub" | "munder" => &["", "_"],
        "msubsup" | "munderover" => &["", "_", "^"],
        "mfrac" => &["", "/"],
        "msqrt" => {
            say(&mut order, "√(");
            order.extend(children.iter().copied().map(Step::Visit));
            say(&mut order, ")");
            &[]
        }
        "mroot" => {
            if let [radicand, index] = children[..] {
                grouped(&mut order, index);
                say(&mut order, "√");
                grouped(&mut order, radicand);
            }
            &[]
        }
        "mtr" | "mtd" => {
            order.extend(children.iter().copied().map(Step::Visit));
            let last = node.next_element_sibling().is_none();
            say(
                &mut order,
                if last {
                    ""
                } else if name == "mtr" {
                    "; "
                } else {
                    ", "
                },
            );
            &[]
        }
        _ => &[],
    };
    for (sign, child) in signs.iter().zip(&children) {
        if !sign.is_empty() {
            say(&mut order, sign);
        }
        if sign.is_empty() && name != "mfrac" {
            order.push(Step::Visit(*child));
        } else {
            grouped(&mut order, *child);
        }
    }
    order.reverse();
    steps.append(&mut order);
}

/// A name, number or sign, perhaps with groups around it.
fn is_single(mut node: NodeRef<'_>) -> bool {
    loop {
        match node.node_name().as_deref() {
            Some("mi" | "mn" | "mo" | "mtext") => return true,
            Some("mrow" | "mstyle" | "mpadded") => match node.first_element_child() {
                Some(child) if child.next_element_sibling().is_none() => node = child,
                _ => return false,
            },
            _ => return false,
        }
    }
}

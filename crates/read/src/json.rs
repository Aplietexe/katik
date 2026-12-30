//! JSON, indented.

use serde::de::IgnoredAny;

/// Lists of plain values fill lines of this width.
const WIDTH: usize = 100;
/// Deeper levels don't move further to the right.
const DEEPEST: usize = 20;

/// `None` if the text isn't JSON. Keeps the order of keys, repeated keys and the digits of numbers.
pub fn indent(text: &str) -> Option<String> {
    // Reading into `IgnoredAny` doesn't recurse, so depth can't overflow the stack.
    serde_json::from_str::<IgnoredAny>(text).ok()?;
    let text = unescape(text);
    let mut page = Page { text: String::with_capacity(text.len() + text.len() / 2), line: 0, depth: 0 };
    let mut tokens = Tokens(&text);
    while let Some(token) = tokens.next() {
        match token {
            "{" | "[" => {
                page.push(token);
                let mut ahead = Tokens(tokens.0);
                if let Some(close @ ("}" | "]")) = ahead.next() {
                    page.push(close);
                    tokens = ahead;
                } else if let Some(width) = tokens.plain_list() {
                    page.fill(&mut tokens, width);
                } else {
                    page.depth += 1;
                    page.new_line();
                }
            }
            "}" | "]" => {
                page.depth -= 1;
                page.new_line();
                page.push(token);
            }
            "," => {
                page.push(token);
                page.new_line();
            }
            ":" => page.push(": "),
            value => page.push(value),
        }
    }
    Some(page.text)
}

/// Writes `\u00e9` as é, so other languages can be read and searched. Characters that would end a string or a line, or
/// that nobody can see, stay escaped.
fn unescape(json: &str) -> String {
    let mut text = String::with_capacity(json.len());
    let mut rest = json;
    while let Some(start) = rest.find('\\') {
        text.push_str(&rest[..start]);
        rest = &rest[start..];
        let unit = |at: usize| u16::from_str_radix(rest.get(at..at + 6)?.strip_prefix("\\u")?, 16).ok();
        // Characters outside the basic plane take two escapes.
        let character = unit(0).and_then(|first| char::decode_utf16([first].into_iter().chain(unit(6))).next());
        match character {
            Some(Ok(c)) if !c.is_control() && !"\"\\\u{2028}\u{2029}".contains(c) => {
                text.push(c);
                rest = &rest[6 * c.len_utf16()..];
            }
            // The second character can be another backslash.
            _ => {
                text.push_str(&rest[..2]);
                rest = &rest[2..];
            }
        }
    }
    text + rest
}

/// The tokens of valid JSON, as written.
struct Tokens<'a>(&'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let rest = self.0.trim_ascii_start();
        let bytes = rest.as_bytes();
        let end = match bytes.first()? {
            b'{' | b'}' | b'[' | b']' | b',' | b':' => 1,
            b'"' => {
                let mut end = 1;
                while bytes[end] != b'"' {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                end + 1
            }
            _ => rest.find([',', ']', '}', ' ', '\t', '\r', '\n']).unwrap_or(rest.len()),
        };
        let (token, rest) = rest.split_at(end);
        self.0 = rest;
        Some(token)
    }
}

impl Tokens<'_> {
    /// Just after `[`: how wide the list is on one line, if it holds only plain values.
    fn plain_list(&self) -> Option<usize> {
        let mut width = 0;
        for token in Tokens(self.0) {
            match token {
                // The bracket, and a comma that may follow.
                "]" => return Some(width + 2),
                "[" | "{" | ":" => return None,
                "," => width += 2,
                value => width += value.len(),
            }
        }
        None
    }
}

struct Page {
    text: String,
    /// Where the last line starts.
    line: usize,
    depth: usize,
}

impl Page {
    fn push(&mut self, token: &str) {
        self.text.push_str(token);
    }

    fn new_line(&mut self) {
        self.text.push('\n');
        self.line = self.text.len();
        self.text.extend(std::iter::repeat_n("  ", self.depth.min(DEEPEST)));
    }

    fn room_for(&self, width: usize) -> bool {
        self.text.len() - self.line + width <= WIDTH
    }

    /// Writes the values up to and including `]`, on this line if there's room or else as many on each line as fit.
    fn fill(&mut self, tokens: &mut Tokens, width: usize) {
        let one_line = self.room_for(width);
        self.depth += 1;
        let mut first = true;
        for token in tokens {
            match token {
                "]" => break,
                "," => self.push(","),
                value if one_line || !first && self.room_for(value.len() + 2) => {
                    if !first {
                        self.push(" ");
                    }
                    self.push(value);
                }
                value => {
                    self.new_line();
                    self.push(value);
                }
            }
            first = false;
        }
        self.depth -= 1;
        if !one_line {
            self.new_line();
        }
        self.push("]");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Drops the space between tokens and keeps everything else.
    fn squeeze(json: &str) -> String {
        let (mut quoted, mut escaped) = (false, false);
        let keep = |c: &char| {
            let keep = quoted || !c.is_ascii_whitespace();
            quoted ^= *c == '"' && !escaped;
            escaped = quoted && *c == '\\' && !escaped;
            keep
        };
        json.chars().filter(keep).collect()
    }

    /// JSON as sites write it: any spacing, repeated keys, escapes and numbers no float can hold.
    fn json() -> impl Strategy<Value = String> {
        let string = r#""([a-c ,:\[\]{}é川]|\\["\\/bnt]|\\u00e9){0,12}""#;
        let space = "[ \n\t]{0,2}";
        let number = "-?(0|[1-9][0-9]{0,30})(\\.[0-9]{1,20})?([eE][+-]?[0-9]{1,4})?";
        let value = prop_oneof![string, number, Just("null".to_owned()), Just("true".to_owned())];
        value.prop_recursive(6, 80, 12, move |inner| {
            let item = (space, inner, space).prop_map(|(before, value, after)| before + &value + &after);
            let pair =
                (space, "\"[ab]\"", space, item.clone()).prop_map(|(a, key, b, value)| a + &key + &b + ":" + &value);
            prop_oneof![
                (space, prop::collection::vec(item, 0..12))
                    .prop_map(|(space, items)| format!("[{}]", if items.is_empty() { space } else { items.join(",") })),
                (space, prop::collection::vec(pair, 0..5)).prop_map(|(space, pairs)| format!(
                    "{{{}}}",
                    if pairs.is_empty() { space } else { pairs.join(",") }
                )),
            ]
        })
    }

    proptest! {
        #[test]
        fn only_the_space_between_tokens_and_the_escapes_change(json in json()) {
            let indented = indent(&json).expect("valid JSON");
            prop_assert_eq!(squeeze(&indented), squeeze(&json).replace("\\u00e9", "é"));
            prop_assert_eq!(indent(&indented), Some(indented.clone()));
            for line in indented.lines() {
                // Only a single value may take more room.
                let values = format!("[{}]", line.trim_end_matches(','));
                let values = serde_json::from_str::<Vec<IgnoredAny>>(&values).map_or(1, |values| values.len());
                prop_assert!(line.len() <= WIDTH || values == 1, "{}", line);
            }
        }
    }

    #[test]
    fn plain_lists_share_lines() {
        let numbers: Vec<_> = (100..160).map(|n| n.to_string()).collect();
        let json = format!(r#"{{"a":[1e400,0.10],"b":{{}},"a":[[1,2],[]],"c":[{}]}}"#, numbers.join(","));
        // Four spaces, then 19 numbers of 3 digits with 2 characters between them make 97 with the comma.
        let line = |from: usize, to: usize| format!("    {}", numbers[from..to].join(", "));
        let expected = format!(
            "{{\n  \"a\": [1e400, 0.10],\n  \"b\": {{}},\n  \"a\": [\n    [1, 2],\n    []\n  ],\n  \"c\": [\n{},\n{},\n{},\n{}\n  ]\n}}",
            line(0, 19),
            line(19, 38),
            line(38, 57),
            line(57, 60),
        );
        assert_eq!(indent(&json), Some(expected));
    }

    #[test]
    fn escapes_that_hide_text_are_written_out() {
        let json = r#"["caf\u00e9 \uD83D\ude00 \u003cb\u003e", "\\u00e9 \u0022 \u005c \u0000 \u2028 \ud83d"]"#;
        let expected = r#"["café 😀 <b>", "\\u00e9 \u0022 \u005c \u0000 \u2028 \ud83d"]"#;
        assert_eq!(indent(json).as_deref(), Some(expected));
    }

    #[test]
    fn depth_is_no_problem() {
        let deep = "[".repeat(200_000) + &"]".repeat(200_000);
        assert_eq!(indent(&deep).map(|text| squeeze(&text)), Some(deep));
    }

    #[test]
    fn other_text_is_not_json() {
        for text in ["", "{", "{\"a\": 1} {\"a\": 2}", "[1, 2,]", "{'a': 1}", "[NaN]", "callback([1])", "[01]"] {
            assert_eq!(indent(text), None, "{text}");
        }
    }
}

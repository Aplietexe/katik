//! Bytes to text.

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use std::borrow::Cow;

/// Uses a byte order mark, the declared character set, the one the document declares inside, or a guess, in that order.
/// A declaration that doesn't fit the bytes is passed over, and bytes that are UTF-8 are read as UTF-8 whatever the
/// site says.
pub fn decode(body: &[u8], content_type: Option<&str>, html: bool) -> String {
    if let Some((encoding, mark)) = Encoding::for_bom(body) {
        return encoding.decode_without_bom_handling(&body[mark..]).0.into_owned();
    }
    if let Some((text, 1..)) = read(UTF_8, body) {
        return text.into_owned();
    }
    let declared = content_type.and_then(|value| charset(value.as_bytes()));
    let inside = document_charset(body, html).filter(|encoding| *encoding != UTF_16LE && *encoding != UTF_16BE);
    if let Some((text, _)) = [declared, inside].into_iter().flatten().find_map(|encoding| read(encoding, body)) {
        return text.into_owned();
    }
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Allow);
    // The transfer may have stopped inside a character.
    detector.feed(body, false);
    detector.guess(None, Utf8Detection::Allow).decode_without_bom_handling(body).0.into_owned()
}

/// The text and how many characters in it are outside ASCII, if the encoding fits. Sites cut text in the middle of a
/// character, so a few errors are normal. In a wrong encoding most characters outside ASCII are errors.
fn read<'a>(encoding: &'static Encoding, body: &'a [u8]) -> Option<(Cow<'a, str>, usize)> {
    let (text, damaged) = encoding.decode_without_bom_handling(body);
    let errors = if damaged { text.matches(char::REPLACEMENT_CHARACTER).count() } else { 0 };
    let sound = text.chars().filter(|c| !c.is_ascii()).count() - errors;
    (errors * 4 <= sound).then_some((text, sound))
}

/// The encoding that `charset=` or `encoding=` names in a header or tag.
fn charset(declaration: &[u8]) -> Option<&'static Encoding> {
    let declaration = declaration.to_ascii_lowercase();
    let name = [&b"charset"[..], b"encoding"].into_iter().find_map(|word| {
        let after = declaration[find(&declaration, word)? + word.len()..].trim_ascii_start();
        Some(after.strip_prefix(b"=")?.trim_ascii_start())
    })?;
    let name = name.strip_prefix(b"\"").or(name.strip_prefix(b"'")).unwrap_or(name);
    let end = name.iter().position(|b| b" \t\r\n\"';,>/?".contains(b)).unwrap_or(name.len());
    Encoding::for_label_no_replacement(&name[..end])
}

/// What an XML declaration or, in HTML, a `<meta>` tag before `<body>` says.
fn document_charset(body: &[u8], html: bool) -> Option<&'static Encoding> {
    let start = body.trim_ascii_start();
    if start.starts_with(b"<?xml")
        && let Some(encoding) = charset(&start[..find(start, b"?>")?])
    {
        return Some(encoding);
    }
    if !html {
        return None;
    }
    let mut rest = body;
    loop {
        rest = &rest[find(rest, b"<")?..];
        let starts = |tag: &[u8]| rest.get(..tag.len()).is_some_and(|start| start.eq_ignore_ascii_case(tag));
        let end = if starts(b"<!--") {
            find(rest, b"-->")?
        } else if starts(b"<body") {
            return None;
        } else if starts(b"<meta") {
            let end = find(rest, b">")?;
            if let Some(encoding) = charset(&rest[..end]) {
                return Some(encoding);
            }
            end
        } else {
            1
        };
        rest = &rest[end..];
    }
}

pub(crate) fn find(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).position(|window| window == wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sentence about a river station in four languages, with the bytes each encoding gives it.
    const SAMPLES: [(&str, &[u8], &str); 4] = [
        ("shift_jis", b"\x90\xec\x82\xcc\x8a\xcf\x91\xaa\x8f\x8a\x82\xcd3\x8c\x8e\x82\xc9\x8aJ\x82\xa9\x82\xea\x82\xbd", "川の観測所は3月に開かれた"),
        ("gb2312", b"\xba\xd3\xc1\xf7\xb9\xdb\xb2\xe2\xd5\xbe\xd3\xda3\xd4\xc2\xbf\xaa\xb7\xc5", "河流观测站于3月开放"),
        ("windows-1251", b"\xd0\xe5\xf7\xed\xe0\xff \xf1\xf2\xe0\xed\xf6\xe8\xff \xee\xf2\xea\xf0\xfb\xeb\xe0\xf1\xfc \xe2 \xec\xe0\xf0\xf2\xe5", "Речная станция открылась в марте"),
        ("euc-kr", b"\xb0\xad \xb0\xfc\xc3\xf8\xbc\xd2\xb4\xc2 3\xbf\xf9\xbf\xa1 \xb9\xae\xc0\xbb \xbf\xad\xbe\xfa\xb4\xd9", "강 관측소는 3월에 문을 열었다"),
    ];

    #[test]
    fn every_way_of_naming_the_encoding_works() {
        for (name, bytes, text) in SAMPLES {
            assert_eq!(decode(bytes, Some(&format!("text/plain; Charset=\"{name}\"")), false), text);
            assert_eq!(decode(bytes, None, false), text, "guessing {name}");
            for tag in [
                format!("<!-- <meta charset=big5> --><META charset = '{name}'>"),
                format!("<meta http-equiv=Content-Type content=\"text/html; charset={name}\"><meta charset=big5>"),
                format!("<?xml version='1.0' encoding='{name}'?>"),
            ] {
                assert_eq!(decode(&[tag.as_bytes(), bytes].concat(), Some("text/html"), true), tag + text);
            }
        }
    }

    #[test]
    fn a_wrong_declaration_does_no_harm() {
        let text = "Crème brûlée à 5 €";
        for wrong in ["iso-8859-1", "gbk", "utf-16", "nonsense"] {
            assert_eq!(decode(text.as_bytes(), Some(&format!("text/html; charset={wrong}")), true), text, "{wrong}");
        }
        let xml = "<?xml version=\"1.0\" encoding=\"utf-16\"?><a>plain</a>";
        assert_eq!(decode(xml.as_bytes(), Some("text/xml"), false), xml);
        assert_eq!(decode(b"caf\xe9 cr\xe8me", Some("text/html; charset=utf-8"), true), "café crème");
    }

    #[test]
    fn iso_8859_1_means_windows_1252() {
        assert_eq!(decode(b"\x93caf\xe9\x94 5 \x80", Some("text/html; charset=ISO-8859-1"), true), "“café” 5 €");
    }

    #[test]
    fn a_cut_or_damaged_character_spoils_only_itself() {
        let text = "Größe über Maß, schön für Äcker, Übung und Öl";
        let damaged = [text.as_bytes(), b"\xc3 und \xe2\x82"].concat();
        for content_type in [None, Some("text/html; charset=utf-8"), Some("text/html; charset=iso-8859-1")] {
            assert_eq!(decode(&damaged, content_type, true), format!("{text}\u{fffd} und \u{fffd}"));
        }
    }

    #[test]
    fn a_byte_order_mark_wins_and_is_dropped() {
        assert_eq!(decode(b"\xef\xbb\xbfa", Some("text/plain; charset=utf-16"), false), "a");
        assert_eq!(decode(b"\xfe\xff\x5d\xdd\0a", Some("text/plain; charset=utf-8"), false), "川a");
    }
}

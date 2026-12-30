//! What a response is.

use crate::{
    decode::{decode, find},
    notebook,
};
use serde::de::IgnoredAny;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Html,
    Json,
    Notebook,
    /// Text, code, Markdown, CSV, XML and YAML.
    Text,
    Pdf,
    /// PNG, JPEG, GIF or WebP.
    Image,
    /// Anything Katik only saves.
    Other,
}

/// What to call a file and which extension to save it with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    pub kind: Kind,
    /// Such as "ZIP archive". Katik's own words.
    pub name: &'static str,
    /// Without a dot.
    pub extension: String,
}

/// Formats that start with fixed bytes: where those are, the bytes, with `?` for any, the name and the extension.
/// The first match counts.
const SIGNATURES: &[(usize, &[u8], &str, &str)] = &[
    (30, b"mimetypeapplication/epub+zip", "EPUB book", "epub"),
    (30, b"mimetypeapplication/vnd.oasis.opendocument.text", "OpenDocument text", "odt"),
    (30, b"mimetypeapplication/vnd.oasis.opendocument.spreadsheet", "OpenDocument spreadsheet", "ods"),
    (30, b"mimetypeapplication/vnd.oasis.opendocument.presentation", "OpenDocument presentation", "odp"),
    (0, b"PK\x03\x04", "ZIP archive", "zip"),
    (0, b"PK\x05\x06", "ZIP archive", "zip"),
    (0, b"{\\rtf", "RTF document", "rtf"),
    (0, b"AT&TFORM", "DjVu document", "djvu"),
    (60, b"BOOKMOBI", "Kindle book", "mobi"),
    (0, b"\x1f\x8b", "gzip archive", "gz"),
    (0, b"BZh?1AY&SY", "bzip2 archive", "bz2"),
    (0, b"\xfd7zXZ\0", "XZ archive", "xz"),
    (0, b"\x28\xb5\x2f\xfd", "Zstandard archive", "zst"),
    (0, b"7z\xbc\xaf\x27\x1c", "7-Zip archive", "7z"),
    (0, b"Rar!\x1a\x07", "RAR archive", "rar"),
    (257, b"ustar", "tar archive", "tar"),
    (0, b"MSCF\0", "Windows cabinet archive", "cab"),
    (0, b"!<arch>\ndebian-binary", "Debian package", "deb"),
    (0, b"\xed\xab\xee\xdb", "RPM package", "rpm"),
    (32769, b"CD001", "Disc image", "iso"),
    (0, b"\x7fELF", "Linux program", "elf"),
    (0, b"MZ?\0", "Windows program", "exe"),
    (0, b"\xcf\xfa\xed\xfe", "macOS program", "macho"),
    (0, b"\0asm", "WebAssembly module", "wasm"),
    (0, b"SQLite format 3\0", "SQLite database", "sqlite"),
    (0, b"PAR1", "Parquet table", "parquet"),
    (0, b"ID3?\0", "MP3 audio", "mp3"),
    (0, b"fLaC\0", "FLAC audio", "flac"),
    (0, b"OggS\0", "Ogg audio or video", "ogg"),
    (0, b"RIFF????WAVE", "WAV audio", "wav"),
    (0, b"MThd\0", "MIDI music", "mid"),
    (0, b"RIFF????AVI ", "AVI video", "avi"),
    (0, b"\x1a\x45\xdf\xa3", "WebM or Matroska video", "webm"),
    (0, b"FLV\x01", "Flash video", "flv"),
    (0, b"????ftypavif", "AVIF image", "avif"),
    (0, b"????ftyphei", "HEIC image", "heic"),
    (0, b"????ftypmif1", "HEIC image", "heic"),
    (0, b"????ftypM4A", "M4A audio", "m4a"),
    (0, b"????ftypqt", "QuickTime video", "mov"),
    (0, b"????ftyp", "MP4 video", "mp4"),
    (0, b"II*\0", "TIFF image", "tiff"),
    (0, b"MM\0*", "TIFF image", "tiff"),
    (0, b"BM????\0\0\0\0", "BMP image", "bmp"),
    (0, b"\0\0\x01\0", "Windows icon", "ico"),
    (0, b"8BPS\0", "Photoshop image", "psd"),
    (0, b"\xff\x0a", "JPEG XL image", "jxl"),
    (0, b"\0\0\0\x0cJXL ", "JPEG XL image", "jxl"),
    (0, b"\0\0\0\x0cjP  ", "JPEG 2000 image", "jp2"),
    (0, b"wOF2", "WOFF2 font", "woff2"),
    (0, b"wOFF", "WOFF font", "woff"),
    (0, b"OTTO\0", "OpenType font", "otf"),
    (0, b"\0\x01\0\0\0", "TrueType font", "ttf"),
    (0, b"ttcf\0", "TrueType font collection", "ttc"),
];

/// Office formats that are ZIP archives, by a file in their list of contents.
const ZIPPED: &[(&[u8], &str, &str)] = &[
    (b"word/document", "Word document", "docx"),
    (b"xl/workbook", "Excel spreadsheet", "xlsx"),
    (b"ppt/presentation", "PowerPoint presentation", "pptx"),
];

const OLDER_OFFICE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

/// Older Office formats, by the first stream listed in the file. Embedded files come later.
const STREAMS: &[(&str, &str, &str)] = &[
    ("PowerPoint Document", "PowerPoint presentation", "ppt"),
    ("WordDocument", "Word document", "doc"),
    ("Workbook", "Excel spreadsheet", "xls"),
    ("Book", "Excel spreadsheet", "xls"),
];

/// Declared types of text and the extension for each. Others use the address's own.
const TEXTS: &[(&str, &str)] = &[
    ("json", "json"),
    ("svg+xml", "svg"),
    ("xml", "xml"),
    ("csv", "csv"),
    ("markdown", "md"),
    ("css", "css"),
    ("javascript", "js"),
];

/// Judges by the content first, then the declared type, then the address.
pub fn identify(address: &Url, content_type: Option<&str>, body: &[u8]) -> Type {
    let declared = content_type.and_then(|value| value.split([';', ',']).next()).unwrap_or_default();
    let declared = declared.trim().to_ascii_lowercase();
    let extension = extension(address);
    let of = |kind, name, extension: &str| Type { kind, name, extension: extension.to_owned() };

    // Poppler accepts a PDF that starts late, for example after a warning from the server's own program.
    let says_pdf = declared.ends_with("/pdf") || extension == "pdf";
    let start = body.trim_ascii_start();
    if start.starts_with(b"%PDF-") || says_pdf && find(&body[..body.len().min(1024)], b"%PDF-").is_some() {
        return of(Kind::Pdf, "PDF document", "pdf");
    }
    match image::guess_format(body) {
        Ok(image::ImageFormat::Png) => return of(Kind::Image, "PNG image", "png"),
        Ok(image::ImageFormat::Jpeg) => return of(Kind::Image, "JPEG image", "jpg"),
        Ok(image::ImageFormat::Gif) => return of(Kind::Image, "GIF image", "gif"),
        Ok(image::ImageFormat::WebP) => return of(Kind::Image, "WebP image", "webp"),
        _ => {}
    }
    if let Some((name, extension)) = signature(body) {
        return of(Kind::Other, name, extension);
    }
    if is_binary(&decode(&body[..body.len().min(1 << 16)], content_type, true)) {
        let name = match declared.split('/').next() {
            Some("audio") => "Audio file",
            Some("video") => "Video file",
            Some("image") => "Image file",
            Some("font") => "Font",
            _ => "Binary file",
        };
        return of(Kind::Other, name, if extension.is_empty() { "bin" } else { &extension });
    }

    let text = decode(body, content_type, true);
    let start = text.trim_start();
    if start.starts_with(['{', '[']) && serde_json::from_str::<IgnoredAny>(&text).is_ok() {
        return match notebook::cells(&text) {
            Some(_) => of(Kind::Notebook, "Jupyter notebook", "ipynb"),
            None => of(Kind::Json, "JSON", "json"),
        };
    }
    let root = root(start);
    let html = match declared.as_str() {
        // Browsers show the source, and code hosts send it this way.
        "text/plain" => false,
        // Without tags, only the lines give a text its structure.
        "text/html" | "application/xhtml+xml" => {
            is_page(root) || !start.starts_with("<?xml") && (has_tags(start) || start.trim_end().lines().count() < 2)
        }
        "" | "application/octet-stream" | "binary/octet-stream" => {
            is_page(root) || matches!(extension.as_str(), "html" | "htm")
        }
        _ => is_page(root),
    };
    if html {
        return of(Kind::Html, "HTML page", "html");
    }
    let subtype = declared.split('/').next_back().unwrap_or_default();
    let known = TEXTS.iter().find(|(name, _)| subtype.ends_with(name)).map(|(_, extension)| *extension);
    let extension = match known {
        Some(known) => known,
        None if start.starts_with("<?xml") => "xml",
        None if extension.is_empty() => "txt",
        None => &extension,
    };
    match extension {
        "json" => of(Kind::Json, "JSON", extension),
        _ => of(Kind::Text, "Text", extension),
    }
}

/// The address's own, if it could be one.
fn extension(address: &Url) -> String {
    let file = address.path().rsplit('/').next().unwrap_or_default();
    let extension = file.rsplit_once('.').map(|(_, extension)| extension).unwrap_or_default();
    let plausible = extension.len() <= 10 && extension.bytes().all(|b| b.is_ascii_alphanumeric());
    if plausible { extension.to_ascii_lowercase() } else { String::new() }
}

/// The name and extension of a format with fixed bytes.
fn signature(body: &[u8]) -> Option<(&'static str, &'static str)> {
    if body.starts_with(OLDER_OFFICE) {
        // Each entry in the list takes 128 bytes and starts with the name in UTF-16.
        let lists = |entry: &[u8], name: &str| {
            let name = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes);
            entry.iter().copied().zip(name).all(|(byte, wanted)| byte == wanted)
        };
        return body.as_chunks::<128>().0.iter().find_map(|entry| {
            let (_, name, extension) = STREAMS.iter().find(|(name, ..)| lists(entry, name))?;
            Some((*name, *extension))
        });
    }
    let matches = |start: usize, pattern: &[u8]| {
        let bytes = body.get(start..start + pattern.len());
        bytes.is_some_and(|bytes| bytes.iter().zip(pattern).all(|(byte, wanted)| *wanted == b'?' || byte == wanted))
    };
    let (_, _, name, extension) = *SIGNATURES.iter().find(|(start, pattern, ..)| matches(*start, pattern))?;
    if extension == "zip" {
        let contents = zip_contents(body);
        if let Some((_, name, extension)) = ZIPPED.iter().find(|(file, ..)| find(contents, file).is_some()) {
            return Some((name, extension));
        }
    }
    Some((name, extension))
}

/// The list of files at the end of a ZIP archive, or all of it if the end is missing.
fn zip_contents(body: &[u8]) -> &[u8] {
    let end = body.windows(4).rposition(|window| window == b"PK\x05\x06");
    let start = end.and_then(|end| body.get(end + 16..end + 20)?.try_into().ok()).map(u32::from_le_bytes);
    start.and_then(|start| body.get(start as usize..)).unwrap_or(body)
}

/// Text has next to no control characters. In compressed data one byte in ten is one.
fn is_binary(sample: &str) -> bool {
    let odd = |c: &char| c.is_ascii_control() && !"\t\n\r\x0c\x1b".contains(*c);
    sample.chars().filter(odd).count() * 20 > sample.chars().count()
}

/// What follows the XML declaration and comments.
fn root(mut text: &str) -> &str {
    loop {
        text = text.trim_start();
        let end = if text.starts_with("<!--") {
            "-->"
        } else if text.starts_with("<?") {
            "?>"
        } else {
            return text;
        };
        match text.split_once(end) {
            Some((_, rest)) => text = rest,
            None => return text,
        }
    }
}

/// Whether a whole HTML page starts here. Markdown can start with other tags.
fn is_page(root: &str) -> bool {
    ["<!doctype html", "<html", "<head", "<body", "<title", "<meta", "<script"].iter().any(|tag| {
        let start = root.get(..tag.len()).is_some_and(|start| start.eq_ignore_ascii_case(tag));
        start && root[tag.len()..].starts_with(|c: char| c == '>' || c.is_ascii_whitespace())
    })
}

fn has_tags(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'<' && (pair[1].is_ascii_alphabetic() || b"!/".contains(&pair[1])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(address: &str, content_type: Option<&str>, body: &[u8], kind: Kind, extension: &str) {
        let address = Url::parse("https://example.org/").and_then(|base| base.join(address)).expect("an address");
        let found = identify(&address, content_type, body);
        assert_eq!((found.kind, found.extension.as_str()), (kind, extension), "{address} as {content_type:?}");
    }

    #[test]
    fn content_counts_more_than_the_declared_type() {
        let page = b"<!-- saved -->\n<!DOCTYPE HTML PUBLIC \"\">\n<title>Not found</title>";
        check("a.pdf", Some("application/pdf"), page, Kind::Html, "html");
        check("a", None, page, Kind::Html, "html");
        check("a", Some("application/octet-stream"), b"\n%PDF-1.7\n\xe2\xe3", Kind::Pdf, "pdf");
        check("a.pdf", Some("text/html"), b"<b>Warning</b>: line 3\n%PDF-1.4\n", Kind::Pdf, "pdf");
        check("api", Some("text/html; charset=utf-8"), b"{\"error\": \"<b>no</b>\"}", Kind::Json, "json");
        check("a.txt", Some("text/plain"), b"\xef\xbb\xbf[1, 2]", Kind::Json, "json");
        check("a.jpg", Some("image/jpeg"), b"\x89PNG\r\n\x1a\n\0\0", Kind::Image, "png");
        check("a.ts", Some("video/mp2t"), b"export const a = 1;\n", Kind::Text, "ts");
    }

    #[test]
    fn text_keeps_its_lines_and_source_stays_source() {
        check("index.html", Some("text/plain"), b"<!doctype html><p>Hi", Kind::Text, "html");
        check("README.md", Some("application/octet-stream"), b"<p align=center>Hi</p>\n\n# A", Kind::Text, "md");
        check("robots", Some("text/html"), b"User-agent: *\nDisallow: /\n", Kind::Text, "txt");
        check("a", Some("text/html"), b"<p>one\ntwo", Kind::Html, "html");
        check("log", Some("application/json"), b"{\"a\": 1}\n{\"a\": 2}\n", Kind::Json, "json");
        check("feed.php", Some("text/html"), b"<?xml version=\"1.0\"?>\n<rss version=\"2.0\"/>", Kind::Text, "xml");
        check("a.svg", Some("image/svg+xml"), b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", Kind::Text, "svg");
        check("a", Some("text/xml"), b"<?xml version=\"1.0\"?>\n<html xmlns=\"\">", Kind::Html, "html");
        check(
            "a.csv",
            None,
            "\u{feff}a,b\r\n1,2\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>().as_slice(),
            Kind::Text,
            "csv",
        );
    }

    #[test]
    fn notebooks_need_cells_and_a_format() {
        let notebook = br#"{"cells": [{"cell_type": "raw", "source": "a"}], "metadata": {}, "nbformat": 4}"#;
        check("a.ipynb", Some("text/plain"), notebook, Kind::Notebook, "ipynb");
        check("a", Some("application/json"), br#"{"cells": [1], "nbformat": 4}"#, Kind::Json, "json");
    }

    #[test]
    fn binary_files_get_a_name() {
        let zip = |file: &str| {
            let mut zip = b"PK\x03\x04a word/document.xml in a file inside".to_vec();
            let list = zip.len() as u32;
            zip.extend([b"PK\x01\x02", file.as_bytes(), b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0"].concat());
            zip.extend(list.to_le_bytes());
            zip
        };
        check("download", None, &zip("xl/workbook.xml"), Kind::Other, "xlsx");
        check("download", None, &zip("notes.txt"), Kind::Other, "zip");
        let mut older = [OLDER_OFFICE, &[0; 1016]].concat();
        for stream in ["WordDocument", "Workbook"] {
            older.extend(stream.encode_utf16().chain([0; 52]).flat_map(u16::to_le_bytes).take(128));
        }
        check("a.xls", None, &older, Kind::Other, "doc");
        let noise: Vec<u8> = (0..4096u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        check("a.dwg", Some("text/plain"), &noise, Kind::Other, "dwg");
        check("a", Some("audio/x-unknown"), &noise, Kind::Other, "bin");
        assert_eq!(identify(&Url::parse("https://e.org").expect("an address"), None, &noise).name, "Binary file");
    }
}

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
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    pub kind: Kind,
    /// Such as "ZIP archive". Katik's own words.
    pub name: &'static str,
    /// Without a dot.
    pub extension: String,
}

const ANY_BYTE: u8 = b'?';

struct Signature {
    offset: usize,
    pattern: &'static [u8],
    name: &'static str,
    extension: &'static str,
}

const SIGNATURES: &[Signature] = &[
    Signature { offset: 30, pattern: b"mimetypeapplication/epub+zip", name: "EPUB book", extension: "epub" },
    Signature {
        offset: 30,
        pattern: b"mimetypeapplication/vnd.oasis.opendocument.text",
        name: "OpenDocument text",
        extension: "odt",
    },
    Signature {
        offset: 30,
        pattern: b"mimetypeapplication/vnd.oasis.opendocument.spreadsheet",
        name: "OpenDocument spreadsheet",
        extension: "ods",
    },
    Signature {
        offset: 30,
        pattern: b"mimetypeapplication/vnd.oasis.opendocument.presentation",
        name: "OpenDocument presentation",
        extension: "odp",
    },
    Signature { offset: 0, pattern: b"PK\x03\x04", name: "ZIP archive", extension: "zip" },
    Signature { offset: 0, pattern: b"PK\x05\x06", name: "ZIP archive", extension: "zip" },
    Signature { offset: 0, pattern: b"{\\rtf", name: "RTF document", extension: "rtf" },
    Signature { offset: 0, pattern: b"AT&TFORM", name: "DjVu document", extension: "djvu" },
    Signature { offset: 60, pattern: b"BOOKMOBI", name: "Kindle book", extension: "mobi" },
    Signature { offset: 0, pattern: b"\x1f\x8b", name: "gzip archive", extension: "gz" },
    Signature { offset: 0, pattern: b"BZh?1AY&SY", name: "bzip2 archive", extension: "bz2" },
    Signature { offset: 0, pattern: b"\xfd7zXZ\0", name: "XZ archive", extension: "xz" },
    Signature { offset: 0, pattern: b"\x28\xb5\x2f\xfd", name: "Zstandard archive", extension: "zst" },
    Signature { offset: 0, pattern: b"7z\xbc\xaf\x27\x1c", name: "7-Zip archive", extension: "7z" },
    Signature { offset: 0, pattern: b"Rar!\x1a\x07", name: "RAR archive", extension: "rar" },
    Signature { offset: 257, pattern: b"ustar", name: "tar archive", extension: "tar" },
    Signature { offset: 0, pattern: b"MSCF\0", name: "Windows cabinet archive", extension: "cab" },
    Signature { offset: 0, pattern: b"!<arch>\ndebian-binary", name: "Debian package", extension: "deb" },
    Signature { offset: 0, pattern: b"\xed\xab\xee\xdb", name: "RPM package", extension: "rpm" },
    Signature { offset: 32769, pattern: b"CD001", name: "Disc image", extension: "iso" },
    Signature { offset: 0, pattern: b"\x7fELF", name: "Linux program", extension: "elf" },
    Signature { offset: 0, pattern: b"MZ?\0", name: "Windows program", extension: "exe" },
    Signature { offset: 0, pattern: b"\xcf\xfa\xed\xfe", name: "macOS program", extension: "macho" },
    Signature { offset: 0, pattern: b"\0asm", name: "WebAssembly module", extension: "wasm" },
    Signature { offset: 0, pattern: b"SQLite format 3\0", name: "SQLite database", extension: "sqlite" },
    Signature { offset: 0, pattern: b"PAR1", name: "Parquet table", extension: "parquet" },
    Signature { offset: 0, pattern: b"ID3?\0", name: "MP3 audio", extension: "mp3" },
    Signature { offset: 0, pattern: b"fLaC\0", name: "FLAC audio", extension: "flac" },
    Signature { offset: 0, pattern: b"OggS\0", name: "Ogg audio or video", extension: "ogg" },
    Signature { offset: 0, pattern: b"RIFF????WAVE", name: "WAV audio", extension: "wav" },
    Signature { offset: 0, pattern: b"MThd\0", name: "MIDI music", extension: "mid" },
    Signature { offset: 0, pattern: b"RIFF????AVI ", name: "AVI video", extension: "avi" },
    Signature { offset: 0, pattern: b"\x1a\x45\xdf\xa3", name: "WebM or Matroska video", extension: "webm" },
    Signature { offset: 0, pattern: b"FLV\x01", name: "Flash video", extension: "flv" },
    Signature { offset: 0, pattern: b"????ftypavif", name: "AVIF image", extension: "avif" },
    Signature { offset: 0, pattern: b"????ftyphei", name: "HEIC image", extension: "heic" },
    Signature { offset: 0, pattern: b"????ftypmif1", name: "HEIC image", extension: "heic" },
    Signature { offset: 0, pattern: b"????ftypM4A", name: "M4A audio", extension: "m4a" },
    Signature { offset: 0, pattern: b"????ftypqt", name: "QuickTime video", extension: "mov" },
    Signature { offset: 0, pattern: b"????ftyp", name: "MP4 video", extension: "mp4" },
    Signature { offset: 0, pattern: b"II*\0", name: "TIFF image", extension: "tiff" },
    Signature { offset: 0, pattern: b"MM\0*", name: "TIFF image", extension: "tiff" },
    Signature { offset: 0, pattern: b"BM????\0\0\0\0", name: "BMP image", extension: "bmp" },
    Signature { offset: 0, pattern: b"\0\0\x01\0", name: "Windows icon", extension: "ico" },
    Signature { offset: 0, pattern: b"8BPS\0", name: "Photoshop image", extension: "psd" },
    Signature { offset: 0, pattern: b"\xff\x0a", name: "JPEG XL image", extension: "jxl" },
    Signature { offset: 0, pattern: b"\0\0\0\x0cJXL ", name: "JPEG XL image", extension: "jxl" },
    Signature { offset: 0, pattern: b"\0\0\0\x0cjP  ", name: "JPEG 2000 image", extension: "jp2" },
    Signature { offset: 0, pattern: b"wOF2", name: "WOFF2 font", extension: "woff2" },
    Signature { offset: 0, pattern: b"wOFF", name: "WOFF font", extension: "woff" },
    Signature { offset: 0, pattern: b"OTTO\0", name: "OpenType font", extension: "otf" },
    Signature { offset: 0, pattern: b"\0\x01\0\0\0", name: "TrueType font", extension: "ttf" },
    Signature { offset: 0, pattern: b"ttcf\0", name: "TrueType font collection", extension: "ttc" },
];

struct ZippedOffice {
    listed_file: &'static [u8],
    name: &'static str,
    extension: &'static str,
}

const ZIPPED_OFFICE: &[ZippedOffice] = &[
    ZippedOffice { listed_file: b"word/document", name: "Word document", extension: "docx" },
    ZippedOffice { listed_file: b"xl/workbook", name: "Excel spreadsheet", extension: "xlsx" },
    ZippedOffice { listed_file: b"ppt/presentation", name: "PowerPoint presentation", extension: "pptx" },
];

const OLDER_OFFICE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

/// Older Office formats, by the first stream listed in the file. Embedded files come later.
const STREAMS: &[(&str, &str, &str)] = &[
    ("PowerPoint Document", "PowerPoint presentation", "ppt"),
    ("WordDocument", "Word document", "doc"),
    ("Workbook", "Excel spreadsheet", "xls"),
    ("Book", "Excel spreadsheet", "xls"),
];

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
    let root = after_prolog(start);
    let html = match declared.as_str() {
        // Browsers show the source, and code hosts send it this way.
        "text/plain" => false,
        "text/html" | "application/xhtml+xml" => {
            let is_text_structured_by_lines = || !has_tags(start) && start.trim_end().lines().count() >= 2;
            is_page(root) || !start.starts_with("<?xml") && !is_text_structured_by_lines()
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

fn extension(address: &Url) -> String {
    let file = address.path().rsplit('/').next().unwrap_or_default();
    // What sites write for language models is Markdown by convention.
    if matches!(file, "llms.txt" | "llms-full.txt") {
        return "md".to_owned();
    }
    let extension = file.rsplit_once('.').map(|(_, extension)| extension).unwrap_or_default();
    let plausible = extension.len() <= 10 && extension.bytes().all(|b| b.is_ascii_alphanumeric());
    if plausible { extension.to_ascii_lowercase() } else { String::new() }
}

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
    let matches = |signature: &&Signature| {
        let bytes = body.get(signature.offset..signature.offset + signature.pattern.len());
        let is_wanted = |(byte, wanted): (&u8, &u8)| *wanted == ANY_BYTE || byte == wanted;
        bytes.is_some_and(|bytes| bytes.iter().zip(signature.pattern).all(is_wanted))
    };
    let found = SIGNATURES.iter().find(matches)?;
    if found.extension == "zip" {
        let contents = zip_contents(body);
        if let Some(office) = ZIPPED_OFFICE.iter().find(|office| find(contents, office.listed_file).is_some()) {
            return Some((office.name, office.extension));
        }
    }
    Some((found.name, found.extension))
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

fn after_prolog(mut text: &str) -> &str {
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
        check("en/llms.txt", Some("text/plain"), b"# A", Kind::Text, "md");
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

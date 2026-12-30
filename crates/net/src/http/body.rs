//! Undoes the compression of a body with the decoders that libcurl-impersonate brings along.

use super::{MAX_BODY, NoResponse, Response};
use katik_core::judge::End;
use std::ffi::{c_int, c_void};

const GZIP: c_int = 1;
const ZLIB: c_int = 2;
const DEFLATE: c_int = 3;
const BROTLI: c_int = 4;
const ZSTD: c_int = 5;

const DONE: c_int = 1;
const NEEDS_MORE_INPUT: c_int = 2;
const NEEDS_MORE_OUTPUT: c_int = 3;

#[repr(C)]
struct Input {
    start: *const u8,
    size: usize,
    position: usize,
}

#[repr(C)]
struct Output {
    start: *mut u8,
    size: usize,
    position: usize,
}

unsafe extern "C" {
    safe fn curl_decompress_create(encoding: c_int) -> *mut c_void;
    fn curl_decompress_free(decoder: *mut c_void);
    fn curl_decompress_stream(decoder: *mut c_void, output: *mut Output, input: *mut Input) -> c_int;
}

/// Keeps everything that can be decompressed of a body that ended early.
pub fn decompress(mut response: Response) -> Result<Response, NoResponse> {
    let names = response.headers.0.iter().filter(|(name, _)| name == "content-encoding");
    let names: Vec<_> = names.flat_map(|(_, names)| names.split(',')).map(|name| name.trim().to_lowercase()).collect();
    // The one applied last is undone first.
    for name in names.iter().rev() {
        let encoding = match name.as_str() {
            "gzip" | "x-gzip" => GZIP,
            // Some servers leave out the wrapper that the standard asks for. It starts with an 8 in the lower half.
            "deflate" if response.body.first().is_some_and(|first| first & 15 != 8) => DEFLATE,
            "deflate" => ZLIB,
            "br" => BROTLI,
            "zstd" => ZSTD,
            // Browsers show the body as it is after a name they don't know, such as `utf-8`.
            _ => continue,
        };
        if response.body.is_empty() {
            continue;
        }
        let (plain, whole) = plain(encoding, &response.body).ok_or_else(NoResponse::too_long)?;
        response.body = plain;
        if !whole && response.end == End::Complete {
            response.end = End::Cut;
        }
    }
    if !names.is_empty() {
        // Both describe the body as it was sent.
        response.headers.0.retain(|(name, _)| name != "content-encoding" && name != "content-length");
    }
    Ok(response)
}

/// What the body holds and whether that's all of it. None if it's over the limit.
fn plain(encoding: c_int, body: &[u8]) -> Option<(Vec<u8>, bool)> {
    let mut plain = Vec::new();
    let mut whole = false;
    let mut input = Input { start: body.as_ptr(), size: body.len(), position: 0 };
    // Gzip and Zstandard allow several parts in a row. Anything else after the first part is padding.
    while input.position < input.size {
        let decoder = Decoder(curl_decompress_create(encoding));
        if decoder.0.is_null() {
            break;
        }
        let status = loop {
            plain.reserve(64 << 10);
            let room = plain.spare_capacity_mut();
            let mut output = Output { start: room.as_mut_ptr().cast(), size: room.len(), position: 0 };
            // SAFETY: the decoder is live. It reads only within `body` and writes only within the spare room.
            let status = unsafe { curl_decompress_stream(decoder.0, &raw mut output, &raw mut input) };
            // SAFETY: the decoder has written `position` bytes behind the old end, within the spare room.
            unsafe { plain.set_len(plain.len() + output.position) };
            if plain.len() > MAX_BODY {
                return None;
            }
            if status != NEEDS_MORE_OUTPUT {
                break status;
            }
        };
        if status != DONE {
            whole &= status != NEEDS_MORE_INPUT;
            break;
        }
        whole = true;
    }
    Some((plain, whole))
}

struct Decoder(*mut c_void);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the pointer is null, which is allowed, or came from `curl_decompress_create` and is freed once.
        unsafe { curl_decompress_free(self.0) }
    }
}

//! The part of libcurl's C API that Katik uses, behind safe types.

use super::header;
use crate::policy::is_public;
use katik_core::judge::Headers;
use socket2::{Domain, Protocol, SockAddr, SockAddrStorage, Socket, Type};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_void},
    io,
    net::IpAddr,
    os::fd::IntoRawFd,
    ptr, slice,
    sync::{Arc, LazyLock},
    time::Duration,
};

type Handle = *mut c_void;

/// Results of a transfer, from `curl.h`.
pub const OK: c_int = 0;
pub const COULDNT_CONNECT: c_int = 7;
pub const HTTP2: c_int = 16;
pub const TIMED_OUT: c_int = 28;
pub const TLS_CONNECT: c_int = 35;
pub const GOT_NOTHING: c_int = 52;
pub const SEND: c_int = 55;
pub const RECEIVE: c_int = 56;
pub const CERTIFICATE: c_int = 60;
pub const HTTP2_STREAM: c_int = 92;

/// Options, from `curl.h` and `multi.h`.
const WRITE_DATA: c_int = 10_001;
const URL: c_int = 10_002;
const PROXY: c_int = 10_004;
const COOKIE: c_int = 10_022;
const HTTP_HEADER: c_int = 10_023;
const HEADER_DATA: c_int = 10_029;
const CUSTOM_REQUEST: c_int = 10_036;
const NO_BODY: c_int = 44;
const HTTP_VERSION: c_int = 84;
const NO_SIGNAL: c_int = 99;
const TIMEOUT_MS: c_int = 155;
const OPEN_SOCKET_DATA: c_int = 10_164;
const COPY_POST_FIELDS: c_int = 10_165;
const RESOLVE: c_int = 10_203;
const PATH_AS_IS: c_int = 234;
const STREAM_WEIGHT: c_int = 239;
const AUTHORITIES: c_int = 40_309;
const PROTOCOLS: c_int = 10_318;
const HEADER_ORDER: c_int = 11_030;
const WRITE_FUNCTION: c_int = 20_011;
const HEADER_FUNCTION: c_int = 20_079;
const OPEN_SOCKET_FUNCTION: c_int = 20_163;
const POST_FIELD_SIZE: c_int = 30_120;
const MAX_HOST_CONNECTIONS: c_int = 7;

/// HTTP/2 where the TLS handshake settles on it. curl's plain "2" also offers it on addresses without TLS.
const HTTP2_OVER_TLS: c_long = 4;
const REQUEST_SIZE: c_int = 0x20_0000 + 12;
const OS_ERROR: c_int = 0x20_0000 + 25;
const COPY: c_uint = 1;
const GLOBAL_ALL: c_long = 3;
const DONE: c_int = 1;
const BAD_SOCKET: c_int = -1;

#[repr(C)]
struct Message {
    kind: c_int,
    easy: Handle,
    /// A union in C. Finished transfers use its `CURLcode`.
    result: c_int,
}

#[repr(C)]
struct Address {
    family: c_int,
    kind: c_int,
    protocol: c_int,
    length: c_uint,
    /// The start of an address that is `length` bytes long.
    address: [u8; 0],
}

#[repr(C)]
struct Blob {
    data: *const u8,
    length: usize,
    flags: c_uint,
}

unsafe extern "C" {
    safe fn curl_global_init(flags: c_long) -> c_int;
    safe fn curl_easy_init() -> Handle;
    fn curl_easy_cleanup(easy: Handle);
    fn curl_easy_impersonate(easy: Handle, target: *const c_char, default_headers: c_int) -> c_int;
    fn curl_easy_setopt(easy: Handle, option: c_int, ...) -> c_int;
    fn curl_easy_getinfo(easy: Handle, info: c_int, ...) -> c_int;
    fn curl_slist_append(list: *mut c_void, text: *const c_char) -> *mut c_void;
    fn curl_slist_free_all(list: *mut c_void);
    safe fn curl_multi_init() -> Handle;
    fn curl_multi_cleanup(multi: Handle) -> c_int;
    fn curl_multi_setopt(multi: Handle, option: c_int, ...) -> c_int;
    fn curl_multi_add_handle(multi: Handle, easy: Handle) -> c_int;
    fn curl_multi_remove_handle(multi: Handle, easy: Handle) -> c_int;
    fn curl_multi_perform(multi: Handle, running: *mut c_int) -> c_int;
    fn curl_multi_poll(multi: Handle, extra: *mut c_void, count: c_uint, timeout_ms: c_int, ready: *mut c_int)
    -> c_int;
    fn curl_multi_wakeup(multi: Handle) -> c_int;
    fn curl_multi_info_read(multi: Handle, left: *mut c_int) -> *mut Message;
}

/// What a transfer sends.
pub struct Outgoing<'a> {
    pub profile: &'a CStr,
    pub url: &'a str,
    pub method: &'a str,
    /// In the order they go out. curl leaves out `Priority` without HTTP/2.
    pub headers: &'a [(String, String)],
    /// How much of the connection the response should get next to others, for HTTP/2.
    pub weight: u16,
    pub body: &'a [u8],
    /// The addresses of the host if it's a name, so that curl doesn't look it up.
    pub host: Option<(&'a str, u16, &'a [IpAddr])>,
    /// The certificates of the authorities to trust, one after the other in the PEM format.
    pub authorities: &'a [u8],
    pub time: Duration,
}

/// What a transfer has received.
#[derive(Default)]
pub struct Incoming {
    pub status: u16,
    pub headers: Headers,
    /// The final headers are complete.
    pub begun: bool,
    /// Only the end of the connection marks the end of the body.
    pub open_ended: bool,
    pub body: Vec<u8>,
    /// The body went over `MAX_BODY`.
    pub too_long: bool,
    /// An address that isn't public.
    pub refused: Option<IpAddr>,
}

/// One request. Owns everything that curl points to.
pub struct Transfer {
    easy: Handle,
    lists: Vec<List>,
    /// From `Box::into_raw`. The callbacks use it while the transfer runs.
    incoming: *mut Incoming,
}

// SAFETY: curl lets any thread use a handle as long as only one does at a time, and nothing else shares these pointers.
unsafe impl Send for Transfer {}

impl Transfer {
    pub fn new(outgoing: &Outgoing<'_>) -> Result<Self, String> {
        let easy = curl_easy_init();
        if easy.is_null() {
            return Err("Katik's HTTP client couldn't start a transfer.".into());
        }
        let mut transfer = Self { easy, lists: Vec::new(), incoming: Box::into_raw(Box::default()) };
        transfer.set_up(outgoing)?;
        Ok(transfer)
    }

    fn set_up(&mut self, outgoing: &Outgoing<'_>) -> Result<(), String> {
        // SAFETY: the handle is live and the name ends with a zero byte.
        // After an unknown name the request would go out with curl's own signature.
        check(unsafe { curl_easy_impersonate(self.easy, outgoing.profile.as_ptr(), 0) }, "the browser's profile")?;
        self.text(URL, &c_string(outgoing.url)?)?;
        self.text(PROTOCOLS, c"http,https")?;
        // Empty, so that curl ignores proxies named in the environment.
        self.text(PROXY, c"")?;
        self.authorities(outgoing.authorities)?;
        self.number(NO_SIGNAL, 1)?;
        self.number(PATH_AS_IS, 1)?;
        self.number(HTTP_VERSION, HTTP2_OVER_TLS)?;
        self.number(STREAM_WEIGHT, outgoing.weight.into())?;
        // Zero would mean no limit.
        self.number(TIMEOUT_MS, c_long::try_from(outgoing.time.as_millis()).unwrap_or(c_long::MAX).max(1))?;

        let mut headers = List::default();
        let mut order = String::from("Host");
        for (name, value) in outgoing.headers {
            order.extend([",", name]);
            if name.eq_ignore_ascii_case("cookie") {
                // As a header of our own, HTTP/2 would send all cookies in one field, unlike Chrome.
                self.text(COOKIE, &c_string(value)?)?;
            } else {
                headers.push(&if value.is_empty() { format!("{name};") } else { format!("{name}: {value}") })?;
            }
        }
        self.text(HEADER_ORDER, &c_string(&order)?)?;
        match outgoing.method {
            "GET" if outgoing.body.is_empty() => {}
            "HEAD" => self.number(NO_BODY, 1)?,
            method => {
                self.text(CUSTOM_REQUEST, &c_string(method)?)?;
                if !outgoing.body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH") {
                    self.body(outgoing.body)?;
                    // A name without a value stops curl from adding the header itself.
                    headers.push("Expect:")?;
                    if !outgoing.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
                        headers.push("Content-Type:")?;
                    }
                }
            }
        }
        self.list(HTTP_HEADER, headers)?;
        if let Some((name, port, addresses)) = outgoing.host {
            let addresses: Vec<_> = addresses.iter().map(IpAddr::to_string).collect();
            let mut resolve = List::default();
            // The plus sign lets the entry expire like one that curl looked up itself.
            resolve.push(&format!("+{name}:{port}:{}", addresses.join(",")))?;
            self.list(RESOLVE, resolve)?;
        }
        self.callbacks()
    }

    fn body(&self, body: &[u8]) -> Result<(), String> {
        let length = i64::try_from(body.len()).map_err(|_| "The body of a request is too large.")?;
        // SAFETY: the handle is live. curl wants the length as its 64-bit integer first and then copies that many bytes.
        check(unsafe { curl_easy_setopt(self.easy, POST_FIELD_SIZE, length) }, "the length of a body")?;
        // SAFETY: as above, and the pointer is valid for `length` bytes.
        check(unsafe { curl_easy_setopt(self.easy, COPY_POST_FIELDS, body.as_ptr()) }, "a body")
    }

    fn authorities(&self, authorities: &[u8]) -> Result<(), String> {
        let blob = Blob { data: authorities.as_ptr(), length: authorities.len(), flags: COPY };
        // SAFETY: the handle is live, the pointer is valid for `length` bytes and curl copies them.
        check(unsafe { curl_easy_setopt(self.easy, AUTHORITIES, &raw const blob) }, "the certificate authorities")
    }

    fn callbacks(&self) -> Result<(), String> {
        let write: extern "C" fn(*const u8, usize, usize, *mut Incoming) -> usize = write;
        let header: extern "C" fn(*const u8, usize, usize, *mut Incoming) -> usize = read_header;
        let open: extern "C" fn(*mut Incoming, c_int, *const Address) -> c_int = open_socket;
        // SAFETY: each function has the signature that curl documents for its option. `incoming` lives until the
        // handle is gone, and only curl uses it while the transfer runs.
        unsafe {
            check(curl_easy_setopt(self.easy, WRITE_FUNCTION, write), "a callback")?;
            check(curl_easy_setopt(self.easy, WRITE_DATA, self.incoming), "a callback")?;
            check(curl_easy_setopt(self.easy, HEADER_FUNCTION, header), "a callback")?;
            check(curl_easy_setopt(self.easy, HEADER_DATA, self.incoming), "a callback")?;
            check(curl_easy_setopt(self.easy, OPEN_SOCKET_FUNCTION, open), "a callback")?;
            check(curl_easy_setopt(self.easy, OPEN_SOCKET_DATA, self.incoming), "a callback")
        }
    }

    fn number(&self, option: c_int, value: c_long) -> Result<(), String> {
        // SAFETY: the handle is live and every option passed here takes a long.
        check(unsafe { curl_easy_setopt(self.easy, option, value) }, "a number")
    }

    fn text(&self, option: c_int, value: &CStr) -> Result<(), String> {
        // SAFETY: the handle is live, every option passed here takes a string, and curl copies it.
        check(unsafe { curl_easy_setopt(self.easy, option, value.as_ptr()) }, "a string")
    }

    fn list(&mut self, option: c_int, list: List) -> Result<(), String> {
        // SAFETY: the handle is live and every option passed here takes a list. The list outlives the handle, see `drop`.
        let result = unsafe { curl_easy_setopt(self.easy, option, list.0) };
        self.lists.push(list);
        check(result, "a list")
    }

    /// The request went out, so there was a connection.
    pub fn sent(&self) -> bool {
        self.info(REQUEST_SIZE) > 0
    }

    /// The other side broke the connection off, instead of closing it.
    pub fn reset(&self) -> bool {
        let error = i32::try_from(self.info(OS_ERROR)).map(io::Error::from_raw_os_error);
        error.is_ok_and(|error| error.kind() == io::ErrorKind::ConnectionReset)
    }

    fn info(&self, info: c_int) -> c_long {
        let mut value: c_long = 0;
        // SAFETY: the handle is live, and curl writes every value asked for here as a long. It stays zero on failure.
        unsafe { curl_easy_getinfo(self.easy, info, &raw mut value) };
        value
    }

    /// What arrived. The transfer has ended.
    pub fn take(self) -> Incoming {
        // SAFETY: the transfer is no longer part of a `Multi`, so no callback uses `incoming`.
        std::mem::take(unsafe { &mut *self.incoming })
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        // SAFETY: both pointers came from their constructors and are freed once. The handle goes first, because it points
        // to `incoming` and to the lists.
        unsafe {
            curl_easy_cleanup(self.easy);
            drop(Box::from_raw(self.incoming));
        }
    }
}

struct List(*mut c_void);

impl Default for List {
    fn default() -> Self {
        Self(ptr::null_mut())
    }
}

impl List {
    fn push(&mut self, text: &str) -> Result<(), String> {
        // SAFETY: the list is null or came from curl, and curl copies the string.
        let list = unsafe { curl_slist_append(self.0, c_string(text)?.as_ptr()) };
        if list.is_null() {
            return Err("Katik's HTTP client ran out of memory.".into());
        }
        self.0 = list;
        Ok(())
    }
}

impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: the list is null or came from curl, and nothing uses it any more.
        unsafe { curl_slist_free_all(self.0) }
    }
}

/// Runs transfers side by side on the thread that owns it. Each has a tag of the caller's.
pub struct Multi<T> {
    raw: Arc<Raw>,
    running: Vec<(Transfer, T)>,
}

/// Interrupts `Multi::wait` from any thread.
#[derive(Clone)]
pub struct Waker(Arc<Raw>);

struct Raw(Handle);

// SAFETY: other threads only reach the handle through `Waker`, and `curl_multi_wakeup` is made for that.
unsafe impl Send for Raw {}
// SAFETY: as above.
unsafe impl Sync for Raw {}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: this is the last owner, and `Multi` has removed its transfers.
        unsafe { curl_multi_cleanup(self.0) };
    }
}

impl Waker {
    pub fn wake(&self) {
        // SAFETY: the handle is live, and this function may be called from any thread.
        unsafe { curl_multi_wakeup(self.0.0) };
    }
}

impl<T> Multi<T> {
    pub fn new(connections_per_host: c_long) -> Result<(Self, Waker), String> {
        static READY: LazyLock<c_int> = LazyLock::new(|| curl_global_init(GLOBAL_ALL));
        let raw = if *READY == OK { curl_multi_init() } else { ptr::null_mut() };
        if raw.is_null() {
            return Err("Katik's HTTP client didn't start.".into());
        }
        let raw = Arc::new(Raw(raw));
        // SAFETY: the handle is live and the option takes a long.
        check(unsafe { curl_multi_setopt(raw.0, MAX_HOST_CONNECTIONS, connections_per_host) }, "a limit")?;
        Ok((Self { raw: raw.clone(), running: Vec::new() }, Waker(raw)))
    }

    /// Hands the tag back if curl can't take the transfer, for lack of memory.
    pub fn add(&mut self, transfer: Transfer, tag: T) -> Result<(), (String, T)> {
        // SAFETY: both handles are live, and `running` keeps the transfer until it is removed.
        match check(unsafe { curl_multi_add_handle(self.raw.0, transfer.easy) }, "a request") {
            Ok(()) => {
                self.running.push((transfer, tag));
                Ok(())
            }
            Err(problem) => Err((problem, tag)),
        }
    }

    /// Stops the transfers whose tag doesn't pass.
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        let mut at = 0;
        while let Some((_, tag)) = self.running.get(at) {
            if keep(tag) { at += 1 } else { drop(self.remove(at)) }
        }
    }

    /// Does what can be done without waiting. Returns the transfers that ended, with curl's result.
    pub fn work(&mut self) -> Result<Vec<(Transfer, T, c_int)>, String> {
        let (mut running, mut left) = (0, 0);
        // SAFETY: the handle is live and belongs to this thread.
        check(unsafe { curl_multi_perform(self.raw.0, &raw mut running) }, "to continue")?;
        let mut ended = Vec::new();
        loop {
            // SAFETY: as above. A message stays valid until the next call on this handle.
            let Some(message) = (unsafe { curl_multi_info_read(self.raw.0, &raw mut left).as_ref() }) else {
                return Ok(ended);
            };
            let (easy, result) = (message.easy, message.result);
            let at = self.running.iter().position(|(transfer, _)| transfer.easy == easy);
            if let Some(at) = at.filter(|_| message.kind == DONE) {
                let (transfer, tag) = self.remove(at);
                ended.push((transfer, tag, result));
            }
        }
    }

    /// Waits for something to do or for a `Waker`.
    pub fn wait(&self) -> Result<(), String> {
        // SAFETY: the handle is live and belongs to this thread. curl shortens the wait to its own next timer.
        check(unsafe { curl_multi_poll(self.raw.0, ptr::null_mut(), 0, c_int::MAX, ptr::null_mut()) }, "to wait")
    }

    fn remove(&mut self, at: usize) -> (Transfer, T) {
        let (transfer, tag) = self.running.swap_remove(at);
        // SAFETY: both handles are live and the transfer is part of this `Multi`.
        unsafe { curl_multi_remove_handle(self.raw.0, transfer.easy) };
        (transfer, tag)
    }
}

impl<T> Drop for Multi<T> {
    fn drop(&mut self) {
        self.retain(|_| false);
    }
}

fn check(code: c_int, what: &str) -> Result<(), String> {
    if code == OK { Ok(()) } else { Err(format!("Katik's HTTP client refused {what} (code {code}).")) }
}

fn c_string(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "A request can't contain a zero byte.".into())
}

/// # Safety
/// `data` must be valid for `length` bytes while the result is used, but may be null if there are none.
unsafe fn bytes<'a>(data: *const u8, length: usize) -> &'a [u8] {
    // SAFETY: the caller promises it.
    if length == 0 { &[] } else { unsafe { slice::from_raw_parts(data, length) } }
}

extern "C" fn write(data: *const u8, _: usize, length: usize, incoming: *mut Incoming) -> usize {
    // SAFETY: curl passes `length` readable bytes and the pointer that belongs to this transfer.
    let (data, incoming) = unsafe { (bytes(data, length), &mut *incoming) };
    if incoming.body.len() + length > super::MAX_BODY {
        incoming.too_long = true;
        return 0;
    }
    incoming.body.extend_from_slice(data);
    length
}

extern "C" fn read_header(data: *const u8, _: usize, length: usize, incoming: *mut Incoming) -> usize {
    // SAFETY: curl passes `length` readable bytes and the pointer that belongs to this transfer.
    let (line, incoming) = unsafe { (bytes(data, length).trim_ascii_end(), &mut *incoming) };
    // Headers that follow the body.
    if incoming.begun {
        return length;
    }
    if line.starts_with(b"HTTP/") {
        // An answer with a status below 200 announces another one.
        incoming.headers.0.clear();
        incoming.open_ended = line.starts_with(b"HTTP/1");
        let status = line.split(|byte| *byte == b' ').nth(1).and_then(|status| std::str::from_utf8(status).ok());
        incoming.status = status.and_then(|status| status.parse().ok()).unwrap_or(0);
    } else if line.is_empty() {
        incoming.begun = incoming.status >= 200;
        incoming.open_ended &= super::is_open_ended(&incoming.headers);
    } else if let Some(colon) = line.iter().position(|byte| *byte == b':') {
        incoming.headers.0.push(header(&line[..colon], line[colon + 1..].trim_ascii_start()));
    }
    length
}

/// curl calls this with the very address that it's about to connect to, wherever that came from.
extern "C" fn open_socket(incoming: *mut Incoming, _: c_int, address: *const Address) -> c_int {
    let mut storage = SockAddrStorage::zeroed();
    // SAFETY: curl passes the pointer that belongs to this transfer and an address with `length` readable bytes. No
    // more than the storage holds is copied, and any bytes make a valid storage.
    let (incoming, address, to) = unsafe {
        let start = (&raw const (*address).address).cast::<u8>();
        let length = (*address).length.min(storage.size_of());
        ptr::copy_nonoverlapping(start, (&raw mut storage).cast(), length as usize);
        (&mut *incoming, &*address, SockAddr::new(storage, length))
    };
    let Some(to) = to.as_socket() else { return BAD_SOCKET };
    if !is_public(to.ip()) {
        incoming.refused = Some(to.ip());
        return BAD_SOCKET;
    }
    let protocol = Some(Protocol::from(address.protocol));
    Socket::new(Domain::from(address.family), Type::from(address.kind), protocol)
        .map_or(BAD_SOCKET, IntoRawFd::into_raw_fd)
}

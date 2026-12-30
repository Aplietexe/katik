//! One browser process per page. A crash, a hang or a leak ends with its page.

use crate::http::MAX_BODY;
use std::{io, path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, BufReader, copy, sink},
    net::UnixStream,
    process::{ChildStdin, Command},
};
use tokio_tungstenite::{WebSocketStream, client_async_with_config, tungstenite::protocol::WebSocketConfig};

/// Kills the browser once standard input closes, which the system does for Katik however Katik ends. Closing standard
/// error leaves the browser as its only writer. If a page takes all memory, Linux ends its browser before any other
/// program.
const KEEPER: &str = r#"
({ echo 1000 >/proc/self/oom_score_adj; } 2>/dev/null; exec "$0" "$@") &
exec 2>&-
read -r _
kill -9 $!"#;

/// Every address is blocked, so a request that Katik doesn't answer goes nowhere.
const ARGUMENTS: [&str; 9] = [
    "serve",
    "--block-private-networks",
    "--block-cidrs",
    "0.0.0.0/0",
    "--block-cidrs",
    "::/0",
    // Some checks calculate in workers.
    "--load-resources",
    "worker",
    "--disable-metrics",
];

const MAX_BODY_IN_BASE64: usize = MAX_BODY.div_ceil(3) * 4;
const ROOM_FOR_HEADERS: usize = 16 << 20;
const MAX_MESSAGE: usize = MAX_BODY_IN_BASE64 + ROOM_FOR_HEADERS;

/// Starts a browser that runs until the first part of the result is dropped. `socket` is an absolute path without a
/// colon where no file exists yet.
pub async fn start(program: &Path, socket: &Path) -> io::Result<(ChildStdin, WebSocketStream<UnixStream>)> {
    let mut child = Command::new("/bin/sh")
        .args(["-c", KEEPER])
        .arg(program)
        .args(ARGUMENTS)
        .args(["--cdp-max-message-size", &MAX_MESSAGE.to_string(), "--unix-socket"])
        .arg(socket)
        .env_clear()
        .env("LIGHTPANDA_DISABLE_TELEMETRY", "true")
        // A signal to Katik's group must not end the keeper before the browser.
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(keeper), Some(messages)) = (child.stdin.take(), child.stderr.take()) else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    let mut messages = BufReader::new(messages);
    let mut line = String::new();
    while !line.contains("server running") {
        line.clear();
        if messages.read_line(&mut line).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    // The rest can hold addresses and page text.
    tokio::spawn(async move { copy(&mut messages, &mut sink()).await });
    let stream = UnixStream::connect(socket).await;
    std::fs::remove_file(socket)?;
    let config = WebSocketConfig::default().max_message_size(None).max_frame_size(None);
    let (stream, _) =
        client_async_with_config("ws://localhost/", stream?, Some(config)).await.map_err(io::Error::other)?;
    Ok((keeper, stream))
}

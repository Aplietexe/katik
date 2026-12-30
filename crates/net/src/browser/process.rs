//! One browser process per page. A crash, a hang or a leak ends with its page.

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
const ARGUMENTS: [&str; 12] = [
    "serve",
    "--block-private-networks",
    "--block-cidrs",
    "0.0.0.0/0",
    "--block-cidrs",
    "::/0",
    // Some checks calculate in workers.
    "--load-resources",
    "worker",
    // Enough for the longest body that Katik keeps, in base64.
    "--cdp-max-message-size",
    "400000000",
    "--disable-metrics",
    "--unix-socket",
];

/// The browser runs until this is dropped.
#[derive(Debug)]
pub struct Process {
    _keeper: ChildStdin,
}

impl Process {
    /// `socket` is an absolute path without a colon where no file exists yet.
    pub async fn start(program: &Path, socket: &Path) -> io::Result<(Self, WebSocketStream<UnixStream>)> {
        let mut child = Command::new("/bin/sh")
            .args(["-c", KEEPER])
            .arg(program)
            .args(ARGUMENTS)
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
        let process = Self { _keeper: keeper };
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
        Ok((process, stream))
    }
}

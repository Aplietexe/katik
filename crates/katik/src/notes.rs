//! What opened a URL or host before, shared by every session on this computer. Holds only keyed hashes of addresses.

use crate::paths;
use hmac::{Hmac, KeyInit, Mac};
use katik_core::route::{Identity, Method, USUAL};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use sha2::Sha256;
use std::{
    error::Error,
    fs, io,
    path::Path,
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;
use url::{Position, Url};

const DAY: i64 = 24 * 60 * 60;
const URL_LASTS: i64 = DAY;
const HOST_LASTS: i64 = 30 * DAY;
const SUSPECT_LASTS: i64 = 30 * DAY;

/// If the tables change, change the name of the file too. Sessions of an older version may still use theirs.
const FILE: &str = "notes.db";
const TABLES: &str = "
    PRAGMA journal_mode = WAL;
    CREATE TABLE methods (place BLOB PRIMARY KEY, katik INTEGER, browser INTEGER, until INTEGER) WITHOUT ROWID;
    CREATE TABLE suspects (url TEXT, why TEXT, until INTEGER, PRIMARY KEY (url, why)) WITHOUT ROWID;";

/// Losing them costs only speed, so a visit goes on without them if anything goes wrong.
#[derive(Debug)]
pub struct Notes {
    secret: [u8; 64],
    /// Never waits for a writer.
    reader: Mutex<Connection>,
    writer: Mutex<Connection>,
}

impl Notes {
    /// `directory` is `~/.local/share/katik`.
    pub fn open(directory: &Path) -> Result<Self, String> {
        let open = || -> Result<Self, Box<dyn Error>> {
            paths::make_private(directory)?;
            let secret = directory.join("notes.key");
            create_once(&secret, |new| {
                let mut random = [0; 64];
                getrandom::fill(&mut random).map_err(io::Error::other)?;
                Ok(fs::write(new, random)?)
            })?;
            let secret = fs::read(secret)?.try_into().map_err(|_| "notes.key is damaged")?;
            let database = directory.join(FILE);
            create_once(&database, |new| Ok(Connection::open(new)?.execute_batch(TABLES)?))?;
            let connect = || {
                let db = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                db.busy_timeout(Duration::from_secs(30))?;
                // Without syncing, only a power failure can lose or damage anything. Deleted URLs are overwritten.
                db.execute_batch("PRAGMA synchronous = OFF; PRAGMA secure_delete = ON;")?;
                Ok::<_, rusqlite::Error>(db)
            };
            let (reader, writer) = (connect()?, connect()?);
            reader.busy_timeout(Duration::ZERO)?;
            Ok(Self { secret, reader: Mutex::new(reader), writer: Mutex::new(writer) })
        };
        open().map_err(|e| format!("Katik can't use its notes in {}: {e}.", directory.display()))
    }

    /// The method for this URL, or else for its host.
    pub fn known(&self, url: &Url, now: SystemTime) -> Option<Method> {
        let db = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
        self.places(url).iter().find_map(|place| {
            let query = "SELECT katik, browser FROM methods WHERE place = ? AND until > ?";
            db.query_row(query, (place, seconds(now)), |row| {
                let identity = if row.get(0)? { Identity::Katik } else { Identity::Chrome };
                Ok(Method { identity, browser: row.get(1)? })
            })
            .ok()
        })
    }

    /// Remembers what opened a page. The usual method clears what was remembered. Can wait for other sessions, so call
    /// it where blocking is fine and after the answer has gone out.
    pub fn learn(&self, url: &Url, method: Method, now: SystemTime) {
        let places = self.places(url);
        self.write(now, |db| {
            for (place, lasts) in places.iter().zip([URL_LASTS, HOST_LASTS]) {
                if method == USUAL {
                    db.execute("DELETE FROM methods WHERE place = ?", [place])?;
                } else {
                    db.execute(
                        "REPLACE INTO methods VALUES (?, ?, ?, ?)",
                        (place, method.identity == Identity::Katik, method.browser, seconds(now) + lasts),
                    )?;
                }
            }
            Ok(())
        });
    }

    /// Keeps a URL for 30 days to investigate a possible mistake. Can wait, like `learn`.
    pub fn suspect(&self, url: &Url, why: &str, now: SystemTime) {
        self.write(now, |db| {
            // Repeating it doesn't extend the 30 days.
            let new = (url.as_str(), why, seconds(now) + SUSPECT_LASTS);
            db.execute("INSERT OR IGNORE INTO suspects VALUES (?, ?, ?)", new).map(drop)
        });
    }

    /// Deletes what has expired. Can wait, like `learn`.
    pub fn forget(&self, now: SystemTime) {
        self.write(now, |_| Ok(()));
    }

    fn write(&self, now: SystemTime, change: impl FnOnce(&Transaction) -> rusqlite::Result<()>) {
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let write = || {
            let db = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for table in ["methods", "suspects"] {
                db.execute(&format!("DELETE FROM {table} WHERE until <= ?"), [seconds(now)])?;
            }
            change(&db)?;
            db.commit()
        };
        if let Err(e) = write() {
            eprintln!("Katik couldn't write its notes: {e}.");
        }
    }

    /// Keyed hashes of the URL and of its host.
    fn places(&self, url: &Url) -> [[u8; 32]; 2] {
        [&url[..Position::AfterQuery], url.host_str().unwrap_or_default()].map(|text| {
            let hash = Hmac::<Sha256>::new(&self.secret.into()).chain_update(text);
            hash.finalize().into_bytes().into()
        })
    }
}

/// Puts a complete file in place unless another process was faster.
fn create_once(path: &Path, fill: impl FnOnce(&Path) -> Result<(), Box<dyn Error>>) -> Result<(), Box<dyn Error>> {
    if path.exists() {
        return Ok(());
    }
    let new = NamedTempFile::new_in(path.parent().unwrap_or(path))?;
    fill(new.path())?;
    match new.persist_noclobber(path) {
        Err(e) if e.error.kind() != io::ErrorKind::AlreadyExists => Err(e.error.into()),
        _ => Ok(()),
    }
}

fn seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs().try_into().unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KATIK: Method = Method { identity: Identity::Katik, browser: false };
    const SCRIPTS: Method = Method { identity: Identity::Chrome, browser: true };
    const HOUR: Duration = Duration::from_secs(60 * 60);

    #[test]
    fn sessions_share_what_worked_until_it_expires_or_the_usual_way_works() -> Result<(), Box<dyn Error>> {
        let home = tempfile::tempdir()?;
        let (one, other) = (Notes::open(home.path())?, Notes::open(home.path())?);
        let now = SystemTime::now();
        let page = Url::parse("https://example.org/a?b=1#part")?;
        let same_page = Url::parse("https://example.org/a?b=1")?;
        let sibling = Url::parse("https://example.org/c")?;

        one.learn(&page, SCRIPTS, now);
        one.learn(&sibling, KATIK, now);
        assert_eq!(other.known(&same_page, now), Some(SCRIPTS));
        assert_eq!(other.known(&Url::parse("https://example.org/new")?, now), Some(KATIK));
        assert_eq!(other.known(&Url::parse("https://www.example.org/a?b=1")?, now), None);

        // The URL's entry is gone after a day and the host's after 30.
        assert_eq!(other.known(&page, now + 23 * HOUR), Some(SCRIPTS));
        assert_eq!(other.known(&page, now + 25 * HOUR), Some(KATIK));
        assert_eq!(other.known(&page, now + 29 * 24 * HOUR), Some(KATIK));
        assert_eq!(other.known(&page, now + 31 * 24 * HOUR), None);

        // Working again starts the 30 days anew.
        one.learn(&sibling, KATIK, now + 20 * 24 * HOUR);
        assert_eq!(other.known(&page, now + 31 * 24 * HOUR), Some(KATIK));

        other.learn(&sibling, USUAL, now + 20 * 24 * HOUR);
        assert_eq!(one.known(&sibling, now + 20 * 24 * HOUR), None);
        Ok(())
    }
}

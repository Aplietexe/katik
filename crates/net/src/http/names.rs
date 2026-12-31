use std::{
    collections::HashMap,
    net::{IpAddr, ToSocketAddrs},
    sync::{Mutex, PoisonError},
    thread,
    time::Duration,
};
use tokio::{sync::oneshot, time::Instant};

/// As long as Chrome and curl remember an answer.
const FRESH: Duration = Duration::from_mins(1);

/// Remembers answers for a moment, because the system may take 100 ms each time.
#[derive(Debug, Default)]
pub struct Names(Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>);

impl Names {
    pub async fn addresses(&self, name: &str) -> Vec<IpAddr> {
        if let Some((_, addresses)) = self.known().get(name).filter(|(since, _)| since.elapsed() < FRESH) {
            return addresses.clone();
        }
        // A page can name a hundred hosts at once. Tokio would keep that many threads and later read pages on all of
        // them, each with memory of its own.
        let (answer, found) = oneshot::channel();
        let host = (name.to_owned(), 0);
        thread::spawn(move || answer.send(host.to_socket_addrs()));
        let Ok(Ok(found)) = found.await else { return Vec::new() };
        let addresses: Vec<_> = found.map(|address| address.ip()).collect();
        let mut known = self.known();
        known.retain(|_, (since, _)| since.elapsed() < FRESH);
        known.insert(name.to_owned(), (Instant::now(), addresses.clone()));
        addresses
    }

    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, Vec<IpAddr>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

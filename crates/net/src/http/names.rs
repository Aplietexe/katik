//! Looks up host names with the system's resolver.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use tokio::{net::lookup_host, time::Instant};

/// As long as Chrome and curl remember an answer.
const FRESH: Duration = Duration::from_mins(1);

/// Remembers answers for a moment, because the system may take 100 ms each time.
#[derive(Debug, Default)]
pub struct Names(Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>);

impl Names {
    /// Empty if the name has no address or can't be looked up.
    pub async fn addresses(&self, name: &str) -> Vec<IpAddr> {
        if let Some((_, addresses)) = self.known().get(name).filter(|(since, _)| since.elapsed() < FRESH) {
            return addresses.clone();
        }
        let Ok(found) = lookup_host((name, 0)).await else { return Vec::new() };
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

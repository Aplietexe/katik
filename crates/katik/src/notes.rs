use crate::{paths, setup::sha256};
use katik_core::route::{Identity, Method};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use url::Url;

const LAST: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const WORDS: [(&str, Method); 3] = [
    ("katik", Method { identity: Identity::Katik, browser: false }),
    ("chrome with scripts", Method { identity: Identity::Chrome, browser: true }),
    ("katik with scripts", Method { identity: Identity::Katik, browser: true }),
];

/// What opened each host where the usual way didn't work, for every session on this computer. A host has a file of its
/// own, named after a hash so that the folder doesn't tell where the user went. Losing one costs only time.
#[derive(Debug)]
pub struct Notes(PathBuf);

impl Notes {
    pub fn open(data: &Path) -> Self {
        let folder = data.join("hosts");
        if let Err(e) = paths::make_private(&folder) {
            eprintln!("katik: couldn't create {}: {e}.", folder.display());
        }
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if !is_fresh(&file.path()) {
                let _ = fs::remove_file(file.path());
            }
        }
        Self(folder)
    }

    pub fn known(&self, url: &Url) -> Option<Method> {
        let file = self.file(url);
        let word = fs::read_to_string(&file).ok().filter(|_| is_fresh(&file))?;
        WORDS.iter().find(|(known, _)| *known == word).map(|(_, method)| *method)
    }

    pub fn learn(&self, url: &Url, method: Method) {
        let file = self.file(url);
        let written = match WORDS.iter().find(|(_, known)| *known == method) {
            Some((word, _)) => fs::write(file, word),
            None => {
                fs::remove_file(file).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
            }
        };
        if let Err(e) = written {
            eprintln!("katik: couldn't write to {}: {e}.", self.0.display());
        }
    }

    fn file(&self, url: &Url) -> PathBuf {
        self.0.join(sha256(url.host_str().unwrap_or_default().as_bytes()))
    }
}

fn is_fresh(file: &Path) -> bool {
    let written = fs::metadata(file).and_then(|file| file.modified());
    written.is_ok_and(|written| written.elapsed().is_ok_and(|age| age < LAST))
}

#[cfg(test)]
mod tests {
    use super::*;
    use katik_core::route::USUAL;
    use std::{fs::File, time::SystemTime};

    #[test]
    fn sessions_share_what_worked_until_it_expires_or_the_usual_way_works() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let (one, other) = (Notes::open(data.path()), Notes::open(data.path()));
        let [page, sibling, stranger] =
            ["https://example.org/a?b=1", "https://example.org/c", "https://www.example.org/a?b=1"]
                .map(|url| Url::parse(url).expect("a URL"));
        for (_, method) in WORDS {
            one.learn(&page, method);
            assert_eq!([&page, &sibling, &stranger].map(|url| other.known(url)), [Some(method), Some(method), None]);
        }
        let file = File::options().write(true).open(one.file(&page))?;
        file.set_modified(SystemTime::now() - LAST)?;
        assert_eq!(other.known(&page), None);
        assert!(one.file(&page).exists());
        Notes::open(data.path());
        assert!(!one.file(&page).exists());

        other.learn(&page, WORDS[0].1);
        other.learn(&page, USUAL);
        other.learn(&page, USUAL);
        assert_eq!(one.known(&page), None);
        Ok(())
    }
}

//! References such as `s1-k7qm:r3` and `p4-k7qm:L211`.

use std::{fmt, num::NonZeroUsize, str::FromStr};

/// Tells one session's references from another's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Session([u8; 4]);

/// Letters and digits that are hard to confuse.
const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";

impl Session {
    pub fn new(random: u32) -> Self {
        Self([0, 5, 10, 15].map(|shift| ALPHABET[(random >> shift) as usize % ALPHABET.len()]))
    }

    fn parse(text: &str) -> Option<Self> {
        let bytes: [u8; 4] = text.as_bytes().try_into().ok()?;
        bytes.iter().all(|b| ALPHABET.contains(b)).then_some(Self(bytes))
    }
}

impl fmt::Display for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{}", char::from(*b)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Search,
    Page,
}

/// A saved copy. Numbers are never reused within a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CopyId {
    pub kind: Kind,
    pub number: u32,
}

/// The name of the copy's files, such as `p4`.
impl fmt::Display for CopyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            Kind::Search => 's',
            Kind::Page => 'p',
        };
        write!(f, "{kind}{}", self.number)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Start,
    Line(NonZeroUsize),
    /// Only in a search.
    Result(NonZeroUsize),
    /// Only in a page. The kind of document decides whether it has PDF pages.
    PdfPage(NonZeroUsize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reference {
    pub session: Session,
    pub copy: CopyId,
    pub place: Place,
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.copy, self.session)?;
        match self.place {
            Place::Start => Ok(()),
            Place::Line(n) => write!(f, ":L{n}"),
            Place::Result(n) => write!(f, ":r{n}"),
            Place::PdfPage(n) => write!(f, ":p{n}"),
        }
    }
}

impl FromStr for Reference {
    type Err = String;

    /// The error explains the mistake to the caller.
    fn from_str(text: &str) -> Result<Self, String> {
        let (name, place) = match text.split_once(':') {
            Some((name, place)) => (name, Some(place)),
            None => (text, None),
        };
        let (copy, session) = name
            .split_once('-')
            .and_then(|(copy, session)| {
                let kind = match copy.as_bytes().first()? {
                    b's' => Kind::Search,
                    b'p' => Kind::Page,
                    _ => return None,
                };
                let number = copy[1..].parse().ok()?;
                Some((CopyId { kind, number }, Session::parse(session)?))
            })
            .ok_or("This is neither an HTTP(S) URL nor a reference such as p4-k7qm:L211.")?;
        let place = match place {
            None => Place::Start,
            Some(place) => {
                let number = place.get(1..).and_then(|n| n.parse().ok());
                match (place.as_bytes().first(), number, copy.kind) {
                    (Some(b'L'), Some(n), _) => Place::Line(n),
                    (Some(b'r'), Some(n), Kind::Search) => Place::Result(n),
                    (Some(b'p'), Some(n), Kind::Page) => Place::PdfPage(n),
                    _ => {
                        return Err(match copy.kind {
                            Kind::Search => {
                                "After a search's reference, use :L and a line or :r and a result, counting from 1."
                            }
                            Kind::Page => {
                                "After a page's reference, use :L and a line or :p and a PDF page, counting from 1."
                            }
                        }
                        .into());
                    }
                }
            }
        };
        Ok(Self { session, copy, place })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_survive_a_round_trip() {
        for text in ["s1-k7qm", "s1-k7qm:L21", "s1-k7qm:r3", "p4-k7qm", "p4-k7qm:L211", "p6-k7qm:p12"] {
            assert_eq!(text.parse::<Reference>().map(|r| r.to_string()).as_deref(), Ok(text));
        }
        assert_eq!(Session::new(u32::MAX).to_string(), "9999");
    }

    #[test]
    fn mistakes_are_rejected() {
        for text in [
            "",
            "p4",
            "p-k7qm",
            "x4-k7qm",
            "p4-k7q",
            "p4-k7qmm",
            "p4-K7QM",
            "p4-k7qm:",
            "p4-k7qm:L0",
            "p4-k7qm:L",
            "p4-k7qm:211",
            "p4-k7qm:r3",
            "s1-k7qm:p2",
            "p4-k7qm:L-1",
            "p4-k7qm:L2:L3",
            "é4-k7qm",
            "p4-k7qm:é",
        ] {
            assert!(text.parse::<Reference>().is_err(), "{text}");
        }
    }
}

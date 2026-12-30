//! `web_open`.

use crate::{
    saved::{Original, Outcome, Saved, grouped},
    session::{Opened, Session, mistake},
    visit::denies,
};
use futures_util::future::join_all;
use katik_core::{
    args::{Format, Open, Source},
    listing::{Line, Listing, Remote},
    reference::Place,
    reply::Reply,
    verdict::{Failure, Reason},
};
use katik_read::{
    decode::decode,
    image::{self, Image},
    kind::Kind,
    pdf,
};
use std::{num::NonZeroUsize, path::PathBuf, sync::Arc};
use tokio::time::Instant;

/// How much text one reply holds, all its blocks together.
pub const ROOM: usize = 32 * 1024;

pub struct Answer {
    pub text: Reply,
    pub image: Option<Image>,
}

/// One answer per source, in their order.
pub async fn open(session: &Session, args: &Open, until: Instant) -> Vec<Answer> {
    let views = join_all(args.sources.iter().map(|source| prepare(session, source, args, until))).await;
    let needs: Vec<usize> = views
        .iter()
        .map(|view| match view {
            Ok(view) => view.need(args.max_lines),
            Err(reply) => reply.len(),
        })
        .collect();
    let answer = |(view, room): (Result<View, Reply>, usize)| match view {
        Ok(view) => Answer { text: view.write(args.max_lines, room), image: view.image },
        Err(text) => Answer { text, image: None },
    };
    views.into_iter().zip(share(&needs, ROOM)).map(answer).collect()
}

/// Splits `room` so that whoever needs less than an equal part gets it all, and the rest share what is left.
pub fn share(needs: &[usize], room: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..needs.len()).collect();
    order.sort_by_key(|at| needs[*at]);
    let mut shares = vec![0; needs.len()];
    let mut left = room;
    for (served, at) in order.iter().enumerate() {
        shares[*at] = needs[*at].min(left / (needs.len() - served));
        left -= shares[*at];
    }
    shares
}

/// What a source shows, before it's known how much of it fits.
struct View {
    saved: Arc<Saved>,
    reused: bool,
    /// Katik's words after the heading.
    words: Vec<String>,
    lines: Option<Lines>,
    image: Option<Image>,
    /// What this reply shows, on disk.
    file: PathBuf,
}

struct Lines {
    /// The original in place of the `auto` text.
    raw: Option<Listing>,
    from: usize,
}

async fn prepare(
    session: &Session,
    source: &Result<Source, String>,
    args: &Open,
    until: Instant,
) -> Result<View, Reply> {
    let source = source.as_ref().map_err(mistake)?;
    let Opened { saved, place, reused } = session.open(source, args.refresh, until).await?;
    let (words, file) = (Vec::new(), saved.file.clone());
    let view = View { saved: saved.clone(), reused, words, lines: None, image: None, file };
    match (args.format, &saved.original) {
        (Format::Auto, _) => view.auto(place).await,
        (_, None) => Err(mistake("A saved search opens only with format auto.")),
        (Format::Raw, Some(original)) => {
            if let Outcome::Failed(failed) = &saved.outcome
                && let Failure::Site { reason, .. } = &failed.failure
                && denies(*reason)
                && let Some(address) = &saved.address
            {
                session.suspect(address);
            }
            view.raw(original, place).await
        }
        (Format::Image, Some(original)) => view.drawn(original, session, place, until).await,
    }
}

impl View {
    async fn auto(mut self, place: Place) -> Result<Self, Reply> {
        let saved = self.saved.clone();
        self.words.clone_from(&saved.notes);
        let problem = match &saved.text {
            Ok(_) => return self.start(None, place),
            Err(problem) => problem,
        };
        let Some(original) = saved.original.as_ref().filter(|_| !matches!(saved.outcome, Outcome::Failed(_))) else {
            return Ok(self);
        };
        match original.kind.kind {
            Kind::Image => match shown_image(original).await {
                Ok(image) => {
                    let (from, to) = (image.original, image.shown);
                    let reduced =
                        if from == to { String::new() } else { format!(", shown at {} x {}", to.width, to.height) };
                    self.words.push(format!("{}, {} x {}{reduced}.", original.kind.name, from.width, from.height));
                    self.image = Some(image);
                }
                Err(problem) => self.words.extend([details(original), problem]),
            },
            Kind::Other => self.words.push(details(original)),
            _ => self.words.extend([details(original), problem.clone()]),
        }
        Ok(self)
    }

    async fn raw(mut self, original: &Original, place: Place) -> Result<Self, Reply> {
        self.file.clone_from(&original.file);
        let html = match original.kind.kind {
            Kind::Html => true,
            Kind::Json | Kind::Notebook | Kind::Text => false,
            Kind::Pdf | Kind::Image | Kind::Other => {
                self.words.push(details(original));
                return Ok(self);
            }
        };
        if original.cut {
            self.words.push("The connection ended early, so the text stops there.".into());
        }
        if original.scripts {
            self.words.push("Scripts changed this page after it loaded. auto shows the result.".into());
        }
        let (file, content_type) = (original.file.clone(), original.content_type.clone());
        let decoded = tokio::task::spawn_blocking(move || {
            let sent = std::fs::read(file)?;
            Ok(Listing::site(&Remote::new(&decode(&sent, content_type.as_deref(), html))))
        });
        match decoded.await.unwrap_or_else(|e| Err(std::io::Error::other(e))) {
            Ok(text) => self.start(Some(text), place),
            Err(e) => {
                self.words.push(format!("Katik couldn't read the saved file: {}.", e.kind()));
                Ok(self)
            }
        }
    }

    async fn drawn(
        mut self,
        original: &Original,
        session: &Session,
        place: Place,
        until: Instant,
    ) -> Result<Self, Reply> {
        let saved = self.saved.clone();
        if matches!(saved.outcome, Outcome::Failed(_)) {
            return Ok(self);
        }
        if original.kind.kind != Kind::Pdf {
            let copy = saved.at(Place::Start);
            return Err(mistake(format_args!(
                "Format image draws PDF pages, and {copy} isn't a PDF. Use format auto."
            )));
        }
        let text = saved.text.as_ref().ok();
        let page = match (place, text) {
            (Place::PdfPage(page), _) => page.get(),
            (Place::Line(line), Some(text)) => text.part_of(line.get()).ok_or_else(|| no_line(line, text))?,
            (Place::Line(_), None) | (Place::Start | Place::Result(_), _) => 1,
        };
        let count = text.and_then(|text| text.part_of(text.total()));
        if let Some(count) = count.filter(|count| page > *count) {
            return Err(mistake(format_args!("There is no page {page}. This PDF has {count}.")));
        }
        let ending = format!("p{page}.png");
        let drawing = async {
            // A page that was drawn before is still there.
            let (png, added) = match tokio::fs::read(saved.files.path(&ending)).await {
                Ok(png) => (png, 0),
                Err(_) => {
                    let png = pdf::draw(&original.file, page).await?;
                    let added = png.len() as u64;
                    (png, added)
                }
            };
            let saved = saved.clone();
            tokio::task::spawn_blocking(move || {
                if added > 0 {
                    let written = saved.files.write(&ending, &png);
                    written.map_err(|e| format!("Katik couldn't save the drawn page: {}.", e.kind()))?;
                }
                Ok((image::fit(&png)?, saved.files.path(&ending), added))
            })
            .await
            .unwrap_or_else(|_| Err("An unexpected error stopped Katik while it drew this page.".into()))
        };
        match tokio::time::timeout_at(until, drawing).await {
            Ok(Ok((image, file, added))) => {
                session.grow(saved.copy, added);
                self.words.push(match count {
                    Some(count) => format!("Page {page} of {count}."),
                    None => format!("Page {page}."),
                });
                (self.image, self.file) = (Some(image), file);
            }
            Ok(Err(problem)) => self.words.push(problem),
            Err(_) => self.words.push("Time ran out while Katik was drawing this page. Try again.".into()),
        }
        Ok(self)
    }

    /// Shows the `auto` text, or `raw` in its place, from `place` on.
    fn start(mut self, raw: Option<Listing>, place: Place) -> Result<Self, Reply> {
        let Some(text) = raw.as_ref().or(self.saved.text.as_ref().ok()) else { return Ok(self) };
        let total = text.total();
        let from = match place {
            Place::Start | Place::Result(_) => 1,
            Place::Line(line) if line.get() > total => return Err(no_line(line, text)),
            Place::Line(line) => line.get(),
            Place::PdfPage(page) => text.part_start(page.get()).ok_or_else(|| match text.part_of(total) {
                Some(count) => mistake(format_args!("There is no page {page}. This PDF has {count}.")),
                None => mistake("Only PDFs have pages. Name a line instead, such as :L21."),
            })?,
        };
        if total == 0 {
            self.words.push("There is no text.".into());
        } else {
            self.lines = Some(Lines { raw, from });
        }
        Ok(self)
    }

    fn text(&self) -> Option<(&Listing, usize)> {
        let lines = self.lines.as_ref()?;
        Some((lines.raw.as_ref().or(self.saved.text.as_ref().ok())?, lines.from))
    }

    /// How much room the reply needs to show everything it could.
    fn need(&self, most: usize) -> usize {
        self.write(most, ROOM).len() + AROUND
    }

    fn write(&self, most: usize, room: usize) -> Reply {
        let mut reply = Reply::default();
        self.saved.introduce(&mut reply, self.reused);
        for words in &self.words {
            reply.say(words);
        }
        let Some((text, from)) = self.text() else {
            self.saved.locate(&mut reply, &self.file);
            return reply;
        };
        // The lines come after everything else, so measure that first.
        let mut rest = Reply::default();
        self.saved.locate(&mut rest, &self.file);
        let fit = fit(text, from, most, room.saturating_sub(reply.len() + rest.len() + AROUND));
        let next = NonZeroUsize::new(fit.last + 1).filter(|next| next.get() <= text.total());
        let next = next.map(|next| {
            let keep =
                if self.lines.as_ref().is_some_and(|lines| lines.raw.is_some()) { " with format raw" } else { "" };
            format!(" Next {}{keep}", self.saved.at(Place::Line(next)))
        });
        let ended = next.is_none();
        reply.say(format_args!("Lines {from}-{} of {}.{}", fit.last, text.total(), next.unwrap_or_default()));
        self.saved.locate(&mut reply, &self.file);
        for number in from..=fit.last {
            let Some(line) = text.line(number) else { break };
            let room = if number == fit.last { fit.cut } else { None };
            let missing = reply.numbered(number, line, room.unwrap_or(usize::MAX));
            if missing > 0 {
                reply.say(format_args!("Line {number} has {missing} more characters in the saved file."));
            }
        }
        if ended && self.is_preview() {
            reply.say("The free preview ends here.");
        }
        reply
    }

    fn is_preview(&self) -> bool {
        let Outcome::Failed(failed) = &self.saved.outcome else { return false };
        let auto = self.lines.as_ref().is_some_and(|lines| lines.raw.is_none());
        auto && matches!(failed.failure, Failure::Site { reason: Reason::Payment, .. })
    }
}

fn no_line(line: NonZeroUsize, text: &Listing) -> Reply {
    mistake(format_args!("There is no line {line}. The text has {}.", text.total()))
}

/// Room for the range of lines and for what follows the last one.
const AROUND: usize = 200;

#[derive(Debug, PartialEq, Eq)]
struct Fit {
    last: usize,
    /// How many bytes of the last line to show, if it's too long.
    cut: Option<usize>,
}

/// Which lines fit in `room` bytes, starting with `from`. Always at least the start of one.
fn fit(text: &Listing, from: usize, most: usize, room: usize) -> Fit {
    let mut left = room;
    let end = from.saturating_add(most - 1).min(text.total());
    for number in from..=end {
        let (Some(Line::Site(line)) | Some(Line::Katik(line))) = text.line(number) else { break };
        // The number, the mark and the line break.
        let around = number.to_string().len() + 2;
        if around + line.len() <= left {
            left -= around + line.len();
            continue;
        }
        // A line that fits on the next page waits for it. One that never fits whole is cut, unless little room is left.
        let too_long = around + line.len() > room;
        if number == from || (too_long && left > room / 2) {
            return Fit { last: number, cut: Some(left.saturating_sub(around)) };
        }
        return Fit { last: number - 1, cut: None };
    }
    Fit { last: end, cut: None }
}

async fn shown_image(original: &Original) -> Result<Image, String> {
    let file = original.file.clone();
    let fitted = tokio::task::spawn_blocking(move || {
        let sent = std::fs::read(file).map_err(|e| format!("Katik couldn't read the saved file: {}.", e.kind()))?;
        image::fit(&sent)
    });
    fitted.await.unwrap_or_else(|_| Err("An unexpected error stopped Katik while it read this image.".into()))
}

fn details(original: &Original) -> String {
    format!("{}, {} bytes.", original.kind.name, grouped(original.bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn listing(lengths: &[usize]) -> Listing {
        let lines: Vec<String> = lengths.iter().map(|length| "x".repeat(*length)).collect();
        Listing::site(&Remote::new(&(lines.join("\n") + "\n")))
    }

    #[test]
    fn small_sources_get_all_they_need() {
        assert_eq!(share(&[100, 20, 900, 10], 330), [100, 20, 200, 10]);
        assert_eq!(share(&[500, 500, 20], 420), [200, 200, 20]);
        assert_eq!(share(&[5, 6], 100), [5, 6]);
        assert_eq!(share(&[], 100), [0; 0]);
    }

    #[test]
    fn long_lines_are_cut_only_when_they_can_never_fit() {
        // Each line takes its length, a digit, a mark and a line break.
        let text = listing(&[7, 7, 500, 7]);
        assert_eq!(fit(&text, 1, 9, 20), Fit { last: 2, cut: None });
        assert_eq!(fit(&text, 1, 1, 20), Fit { last: 1, cut: None });
        assert_eq!(fit(&text, 1, 9, 100), Fit { last: 3, cut: Some(77) });
        assert_eq!(fit(&text, 3, 9, 100), Fit { last: 3, cut: Some(97) });
        assert_eq!(fit(&text, 4, 9, 100), Fit { last: 4, cut: None });
        // Nearly all room is gone, so the long line starts the next reply.
        assert_eq!(fit(&text, 1, 9, 30), Fit { last: 2, cut: None });
        assert_eq!(fit(&listing(&[60, 60]), 1, 9, 100), Fit { last: 1, cut: None });
    }

    proptest! {
        #[test]
        fn paging_shows_every_line_within_the_room(
            lengths in prop::collection::vec(0..400usize, 1..60), most in 1..20usize, room in 100..600usize,
        ) {
            let text = listing(&lengths);
            let mut next = 1;
            while next <= text.total() {
                let Fit { last, cut } = fit(&text, next, most, room);
                prop_assert!(last >= next && last < next + most && last <= text.total());
                let shown: usize = (next..=last)
                    .map(|n| n.to_string().len() + 2 + if n == last { cut.unwrap_or(lengths[n - 1]) } else { lengths[n - 1] })
                    .sum();
                prop_assert!(shown <= room, "{shown} bytes for lines {next} to {last}");
                if cut.is_some() {
                    prop_assert!(lengths[last - 1] + last.to_string().len() + 2 > room, "line {last} fits in a reply");
                }
                next = last + 1;
            }
        }

        #[test]
        fn shares_fit_and_none_is_wasted(needs in prop::collection::vec(0..900usize, 1..5), room in 0..1000usize) {
            let shares = share(&needs, room);
            let given: usize = shares.iter().sum();
            prop_assert!(given <= room);
            let short: Vec<usize> = (0..needs.len()).filter(|at| shares[*at] < needs[*at]).collect();
            prop_assert!(short.is_empty() || given + needs.len() > room, "room is left while someone lacks it");
            // Nobody who lacks room got clearly less than another source.
            for at in short {
                prop_assert!(shares.iter().all(|other| *other <= shares[at] + 1));
            }
        }
    }
}

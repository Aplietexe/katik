use crate::{
    saved::{Original, Saved, with_thousands_separators},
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
use std::{
    fs,
    num::NonZeroUsize,
    panic::resume_unwind,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    task::{block_in_place, spawn_blocking},
    time::{Instant, timeout_at},
};

pub const REPLY_BYTES: usize = 32 * 1024;

pub struct Answer {
    pub text: Reply,
    pub image: Option<Image>,
}

pub async fn open(session: &Session, args: &Open, until: Instant) -> Vec<Answer> {
    let views = join_all(args.sources.iter().map(|source| prepare(session, source, args, until))).await;
    let texts = write_all(&views, |view, room| view.write(args.max_lines, room));
    let image = |view: Result<View, Reply>| view.ok().and_then(|view| view.image);
    views.into_iter().zip(texts).map(|(view, text)| Answer { text, image: image(view) }).collect()
}

/// Works on a copy until the call has to answer. What runs in `run_blocking` then goes on without anyone waiting for it.
pub async fn in_time<T>(
    saved: &Saved,
    reused: bool,
    until: Instant,
    work: impl Future<Output = T>,
) -> Result<T, Reply> {
    timeout_at(until, work).await.map_err(|_| {
        let mut reply = Reply::default();
        saved.introduce(&mut reply, reused);
        let copy = saved.at(Place::Start);
        reply.say(format_args!(
            "Time ran out while Katik was working on this source. Try {copy} again. The copy is saved, so that needs no \
             download."
        ));
        saved.locate(&mut reply, &saved.auto_file);
        reply
    })
}

pub async fn run_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    spawn_blocking(work).await.unwrap_or_else(|e| resume_unwind(e.into_panic()))
}

pub fn write_all<V>(views: &[Result<V, Reply>], write: impl Fn(&V, usize) -> Reply) -> Vec<Reply> {
    let whole = |view: &Result<V, Reply>| view.as_ref().map_or_else(Reply::clone, |view| write(view, REPLY_BYTES));
    let whole: Vec<Reply> = views.iter().map(whole).collect();
    let needs: Vec<usize> = whole.iter().map(Reply::len).collect();
    let fit = |((view, whole), room): ((&Result<V, Reply>, Reply), usize)| match view {
        Ok(view) if whole.len() > room => write(view, room),
        _ => whole,
    };
    views.iter().zip(whole).zip(fair_shares(&needs, REPLY_BYTES)).map(fit).collect()
}

fn fair_shares(needs: &[usize], room: usize) -> Vec<usize> {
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

struct View {
    saved: Arc<Saved>,
    reused: bool,
    words: Vec<String>,
    raw: Option<Listing>,
    first_line: Option<usize>,
    image: Option<Image>,
    shown_file: PathBuf,
}

async fn prepare(
    session: &Session,
    source: &Result<Source, String>,
    args: &Open,
    until: Instant,
) -> Result<View, Reply> {
    let source = source.as_ref().map_err(mistake)?;
    let opened = session.open(source, args.refresh, until).await?;
    let (saved, reused) = (opened.saved.clone(), opened.reused);
    in_time(&saved, reused, until, view(session, opened, args.format)).await?
}

async fn view(session: &Session, opened: Opened, format: Format) -> Result<View, Reply> {
    let Opened { saved, mut place, file_line, reused } = opened;
    let (mut words, shown_file) = (Vec::new(), saved.auto_file.clone());
    if let Some(line) = file_line {
        let is_rewritten = |original: &Original| matches!(original.kind.kind, Kind::Json | Kind::Notebook);
        let in_file = Place::Line(line);
        if format == Format::Auto && saved.original.as_ref().is_some_and(is_rewritten) {
            let location = saved.at(in_file);
            words.push(format!("The link names line {line} of the file. Open {location} with format raw to see it."));
        } else {
            place = in_file;
        }
    }
    let view = View { saved: saved.clone(), reused, words, raw: None, first_line: None, image: None, shown_file };
    Ok(match (format, &saved.original) {
        (Format::Auto, _) => view.auto(place).await,
        (_, None) => return Err(mistake("A saved search opens only with format auto.")),
        (Format::Raw, Some(original)) => {
            if let Some(Failure::Site { reason, .. }) = &saved.failure
                && denies(*reason)
            {
                session.visitor.keep_for_review(&original.final_url, "caller looked closer");
            }
            view.raw(original, place).await
        }
        (Format::Image, Some(_)) if saved.failure.is_some() => view,
        (Format::Image, Some(original)) => match original.kind.kind {
            Kind::Image => view.auto(place).await,
            Kind::Pdf => view.drawn(original, place).await,
            _ => {
                let copy = saved.at(Place::Start);
                return Err(mistake(format_args!(
                    "Format image draws PDF pages, and {copy} isn't a PDF. Use format auto."
                )));
            }
        },
    })
}

impl View {
    async fn auto(mut self, place: Place) -> Self {
        let saved = self.saved.clone();
        self.words.extend_from_slice(&saved.notes);
        let problem = match &saved.text {
            Ok(_) => return self.start(place),
            Err(problem) => problem,
        };
        let Some(original) = saved.original.as_ref().filter(|_| saved.failure.is_none()) else {
            return self;
        };
        match original.kind.kind {
            Kind::Image => match shrink(original.file.clone(), "read this image").await {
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
        self
    }

    async fn raw(mut self, original: &Original, place: Place) -> Self {
        self.shown_file.clone_from(&original.file);
        let html = match original.kind.kind {
            Kind::Html => true,
            Kind::Json | Kind::Notebook | Kind::Text => false,
            Kind::Pdf | Kind::Image | Kind::Other => {
                self.words.push(details(original));
                return self;
            }
        };
        if original.ended_early {
            self.words.push("The download didn't finish, so the text stops there.".into());
        }
        if original.ran_scripts {
            let result = if self.saved.failure.is_none() { " auto shows the result." } else { "" };
            self.words.push(format!("Scripts changed this page after it loaded.{result}"));
        }
        let (file, content_type) = (original.file.clone(), original.content_type.clone());
        let text = move || {
            let text = decode(&read(&file)?, content_type.as_deref(), html);
            Ok(Listing::site(&Remote::new(&text)))
        };
        match run_blocking(text).await {
            Ok(text) => {
                self.raw = Some(text);
                self.start(place)
            }
            Err(problem) => {
                self.words.push(problem);
                self
            }
        }
    }

    async fn drawn(mut self, original: &Original, place: Place) -> Self {
        let saved = self.saved.clone();
        let text = saved.text.as_ref().ok();
        let count = text.and_then(|text| text.part_of(text.total()));
        let drawing = async {
            let page = match (place, text) {
                (Place::PdfPage(page), _) => page.get(),
                (Place::Line(line), Some(text)) => text.part_of(line.get()).ok_or_else(|| no_line(line, text))?,
                (Place::Line(_), None) | (Place::Start | Place::Result(_), _) => 1,
            };
            if let Some(count) = count.filter(|count| page > *count) {
                return Err(no_page(page, count));
            }
            let ending = format!("p{page}.png");
            let file = saved.files.path(&ending);
            if !file.exists() {
                let png = pdf::draw(&original.file, page).await?;
                let written = block_in_place(|| saved.files.write(&ending, &png));
                written.map_err(|e| format!("Katik couldn't save the drawn page: {}.", e.kind()))?;
            }
            let image = shrink(file.clone(), "drew this page").await?;
            Ok((page, file, image))
        };
        match drawing.await {
            Ok((page, file, image)) => {
                self.words.push(match count {
                    Some(count) => format!("Page {page} of {count}."),
                    None => format!("Page {page}."),
                });
                (self.image, self.shown_file) = (Some(image), file);
            }
            Err(problem) => self.words.push(problem),
        }
        self
    }

    fn start(mut self, place: Place) -> Self {
        let Some(text) = self.text() else { return self };
        let total = text.total();
        let first_line = match place {
            _ if total == 0 => Err("There is no text.".into()),
            Place::Start | Place::Result(_) => Ok(1),
            Place::Line(line) if line.get() > total => Err(no_line(line, text)),
            Place::Line(line) => Ok(line.get()),
            Place::PdfPage(page) => text.part_start(page.get()).ok_or_else(|| match text.part_of(total) {
                Some(count) => no_page(page.get(), count),
                None => "Only PDFs have pages. Name a line instead, such as :L21.".into(),
            }),
        };
        match first_line {
            Ok(line) => self.first_line = Some(line),
            Err(problem) => self.words.push(problem),
        }
        self
    }

    fn text(&self) -> Option<&Listing> {
        self.raw.as_ref().or(self.saved.text.as_ref().ok())
    }

    fn write(&self, most: usize, room: usize) -> Reply {
        let mut reply = Reply::default();
        self.saved.introduce(&mut reply, self.reused);
        for words in &self.words {
            reply.say(words);
        }
        let mut files = Reply::default();
        self.saved.locate(&mut files, &self.shown_file);
        let (Some(text), Some(first_line)) = (self.text(), self.first_line) else {
            reply.append(files);
            return reply;
        };
        let fit = fit(text, first_line, most, room.saturating_sub(reply.len() + files.len() + RANGE_AND_ENDING_BYTES));
        let next = NonZeroUsize::new(fit.last + 1).filter(|next| next.get() <= text.total());
        let place = next.map(|next| {
            let keep = if self.raw.is_some() { " with format raw" } else { "" };
            format!(" Next {}{keep}", self.saved.at(Place::Line(next)))
        });
        reply.say(format_args!("Lines {first_line}-{} of {}.{}", fit.last, text.total(), place.unwrap_or_default()));
        reply.append(files);
        for number in first_line..=fit.last {
            let Some(line) = text.line(number) else { break };
            let room = if number == fit.last { fit.cut } else { None };
            let missing = reply.numbered(number, line, room.unwrap_or(usize::MAX));
            if missing > 0 {
                reply.say(format_args!("Line {number} has {missing} more characters in the saved file."));
            }
        }
        let is_preview = matches!(self.saved.failure, Some(Failure::Site { reason: Reason::Payment, .. }));
        if is_preview && self.raw.is_none() && next.is_none() {
            reply.say("The free preview ends here.");
        }
        reply
    }
}

fn no_page(page: usize, count: usize) -> String {
    format!("There is no page {page}. This PDF has {count}.")
}

fn no_line(line: NonZeroUsize, text: &Listing) -> String {
    format!("There is no line {line}. The text has {}.", text.total())
}

const RANGE_AND_ENDING_BYTES: usize = 200;

#[derive(Debug, PartialEq, Eq)]
struct Fit {
    last: usize,
    /// How many bytes of the last line to show, if it's too long.
    cut: Option<usize>,
}

fn fit(text: &Listing, first_line: usize, most: usize, room: usize) -> Fit {
    let mut left = room;
    let end = first_line.saturating_add(most - 1).min(text.total());
    for number in first_line..=end {
        let (Some(Line::Site(line)) | Some(Line::Katik(line))) = text.line(number) else { break };
        let number_mark_and_break = number.to_string().len() + 2;
        if number_mark_and_break + line.len() <= left {
            left -= number_mark_and_break + line.len();
            continue;
        }
        let too_long = number_mark_and_break + line.len() > room;
        if number == first_line || (too_long && left > room / 2) {
            return Fit { last: number, cut: Some(left.saturating_sub(number_mark_and_break)) };
        }
        return Fit { last: number - 1, cut: None };
    }
    Fit { last: end, cut: None }
}

fn read(file: &Path) -> Result<Vec<u8>, String> {
    fs::read(file).map_err(|e| format!("Katik couldn't read the saved file: {}.", e.kind()))
}

async fn shrink(file: PathBuf, doing: &str) -> Result<Image, String> {
    let fitted = spawn_blocking(move || image::fit(&read(&file)?)).await;
    fitted.unwrap_or_else(|_| Err(format!("An unexpected error stopped Katik while it {doing}.")))
}

fn details(original: &Original) -> String {
    format!("{}, {} bytes.", original.kind.name, with_thousands_separators(original.bytes))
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
    fn long_lines_are_cut_only_when_they_can_never_fit() {
        let text = listing(&[7, 7, 500, 7]);
        assert_eq!(fit(&text, 1, 9, 20), Fit { last: 2, cut: None });
        assert_eq!(fit(&text, 1, 1, 20), Fit { last: 1, cut: None });
        assert_eq!(fit(&text, 1, 9, 100), Fit { last: 3, cut: Some(77) });
        assert_eq!(fit(&text, 3, 9, 100), Fit { last: 3, cut: Some(97) });
        assert_eq!(fit(&text, 4, 9, 100), Fit { last: 4, cut: None });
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
            let shares = fair_shares(&needs, room);
            let given: usize = shares.iter().sum();
            prop_assert!(given <= room);
            let short: Vec<usize> = (0..needs.len()).filter(|at| shares[*at] < needs[*at]).collect();
            prop_assert!(short.is_empty() || given + needs.len() > room, "room is left while someone lacks it");
            for at in short {
                prop_assert!(shares.iter().all(|other| *other <= shares[at] + 1));
            }
        }
    }
}

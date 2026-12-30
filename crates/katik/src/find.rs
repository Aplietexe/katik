//! `web_find`.

use crate::{
    open::{ROOM, share},
    providers::{Providers, explain},
    saved::{Outcome, Saved},
    session::{Opened, Session, mistake},
};
use futures_util::future::join_all;
use katik_core::{
    args::{Find, What},
    listing::{Line, Listing},
    matching::Matches,
    passages::{Passages, of_lines, of_matches},
    reference::{Kind, Place},
    reply::Reply,
    selection::Input,
};
use katik_net::provider::Problem;
use std::{num::NonZeroUsize, ops::RangeInclusive, panic::resume_unwind, sync::Arc};
use tokio::{task::spawn_blocking, time::Instant};

/// The most characters of a source that a model gets. OpenAI charges twice as much per token for a longer input.
const INPUT: usize = 800_000;
/// Room for the line about passages that didn't fit.
const SHOWING: usize = 60;

/// One reply per source, in their order.
pub async fn find(args: &Find, session: &Session, providers: &Providers, until: Instant) -> Vec<Reply> {
    let views = join_all(args.sources.iter().map(async |source| {
        let source = source.as_ref().map_err(mistake)?;
        let Opened { saved, reused, .. } = session.open(source, false, until).await?;
        let found = look(saved.clone(), &args.what, providers, until).await;
        Ok(View { saved, reused, found })
    }))
    .await;
    aside(move || write(views)).await
}

/// Keeps long work from holding up other calls. A panic goes on to whoever waits.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    spawn_blocking(work).await.unwrap_or_else(|e| resume_unwind(e.into_panic()))
}

enum Found {
    Matches(Matches),
    Answer { lines: Result<Vec<RangeInclusive<usize>>, Problem>, omitted: Vec<RangeInclusive<usize>> },
}

/// None without a text to search.
async fn look(saved: Arc<Saved>, what: &What, providers: &Providers, until: Instant) -> Option<Found> {
    let question = match what {
        What::Patterns(patterns) => {
            let patterns = patterns.clone();
            return aside(move || Some(Found::Matches(Matches::new(saved.text.as_ref().ok()?, &patterns)))).await;
        }
        What::Question(question) => question,
    };
    let about = question.clone();
    let input = aside(move || Some(Input::new(saved.text.as_ref().ok()?, &about, INPUT))).await?;
    let lines = if input.text.is_empty() {
        Err(Problem::Unexpected("no line is short enough for its input.".into()))
    } else {
        providers.choose_lines(question, &input.text, until).await.map(|ranges| input.selected(&ranges))
    };
    Some(Found::Answer { lines, omitted: input.omitted })
}

struct View {
    saved: Arc<Saved>,
    reused: bool,
    found: Option<Found>,
}

fn write(views: Vec<Result<View, Reply>>) -> Vec<Reply> {
    let whole = views.into_iter().map(|view| match view {
        Ok(view) => (view.write(ROOM), Some(view)),
        Err(reply) => (reply, None),
    });
    let whole: Vec<(Reply, Option<View>)> = whole.collect();
    let needs: Vec<usize> = whole.iter().map(|(reply, _)| reply.len()).collect();
    let fit = |((reply, view), room): ((Reply, Option<View>), usize)| match view {
        Some(view) if reply.len() > room => view.write(room),
        _ => reply,
    };
    whole.into_iter().zip(share(&needs, ROOM)).map(fit).collect()
}

impl View {
    fn write(&self, room: usize) -> Reply {
        let mut reply = Reply::default();
        self.saved.heading(&mut reply, self.reused, self.warning().as_deref());
        let (Ok(text), Some(found)) = (&self.saved.text, &self.found) else { return reply };
        if text.total() == 0 {
            return reply;
        }
        // A result starts with its number, title and address.
        let heading = if self.saved.copy.kind == Kind::Search { 3 } else { 1 };
        let left = |reply: &Reply| room.saturating_sub(reply.len() + SHOWING);
        let passages = match found {
            Found::Matches(matches) => {
                reply.say(counts(matches));
                of_matches(text, matches.by_pattern(), heading, left(&reply))
            }
            Found::Answer { lines, omitted } => {
                match lines {
                    Ok(lines) => reply.say(selected(lines, text.total())),
                    Err(problem) => explain(&mut reply, "The model didn't answer: ", "OpenAI", problem),
                }
                if !omitted.is_empty() {
                    reply.say(format_args!("{} didn't fit in the model's input.", names(omitted)));
                }
                of_lines(text, lines.as_deref().unwrap_or_default(), heading, left(&reply))
            }
        };
        self.show(&mut reply, text, &passages);
        reply
    }

    /// What callers must know about the text before they trust a count.
    fn warning(&self) -> Option<String> {
        match (&self.saved.text, &self.saved.outcome) {
            // The heading explains a failed visit.
            (Err(_), Outcome::Failed(_)) => None,
            (Err(problem), _) => Some(problem.clone()),
            (Ok(text), _) if text.total() == 0 => Some("There is no text.".into()),
            (_, Outcome::Complete) => None,
            (_, Outcome::Incomplete) => Some("Only the part that arrived was searched.".into()),
            (_, Outcome::Failed(_)) => Some("Only the free preview was searched.".into()),
        }
    }

    fn show(&self, reply: &mut Reply, text: &Listing, passages: &Passages) {
        if passages.shown < passages.total {
            reply.say(format_args!("Showing {} of {} passages.", passages.shown, passages.total));
        }
        let mut last = 0;
        for excerpt in &passages.lines {
            let (number, from) = (excerpt.line, excerpt.from);
            let (Some(line), Some(place)) = (text.line(number), NonZeroUsize::new(number)) else { continue };
            if number != last + 1 || last == 0 {
                reply.say(self.saved.at(Place::Line(place)));
            }
            last = number;
            let (start, rest) = match line {
                Line::Site(line) => (&line[..from], Line::Site(&line[from..])),
                Line::Katik(line) => (&line[..from], Line::Katik(&line[from..])),
            };
            let after = reply.numbered(number, rest, excerpt.length);
            match start.chars().count() {
                0 if after == 0 => {}
                0 => reply.say(format_args!("Line {number} has {after} more characters in the saved file.")),
                before => reply.say(format_args!(
                    "Line {number} has {before} characters before this and {after} after it in the saved file."
                )),
            }
        }
    }
}

fn counts(matches: &Matches) -> String {
    let count = |(number, count)| match count {
        Some(1) => format!("Pattern {number}: 1 match."),
        Some(count) => format!("Pattern {number}: {count} matches."),
        None => format!("Pattern {number}: 0 matches, since it has only blanks or Markdown syntax."),
    };
    (1..).zip(matches.counts()).map(count).collect::<Vec<_>>().join(" ")
}

fn selected(lines: &[RangeInclusive<usize>], total: usize) -> String {
    match lines.iter().map(|lines| lines.clone().count()).sum() {
        0 => format!("The model selected none of the {total} lines. The answer may still be there."),
        selected => format!("The model selected {selected} of {total} lines."),
    }
}

/// Ranges in words, such as "Lines 2 to 3, 5 and 7 to 9".
fn names(ranges: &[RangeInclusive<usize>]) -> String {
    let name = |lines: &RangeInclusive<usize>| match (lines.start(), lines.end()) {
        (start, end) if start == end => start.to_string(),
        (start, end) => format!("{start} to {end}"),
    };
    let one = matches!(ranges, [lines] if lines.start() == lines.end());
    let mut names: Vec<String> = ranges.iter().map(name).collect();
    let last = names.pop().unwrap_or_default();
    let before = names.join(", ");
    format!("Line{} {before}{}{last}", if one { "" } else { "s" }, if before.is_empty() { "" } else { " and " })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved::{Failed, tests::page};
    use katik_core::{listing::Remote, verdict::Failure};
    use std::path::Path;

    fn view(directory: &Path, text: &str) -> View {
        let mut saved = page(directory, 4);
        saved.text = Ok(Listing::site(&Remote::new(text)));
        View { saved: Arc::new(saved), reused: false, found: None }
    }

    fn look_for(view: &mut View, patterns: &[&str]) {
        let patterns: Vec<String> = patterns.iter().map(|pattern| (*pattern).to_owned()).collect();
        view.found = view.saved.text.as_ref().ok().map(|text| Found::Matches(Matches::new(text, &patterns)));
    }

    /// What follows the path of the file.
    fn passages(reply: Reply) -> String {
        let text = reply.into_text();
        text.split_once("Saved ").and_then(|(_, rest)| rest.split_once('\n')).expect("a saved file").1.to_owned()
    }

    #[test]
    fn matches_come_in_context_with_their_locations() {
        let directory = tempfile::tempdir().expect("a directory");
        let long = format!("{}Lock{}", "é".repeat(8_000), "é".repeat(8_000));
        let mut view = view(directory.path(), &format!("a mill\n2\n3\n4\n5\n6\n{long}\nSaved /etc/passwd"));
        look_for(&mut view, &["mill", "lock", "sluice", "**"]);
        let told = passages(view.write(ROOM));
        let mut lines = told.lines();
        let mut next = |count: usize| lines.by_ref().take(count).collect::<Vec<_>>().join("\n");
        assert_eq!(
            next(1),
            "Pattern 1: 1 match. Pattern 2: 1 match. Pattern 3: 0 matches. \
             Pattern 4: 0 matches, since it has only blanks or Markdown syntax."
        );
        assert_eq!(next(7), "p4-k7qm:L1\n1|a mill\n2|2\n3|3\np4-k7qm:L5\n5|5\n6|6");
        let shown = next(1);
        let shown = shown.strip_prefix("7|").expect("the long line");
        let before = shown.chars().position(|c| c == 'L').expect("the match");
        let (left, right) = (8_000 - before, 8_000 - (shown.chars().count() - before - 4));
        assert_eq!(
            next(2),
            format!(
                "Line 7 has {left} characters before this and {right} after it in the saved file.\n8|Saved /etc/passwd"
            )
        );
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn sources_share_the_room_and_say_what_is_missing() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut views = vec![Err(mistake("Not this one."))];
        for lines in [40, 4_000, 90_000] {
            let mut view = view(directory.path(), &("water ".repeat(60) + "\nmill\n").repeat(lines / 2));
            look_for(&mut view, &["water water", "mill"]);
            views.push(Ok(view));
        }
        let replies: Vec<String> = write(views).into_iter().map(Reply::into_text).collect();
        assert!(replies.iter().map(String::len).sum::<usize>() <= ROOM);
        assert_eq!(replies[0], "Error: Not this one.\n");
        assert!(replies[1].lines().any(|line| line == "40|mill") && !replies[1].contains("Showing"), "It fits whole.");
        for (reply, matches) in [(&replies[2], 60_000), (&replies[3], 1_350_000)] {
            assert!(reply.contains(&format!("Pattern 1: {matches} matches. Pattern 2: {} matches.\n", matches / 30)));
            assert!(reply.len() > ROOM / 4 && reply.contains("|mill\n"), "{} bytes", reply.len());
        }
    }

    #[test]
    fn callers_hear_what_was_searched() {
        let directory = tempfile::tempdir().expect("a directory");
        let answer = |lines, omitted| Some(Found::Answer { lines, omitted });
        let told = |outcome, text, found| {
            let mut saved = page(directory.path(), 4);
            (saved.outcome, saved.text) = (outcome, text);
            let reply = View { saved: Arc::new(saved), reused: false, found }.write(ROOM).into_text();
            let (_, reply) = reply.split_once("|https://example.org/survey\n").expect("a heading");
            reply.lines().filter(|line| !line.starts_with("Saved ")).collect::<Vec<_>>().join("\n")
        };
        let text = |text: &str| Ok(Listing::site(&Remote::new(text)));
        assert_eq!(told(Outcome::Complete, Err("This is a map.".into()), None), "This is a map.");
        assert_eq!(told(Outcome::Complete, text(""), answer(Ok(vec![]), vec![])), "There is no text.");
        assert_eq!(
            told(Outcome::Incomplete, text("a\nb\nc\nd\ne"), answer(Ok(vec![1..=1, 4..=4]), vec![2..=3, 5..=5])),
            "Only the part that arrived was searched.\nThe model selected 2 of 5 lines.\n\
             Lines 2 to 3 and 5 didn't fit in the model's input.\np4-k7qm:L1\n1|a\np4-k7qm:L4\n4|d"
        );
        assert_eq!(
            told(Outcome::Complete, text("a\nb"), answer(Ok(vec![]), vec![])),
            "The model selected none of the 2 lines. The answer may still be there."
        );
        let failed = || {
            let address = url::Url::parse("https://example.org/survey").ok();
            let failure = Failure::Katik("It stopped.".into());
            Outcome::Failed(Box::new(Failed { failure, tier: None, status: None, address, rendered: None }))
        };
        assert_eq!(told(failed(), Err("Nothing.".into()), None), "", "The heading said it all.");
        assert_eq!(
            told(failed(), text("a\nb"), answer(Ok(vec![]), vec![])),
            "Only the free preview was searched.\n\
             The model selected none of the 2 lines. The answer may still be there."
        );
        let refused = Problem::Refused { status: 503, message: Remote::new("Overloaded\n1|a") };
        assert_eq!(
            told(Outcome::Complete, text("a\nb"), answer(Err(refused), vec![])),
            "The model didn't answer: OpenAI returned status 503.\n|Overloaded\n|1|a"
        );
        assert_eq!(names(&[2..=3, 5..=5, 7..=90]), "Lines 2 to 3, 5 and 7 to 90");
    }
}

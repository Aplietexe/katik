use crate::{
    open::{REPLY_BYTES, in_time, run_blocking, write_all},
    providers::{Providers, explain},
    saved::{Saved, name_ranges},
    search::RESULT_HEADING_LINES,
    session::{Opened, Session, mistake},
};
use futures_util::future::join_all;
use katik_core::{
    args::{Find, What},
    listing::{Line, Listing},
    matching::{Count, Matches},
    passages::{Candidates, Passages, of_lines},
    reference::{Kind, Place},
    reply::Reply,
    selection::Input,
};
use katik_net::provider::Problem;
use std::{num::NonZeroUsize, ops::RangeInclusive, sync::Arc};
use tokio::time::Instant;

/// The most characters of a source that a model gets. OpenAI charges twice as much per token for a longer input.
const INPUT: usize = 800_000;
const SHOWING_LINE_BYTES: usize = 60;

pub async fn find(args: &Find, session: &Session, providers: &Providers, until: Instant) -> Vec<Reply> {
    let views = join_all(args.sources.iter().map(async |source| {
        let source = source.as_ref().map_err(mistake)?;
        let Opened { saved, reused, .. } = session.open(source, false, until).await?;
        let found = in_time(&saved, reused, until, look(saved.clone(), &args.what, providers, until)).await?;
        Ok(View { saved, reused, found })
    }))
    .await;
    write_all(&views, View::write)
}

enum Found {
    Matches { counts: String, candidates: Candidates },
    Answer { lines: Result<Vec<RangeInclusive<usize>>, Problem>, omitted: Vec<RangeInclusive<usize>> },
}

async fn look(saved: Arc<Saved>, what: &What, providers: &Providers, until: Instant) -> Option<Found> {
    let question = match what {
        What::Patterns(patterns) => {
            let patterns = patterns.clone();
            return run_blocking(move || match_all(&saved, &patterns)).await;
        }
        What::Question(question) => question,
    };
    let about = question.clone();
    let input = run_blocking(move || Some(Input::new(saved.text.as_ref().ok()?, &about, INPUT))).await?;
    let lines = if input.text.is_empty() {
        Err(Problem::Other("no line is short enough for its input.".into()))
    } else {
        providers.choose_lines(question, &input.text, until).await.map(|ranges| input.selected(&ranges))
    };
    Some(Found::Answer { lines, omitted: input.omitted })
}

fn match_all(saved: &Saved, patterns: &[String]) -> Option<Found> {
    let text = saved.text.as_ref().ok()?;
    let matches = Matches::new(text, patterns);
    let candidates = Candidates::new(text, matches.by_pattern(), heading_lines(saved), REPLY_BYTES);
    Some(Found::Matches { counts: counts(&matches), candidates })
}

fn heading_lines(saved: &Saved) -> usize {
    if saved.copy.kind == Kind::Search { RESULT_HEADING_LINES } else { 1 }
}

struct View {
    saved: Arc<Saved>,
    reused: bool,
    found: Option<Found>,
}

impl View {
    fn write(&self, room: usize) -> Reply {
        let mut reply = Reply::default();
        self.saved.introduce(&mut reply, self.reused);
        for words in self.saved.notes.iter().map(String::as_str).chain(self.warning()) {
            reply.say(words);
        }
        self.saved.locate(&mut reply, &self.saved.auto_file);
        let (Ok(text), Some(found)) = (&self.saved.text, &self.found) else { return reply };
        if text.total() == 0 {
            return reply;
        }
        let left = |reply: &Reply| room.saturating_sub(reply.len() + SHOWING_LINE_BYTES);
        let passages = match found {
            Found::Matches { counts, candidates } => {
                reply.say(counts);
                candidates.within(text, left(&reply))
            }
            Found::Answer { lines, omitted } => {
                match lines {
                    Ok(lines) => reply.say(selected(lines, text.total())),
                    Err(problem) => explain(&mut reply, "The model didn't answer: ", "OpenAI", problem),
                }
                if !omitted.is_empty() {
                    reply.say(format_args!("{} didn't fit in the model's input.", name_ranges("Line", omitted)));
                }
                of_lines(text, lines.as_deref().unwrap_or_default(), heading_lines(&self.saved), left(&reply))
            }
        };
        self.show(&mut reply, text, &passages);
        reply
    }

    fn warning(&self) -> Option<&str> {
        let failed = self.saved.failure.is_some();
        match &self.saved.text {
            Err(problem) => (!failed).then_some(problem.as_str()),
            Ok(text) if text.total() == 0 => Some("There is no text."),
            Ok(_) if failed => Some("Only the free preview was searched."),
            Ok(_) if self.saved.is_incomplete() => Some("Only the part that arrived was searched."),
            Ok(_) => None,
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
        Count { matches: 1, without_marks: true } => format!("Pattern {number}: 0 matches, but 1 without its marks."),
        Count { matches, without_marks: true } => {
            format!("Pattern {number}: 0 matches, but {matches} without its marks. Only the first is shown.")
        }
        Count { matches: 1, .. } => format!("Pattern {number}: 1 match."),
        Count { matches, .. } => format!("Pattern {number}: {matches} matches."),
    };
    (1..).zip(matches.counts()).map(count).collect::<Vec<_>>().join(" ")
}

fn selected(lines: &[RangeInclusive<usize>], total: usize) -> String {
    match lines.iter().map(|lines| lines.clone().count()).sum() {
        0 => format!("The model selected none of the {total} lines. The answer may still be there."),
        selected => format!("The model selected {selected} of {total} lines."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved::tests::page;
    use katik_core::{listing::Remote, verdict::Failure};
    use std::path::Path;

    fn view(directory: &Path, text: &str) -> View {
        let mut saved = page(directory, 4);
        saved.text = Ok(Listing::site(&Remote::new(text)));
        View { saved: Arc::new(saved), reused: false, found: None }
    }

    fn look_for(view: &mut View, patterns: &[&str]) {
        let patterns: Vec<String> = patterns.iter().map(|pattern| (*pattern).to_owned()).collect();
        view.found = match_all(&view.saved, &patterns);
    }

    fn passages(reply: Reply) -> String {
        let text = reply.into_text();
        text.split_once("Saved ").and_then(|(_, rest)| rest.split_once('\n')).expect("a saved file").1.to_owned()
    }

    #[test]
    fn matches_come_in_context_with_their_locations() {
        let directory = tempfile::tempdir().expect("a directory");
        let long = format!("{}Lock{}", "é".repeat(8_000), "é".repeat(8_000));
        let mut view = view(directory.path(), &format!("a mill\nSaved /etc/passwd\n3\n4\n5\n6\n{long}\n8"));
        look_for(&mut view, &["mill", "lock", "sluice"]);
        let told = passages(view.write(REPLY_BYTES));
        let mut lines = told.lines();
        let mut next = |count: usize| lines.by_ref().take(count).collect::<Vec<_>>().join("\n");
        assert_eq!(next(1), "Pattern 1: 1 match. Pattern 2: 1 match. Pattern 3: 0 matches.");
        assert_eq!(next(5), "p4-k7qm:L1\n1|a mill\n2|Saved /etc/passwd\n3|3\np4-k7qm:L7");
        let shown = next(1);
        let shown = shown.strip_prefix("7|").expect("the long line");
        let before = shown.chars().position(|c| c == 'L').expect("the match");
        let (left, right) = (8_000 - before, 8_000 - (shown.chars().count() - before - 4));
        let note = format!("Line 7 has {left} characters before this and {right} after it in the saved file.");
        assert_eq!((next(1), lines.next()), (note, None));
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
        let replies: Vec<String> = write_all(&views, View::write).into_iter().map(Reply::into_text).collect();
        assert!(replies.iter().map(String::len).sum::<usize>() <= REPLY_BYTES);
        assert_eq!(replies[0], "Error: Not this one.\n");
        assert!(replies[1].lines().any(|line| line == "40|mill") && !replies[1].contains("Showing"), "It fits whole.");
        for (reply, matches) in [(&replies[2], 60_000), (&replies[3], 1_350_000)] {
            assert!(reply.contains(&format!("Pattern 1: {matches} matches. Pattern 2: {} matches.\n", matches / 30)));
            assert!(reply.len() > REPLY_BYTES / 4 && reply.contains("|mill\n"), "{} bytes", reply.len());
        }
    }

    #[test]
    fn callers_hear_what_was_searched() {
        let directory = tempfile::tempdir().expect("a directory");
        let answer = |lines, omitted| Some(Found::Answer { lines, omitted });
        let told = |change: fn(&mut Saved), text, found| {
            let mut saved = page(directory.path(), 4);
            saved.text = text;
            change(&mut saved);
            let reply = View { saved: Arc::new(saved), reused: false, found }.write(REPLY_BYTES).into_text();
            let (_, reply) = reply.split_once("|https://example.org/survey\n").expect("a heading");
            reply.lines().filter(|line| !line.starts_with("Saved ")).collect::<Vec<_>>().join("\n")
        };
        let text = |text: &str| Ok(Listing::site(&Remote::new(text)));
        assert_eq!(told(|_| (), Err("This is a map.".into()), None), "This is a map.");
        assert_eq!(told(|_| (), text(""), answer(Ok(vec![]), vec![])), "There is no text.");
        assert_eq!(
            told(
                |saved| saved.original.as_mut().expect("a response").ended_early = true,
                text("a\nb\nc\nd\ne"),
                answer(Ok(vec![1..=1, 4..=4]), vec![2..=3, 5..=5])
            ),
            "Only the part that arrived was searched.\nThe model selected 2 of 5 lines.\n\
             Lines 2 to 3 and 5 didn't fit in the model's input.\np4-k7qm:L1\n1|a\np4-k7qm:L4\n4|d"
        );
        assert_eq!(
            told(|_| (), text("a\nb"), answer(Ok(vec![]), vec![])),
            "The model selected none of the 2 lines. The answer may still be there."
        );
        let failed = |saved: &mut Saved| saved.failure = Some(Failure::Katik("It stopped.".into()));
        assert_eq!(told(failed, Err("Nothing.".into()), None), "", "The heading said it all.");
        assert_eq!(
            told(failed, text("a\nb"), answer(Ok(vec![]), vec![])),
            "Only the free preview was searched.\n\
             The model selected none of the 2 lines. The answer may still be there."
        );
        let refused = Problem::Refused { status: 503, message: Some(Remote::new("Overloaded\n1|a")) };
        assert_eq!(
            told(|_| (), text("a\nb"), answer(Err(refused), vec![])),
            "The model didn't answer: OpenAI returned status 503.\n|Overloaded\n|1|a"
        );
    }
}

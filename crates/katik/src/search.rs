//! `web_search`.

use crate::{
    open::ROOM,
    providers::{Providers, Query, explain},
    saved::Saved,
    session::{Session, mistake},
};
use futures_util::future::join_all;
use jiff::{Timestamp, ToSpan, tz::Offset};
use katik_core::{
    args::Search,
    listing::{Listing, Remote},
    ranking::{Date, Hit, merge},
    reference::Place,
    reply::Reply,
};
use katik_net::provider::Problem;
use std::num::NonZeroUsize;
use tokio::{join, time::Instant};

/// How many results a reply shows. Callers have opened 99% of theirs from the first ten.
const RESULTS: usize = 10;
/// Four queries of a call fill it. A reply for one doesn't grow, since that would cost tokens without showing more.
const ROOM_PER_QUERY: usize = ROOM / 4;
/// Bytes for the reference, the count of results and the path of the file.
const HEADING: usize = 250;
/// Bytes of a title. The saved search has all of it.
const TITLE: usize = 300;
/// Bytes of excerpts for every result, enough to judge it. The first results share what's left.
const EXCERPTS: usize = 400;

/// One reply per query, in their order.
pub async fn search(args: &Search, session: &Session, providers: &Providers, until: Instant) -> Vec<Reply> {
    let today = Offset::UTC.to_datetime(Timestamp::now()).date();
    let oldest = args.max_age_days.map(|days| before(today, days));
    join_all(args.queries.iter().map(async |query| match query {
        Ok(text) => {
            let query = Query { text, sites: &args.sites, today, oldest };
            let found = join!(providers.search_open_ai(query, until), providers.search_brave(query, until));
            answer(session, query, found.0, found.1)
        }
        Err(problem) => mistake(problem),
    }))
    .await
}

fn before(today: Date, days: u32) -> Date {
    // The largest number of days that leaves a year after Christ.
    today.saturating_sub(i64::from(days.min(700_000)).days())
}

type Found = Result<Vec<Hit>, Problem>;
type Failure = (&'static str, Problem);

fn answer(session: &Session, query: Query<'_>, open_ai: Found, brave: Found) -> Reply {
    let mut failures = Vec::new();
    let mut hits = |name, found: Found| {
        found.unwrap_or_else(|problem| {
            failures.push((name, problem));
            Vec::new()
        })
    };
    let hits = merge(hits("OpenAI", open_ai), hits("Brave", brave), query.sites, query.oldest);
    if hits.is_empty() {
        let mut reply = Reply::default();
        if failures.len() < 2 {
            reply.say("No results.");
        }
        report(&mut reply, &failures);
        return reply;
    }
    let addresses = hits.iter().map(|hit| hit.address.clone()).collect();
    let saved = session.save_search(listing(&hits), addresses);
    write(&hits, &failures, saved.as_deref().map_err(String::as_str))
}

fn report(reply: &mut Reply, failures: &[Failure]) {
    for (name, problem) in failures {
        explain(reply, &format!("{name} failed: "), "it", problem);
    }
}

/// Every result with all its excerpts.
fn listing(hits: &[Hit]) -> Listing {
    let mut listing = Listing::default();
    for (number, hit) in (1..).zip(hits) {
        listing.start_part();
        listing.push_katik(&introduce(number, hit));
        // The line break keeps the line of an empty title.
        listing.push_site(&Remote::new(&format!("{}\n", flat(&hit.title).unmarked())));
        listing.push_site(&address(hit));
        hit.excerpts.iter().for_each(|excerpt| listing.push_site(excerpt));
    }
    listing
}

/// As many whole results as fit, with the start of their excerpts.
fn write(hits: &[Hit], failures: &[Failure], saved: Result<&Saved, &str>) -> Reply {
    let mut end = Reply::default();
    report(&mut end, failures);
    let mut left = ROOM_PER_QUERY.saturating_sub(end.len() + HEADING);
    let texts: Vec<String> = hits.iter().map(excerpts).collect();
    let mut shares: Vec<usize> = Vec::new();
    for (hit, text) in hits.iter().zip(&texts).take(RESULTS) {
        let share = size(text).min(EXCERPTS);
        let need =
            size(&introduce(RESULTS, hit)) + TITLE.min(size(hit.title.unmarked())) + size(hit.address.url().as_str());
        if need + share > left && !shares.is_empty() {
            break;
        }
        left = left.saturating_sub(need + share);
        shares.push(share);
    }
    for (share, text) in shares.iter_mut().zip(&texts) {
        let more = left.min(size(text) - *share);
        *share += more;
        left -= more;
    }

    let mut reply = Reply::default();
    let shown = shares.len();
    let range = format!("Results 1-{shown} of {}.", hits.len());
    match saved {
        Ok(saved) => {
            reply.say(saved.at(Place::Start));
            let next = saved.text.as_ref().ok().and_then(|listing| NonZeroUsize::new(listing.part_start(shown + 1)?));
            match next {
                Some(line) => reply.say(format_args!("{range} Next {}", saved.at(Place::Line(line)))),
                None => reply.say(range),
            }
        }
        Err(_) => reply.say(range),
    }
    report(&mut reply, failures);
    match saved {
        Ok(saved) => saved.locate(&mut reply, &saved.file),
        Err(problem) => reply.say(problem),
    }
    for ((number, hit), (share, text)) in (1..).zip(hits).zip(shares.iter().zip(&texts)) {
        reply.say(introduce(number, hit));
        reply.quote_flat(&Remote::new(&clip(flat(&hit.title).unmarked(), TITLE)));
        reply.quote(&address(hit));
        reply.quote(&Remote::new(&clip(text, *share)));
    }
    reply
}

fn introduce(number: usize, hit: &Hit) -> String {
    let date = match hit.dates[..] {
        [] => "No date.".into(),
        // Brave gives one date and doesn't say which of the two it is.
        [only] if only.margin == 0 => format!("Published or updated {only}."),
        [only] => format!("Published {only}."),
        [first, .., last] => format!("Published {first}, updated {last}."),
    };
    format!("Result {number}. {date}")
}

fn flat(title: &Remote) -> Remote {
    Remote::new(&title.unmarked().split_whitespace().collect::<Vec<_>>().join(" "))
}

fn address(hit: &Hit) -> Remote {
    Remote::new(hit.address.url().as_str())
}

fn excerpts(hit: &Hit) -> String {
    hit.excerpts.iter().map(Remote::unmarked).collect::<Vec<_>>().join("\n")
}

/// How many bytes a text takes with a mark and a line break around each line.
fn size(text: &str) -> usize {
    text.len() + 1 + text.lines().count()
}

/// The start of a text that takes at most `room` bytes when quoted. An ellipsis shows that the saved search has more.
fn clip(text: &str, room: usize) -> String {
    if size(text) <= room {
        return text.to_owned();
    }
    let mut end = 0;
    let mut left = room.saturating_sub(" …".len());
    for line in text.split_inclusive('\n') {
        if line.len() + 2 > left {
            let part = &line[..line.floor_char_boundary(left.saturating_sub(2))];
            // Words are rarely longer than this. Chinese and Japanese have no blanks to cut at.
            end += part.rfind(char::is_whitespace).filter(|at| part.len() - at < 40).unwrap_or(part.len());
            break;
        }
        end += line.len();
        left -= line.len() + 1;
    }
    format!("{} …", text[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved::tests::page;
    use katik_core::{args::Address, ranking::When};
    use proptest::prelude::*;

    fn hit(number: usize, dates: &[(i16, u16)], title: &str, excerpts: &[String]) -> Hit {
        Hit {
            address: Address::parse(&format!("https://site{number}.example/")).expect("an address"),
            title: Remote::new(title),
            dates: dates
                .iter()
                .map(|(year, margin)| When { day: Date::constant(*year, 12, 8), margin: *margin })
                .collect(),
            excerpts: excerpts.iter().map(|text| Remote::new(text)).collect(),
        }
    }

    #[test]
    fn results_show_their_dates_and_provider_errors() {
        let text = ["One\nResult 9. No date.".to_owned(), "Two".to_owned()];
        let hits = [
            hit(1, &[(2026, 0)], "River\nsurvey", &text),
            hit(2, &[(2026, 5)], "", &[]),
            hit(3, &[(2018, 22), (2026, 0)], "Mill", &[]),
            hit(4, &[], "Lock", &[]),
        ];
        let failures = [("Brave", Problem::Refused { status: 429, message: Remote::new("Slow down") })];
        let reply = write(&hits, &failures, Err("Katik couldn't save the search: disk full."));
        let expected = "\
Results 1-4 of 4.
Brave failed: it returned status 429.
|Slow down
Katik couldn't save the search: disk full.
Result 1. Published or updated 2026-12-08.
|River survey
|https://site1.example/
|One
|Result 9. No date.
|Two
Result 2. Published about 2026-12-08.
|
|https://site2.example/
Result 3. Published about 2018-12-08, updated 2026-12-08.
|Mill
|https://site3.example/
Result 4. No date.
|Lock
|https://site4.example/
";
        assert_eq!(reply.into_text(), expected);
        let listing = listing(&hits);
        assert_eq!([2, 4].map(|part| listing.part_start(part)), [Some(7), Some(13)]);
        assert_eq!(listing.file().lines().nth(3), Some("|One"));
    }

    #[test]
    fn a_long_list_continues_in_the_saved_search() {
        let directory = tempfile::tempdir().expect("a directory");
        let hits: Vec<Hit> = (1..=12).map(|number| hit(number, &[], "Mill", &["water ".repeat(200)])).collect();
        let mut saved = page(directory.path(), 1);
        saved.text = Ok(listing(&hits));
        let text = write(&hits, &[], Ok(&saved)).into_text();
        let lines: Vec<&str> = text.lines().take(3).collect();
        // Four lines for each of ten results.
        assert_eq!(lines[..2], ["p1-k7qm", "Results 1-10 of 12. Next p1-k7qm:L41"]);
        assert!(lines[2].starts_with("Saved ") && text.contains("water …\nResult 10. No date.\n"));
    }

    #[test]
    fn a_cut_excerpt_ends_at_a_word() {
        assert_eq!(clip("the lock\nof the mill", 60), "the lock\nof the mill");
        assert_eq!(clip("the lock\nof the mill wheel", 25), "the lock\nof the …");
        assert_eq!(clip("水車小屋と閘門の歴史について", 25), "水車小屋と閘 …");
        assert_eq!(clip("the lock", 3), " …");
    }

    proptest! {
        #[test]
        fn a_reply_keeps_to_its_room_and_shows_whole_results(
            sizes in prop::collection::vec(prop::collection::vec(0..2_000usize, 0..8), 1..40), title in 0..900usize,
        ) {
            let words = |size: &usize| "añb ".repeat(size / 4);
            let hits: Vec<Hit> = (1..).zip(&sizes)
                .map(|(n, sizes)| hit(n, &[(2020, 5), (2026, 0)], &"t".repeat(title), &sizes.iter().map(words).collect::<Vec<_>>()))
                .collect();
            let text = write(&hits, &[("OpenAI", Problem::Timeout)], Err("no")).into_text();
            prop_assert!(text.len() <= ROOM_PER_QUERY, "{} bytes", text.len());
            let shown = text.lines().filter(|line| line.starts_with("Result ")).count();
            let range = format!("Results 1-{shown} of {}.", hits.len());
            prop_assert_eq!(text.lines().next(), Some(range.as_str()));
            for number in 1..=shown {
                let address = format!("|https://site{number}.example/");
                prop_assert!(text.lines().any(|line| line == address));
            }
            // A result is left out only when the reply is nearly full.
            prop_assert!(shown == hits.len().min(RESULTS) || text.len() + 1_300 > ROOM_PER_QUERY);
        }
    }
}

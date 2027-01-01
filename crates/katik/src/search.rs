use crate::{
    open::REPLY_BYTES,
    providers::{Providers, Query, explain},
    saved::Saved,
    session::{Session, mistake},
};
use futures_util::future::join_all;
use jiff::{Timestamp, ToSpan, tz::Offset};
use katik_core::{
    args::{MAX_QUERIES, Search},
    listing::{Listing, Remote},
    ranking::{Hit, merge},
    reference::Place,
    reply::Reply,
};
use katik_net::provider::Problem;
use std::num::NonZeroUsize;
use tokio::{join, time::Instant};

/// How many results a reply shows. Callers have opened 99% of theirs from the first ten.
const RESULTS: usize = 10;
const ROOM_PER_QUERY: usize = REPLY_BYTES / MAX_QUERIES;
const REPLY_HEADING_BYTES: usize = 250;
const TITLE_BYTES: usize = 300;
const MIN_EXCERPT_BYTES: usize = 400;
const MAX_DAYS_TO_A_VALID_DATE: u32 = 700_000;

pub async fn search(args: &Search, session: &Session, providers: &Providers, until: Instant) -> Vec<Reply> {
    let today = Offset::UTC.to_datetime(Timestamp::now()).date();
    let oldest =
        args.max_age_days.map(|days| today.saturating_sub(i64::from(days.min(MAX_DAYS_TO_A_VALID_DATE)).days()));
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
    match session.save_search(listing(&hits), addresses) {
        Ok(saved) => write(&hits, &failures, &saved),
        Err(problem) => mistake(problem),
    }
}

fn report(reply: &mut Reply, failures: &[Failure]) {
    for (name, problem) in failures {
        explain(reply, &format!("{name} failed: "), "it", problem);
    }
}

pub const RESULT_HEADING_LINES: usize = 3;

fn listing(hits: &[Hit]) -> Listing {
    let mut listing = Listing::default();
    for (number, hit) in (1..).zip(hits) {
        listing.start_part(&introduce(number, hit));
        listing.push_site_on_one_line(&hit.title);
        listing.push_site(&address(hit));
        hit.excerpts.iter().for_each(|excerpt| listing.push_site(excerpt));
    }
    listing
}

fn write(hits: &[Hit], failures: &[Failure], saved: &Saved) -> Reply {
    let mut end = Reply::default();
    report(&mut end, failures);
    let mut left = ROOM_PER_QUERY.saturating_sub(end.len() + REPLY_HEADING_BYTES);
    let texts: Vec<String> = hits.iter().map(excerpts).collect();
    let mut shares: Vec<usize> = Vec::new();
    for (hit, text) in hits.iter().zip(&texts).take(RESULTS) {
        let share = quoted_bytes(text).min(MIN_EXCERPT_BYTES);
        let need = quoted_bytes(&introduce(RESULTS, hit))
            + TITLE_BYTES.min(quoted_bytes(hit.title.unmarked()))
            + quoted_bytes(hit.address.url().as_str());
        if need + share > left && !shares.is_empty() {
            break;
        }
        left = left.saturating_sub(need + share);
        shares.push(share);
    }
    for (share, text) in shares.iter_mut().zip(&texts) {
        let more = left.min(quoted_bytes(text) - *share);
        *share += more;
        left -= more;
    }

    let mut reply = Reply::default();
    let shown = shares.len();
    let next = saved.text.as_ref().ok().and_then(|listing| NonZeroUsize::new(listing.part_start(shown + 1)?));
    let next = next.map(|line| format!(" Next {}", saved.at(Place::Line(line)))).unwrap_or_default();
    reply.say(saved.at(Place::Start));
    reply.say(format_args!("Results 1-{shown} of {}.{next}", hits.len()));
    report(&mut reply, failures);
    saved.locate(&mut reply, &saved.auto_file);
    for ((number, hit), (share, text)) in (1..).zip(hits).zip(shares.iter().zip(&texts)) {
        reply.say(introduce(number, hit));
        reply.quote_flat(&Remote::new(&clip(flat(&hit.title).unmarked(), TITLE_BYTES)));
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

fn quoted_bytes(text: &str) -> usize {
    text.len() + 1 + text.lines().count()
}

fn clip(text: &str, room: usize) -> String {
    if quoted_bytes(text) <= room {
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
    use katik_core::{
        args::Address,
        ranking::{Date, When},
    };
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

    fn told(hits: &[Hit], failures: &[Failure]) -> String {
        let directory = tempfile::tempdir().expect("a directory");
        let mut saved = page(directory.path(), 4);
        saved.text = Ok(listing(hits));
        let reply = write(hits, failures, &saved).into_text();
        let (before, after) = reply.split_once("Saved ").expect("a saved file");
        let after = after.split_once('\n').expect("results").1;
        format!("{}{after}", before.strip_prefix("p4-k7qm\n").expect("a reference"))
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
        let failures = [("Brave", Problem::Refused { status: 429, message: Some(Remote::new("Slow down")) })];
        let expected = "\
Results 1-4 of 4.
Brave failed: it returned status 429.
|Slow down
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
        assert_eq!(told(&hits, &failures), expected);
        let listing = listing(&hits);
        assert_eq!([2, 4].map(|part| listing.part_start(part)), [Some(7), Some(13)]);
        assert_eq!(listing.file().lines().nth(3), Some("|One"));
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
            let text = told(&hits, &[("OpenAI", Problem::Timeout)]);
            prop_assert!(text.len() + 100 <= ROOM_PER_QUERY, "{} bytes", text.len());
            let shown = text.lines().filter(|line| line.starts_with("Result ")).count();
            let range = format!("Results 1-{shown} of {}.", hits.len());
            prop_assert!(text.starts_with(&range));
            for number in 1..=shown {
                let address = format!("|https://site{number}.example/");
                prop_assert!(text.lines().any(|line| line == address));
            }
            prop_assert!(shown == hits.len().min(RESULTS) || text.len() + 1_300 > ROOM_PER_QUERY);
        }
    }
}

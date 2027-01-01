use crate::{
    listing::{Line, Listing},
    matching::essence,
};
use memchr::memmem::Finder;
use std::{collections::BTreeSet, ops::RangeInclusive};

const BLOCK_CHARACTERS: usize = 20_000;

type Lines = RangeInclusive<usize>;

#[derive(Debug, PartialEq, Eq)]
pub struct Input {
    pub text: String,
    sent: Vec<Lines>,
    pub omitted: Vec<Lines>,
}

impl Input {
    /// The whole listing if it takes at most `most_characters`. Otherwise the start, which usually says what the source
    /// is about, and the blocks that have the most to do with the question.
    pub fn new(listing: &Listing, question: &str, most_characters: usize) -> Self {
        let blocks = blocks(listing);
        let mut sent = vec![true; blocks.len()];
        if blocks.iter().map(|block| block.characters_with_numbers).sum::<usize>() > most_characters {
            let mut left = most_characters;
            for at in start_then_by_relevance(listing, &blocks, question) {
                sent[at] = blocks[at].characters_with_numbers <= left;
                left -= if sent[at] { blocks[at].characters_with_numbers } else { 0 };
            }
        }
        let pick = |wanted| {
            let picked = blocks.iter().zip(&sent).filter(|(_, sent)| **sent == wanted);
            sort_and_join(picked.map(|(block, _)| block.lines.clone()).collect())
        };
        let (sent, omitted) = (pick(true), pick(false));
        let mut text = String::new();
        for number in sent.iter().cloned().flatten() {
            text.extend([&number.to_string(), "|", content(listing, number), "\n"]);
        }
        Self { text, sent, omitted }
    }

    /// The lines that these ranges name among those the model got, in order and each once.
    pub fn selected(&self, ranges: &[(u64, u64)]) -> Vec<Lines> {
        let number = |number: u64| usize::try_from(number).unwrap_or(usize::MAX);
        let ranges = ranges.iter().map(|(start, end)| (number(*start), number(*end)));
        let real = ranges
            .flat_map(|(start, end)| self.sent.iter().map(move |sent| start.max(*sent.start())..=end.min(*sent.end())));
        sort_and_join(real.filter(|lines| !lines.is_empty()).collect())
    }
}

fn sort_and_join(mut ranges: Vec<Lines>) -> Vec<Lines> {
    ranges.sort_by_key(|lines| *lines.start());
    let mut joined: Vec<Lines> = Vec::new();
    for lines in ranges {
        match joined.last_mut() {
            Some(last) if *lines.start() <= last.end() + 1 => *last = *last.start()..=*last.end().max(lines.end()),
            _ => joined.push(lines),
        }
    }
    joined
}

struct Block {
    lines: Lines,
    characters_with_numbers: usize,
}

fn blocks(listing: &Listing) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for number in 1..=listing.total() {
        let mark_and_line_break = 2;
        let characters = number.to_string().len() + content(listing, number).chars().count() + mark_and_line_break;
        match blocks.last_mut() {
            Some(block) if block.characters_with_numbers + characters <= BLOCK_CHARACTERS => {
                block.lines = *block.lines.start()..=number;
                block.characters_with_numbers += characters;
            }
            _ => blocks.push(Block { lines: number..=number, characters_with_numbers: characters }),
        }
    }
    blocks
}

fn content(listing: &Listing, number: usize) -> &str {
    match listing.line(number) {
        Some(Line::Site(text) | Line::Katik(text)) => text,
        None => "",
    }
}

fn start_then_by_relevance(listing: &Listing, blocks: &[Block], question: &str) -> Vec<usize> {
    let question = essence(question);
    let words: BTreeSet<&str> =
        question.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let words: Vec<Finder<'_>> = words.into_iter().map(Finder::new).collect();
    let uses_by_block: Vec<Vec<f64>> = blocks
        .iter()
        .map(|block| {
            let text: String = block.lines.clone().flat_map(|number| [content(listing, number), "\n"]).collect();
            let text = essence(&text);
            words.iter().map(|word| word.find_iter(text.as_bytes()).map(|_| 1.0).sum()).collect()
        })
        .collect();
    let rarities: Vec<f64> = (0..words.len()).map(|word| rarity(word, &uses_by_block)).collect();
    let relevance = |at: usize| -> f64 {
        let words = uses_by_block[at].iter().zip(&rarities);
        words.map(|(uses, rarity)| rarity * uses / (uses + 1.0)).sum()
    };
    let mut order: Vec<(usize, f64)> = (0..blocks.len()).map(|at| (at, relevance(at))).collect();
    let is_start = |at: usize| at == 0;
    order.sort_by(|a, b| is_start(b.0).cmp(&is_start(a.0)).then(b.1.total_cmp(&a.1)));
    order.into_iter().map(|(at, _)| at).collect()
}

fn rarity(word: usize, uses_by_block: &[Vec<f64>]) -> f64 {
    let blocks_with_word: f64 = uses_by_block.iter().filter(|uses| uses[word] > 0.0).map(|_| 1.0).sum();
    let blocks: f64 = uses_by_block.iter().map(|_| 1.0).sum();
    (blocks / blocks_with_word.max(1.0)).ln()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Remote;
    use proptest::prelude::*;

    #[test]
    fn a_long_text_sends_its_start_and_what_the_question_is_about() {
        let filler_for_a_block = "The committee met again and postponed the matter. ".repeat(380);
        let paragraphs: Vec<String> = (1..=9)
            .map(|n| match n {
                4 => format!("Vermilion pigment was *Imported* from Almadén. {filler_for_a_block}"),
                1 => format!("Minutes of a guild. {filler_for_a_block}"),
                8 => format!("The price of vermilion rose twice. {filler_for_a_block}"),
                _ => format!("Where was the price of bread set? {filler_for_a_block}"),
            })
            .collect();
        let listing = Listing::site(&Remote::new(&paragraphs.join("\n")));
        let input = Input::new(&listing, "Where was the price of imported VERMILION set?", 3 * BLOCK_CHARACTERS);
        assert_eq!(input.omitted, [2..=3, 5..=7, 9..=9]);
        assert_eq!(input.text.lines().map(|line| &line[..6]).collect::<Vec<_>>(), ["1|Minu", "4|Verm", "8|The "]);
        assert_eq!(input.selected(&[(8, 90), (3, 5), (0, 1), (6, 2), (4, 4)]), [1..=1, 4..=4, 8..=8]);
    }

    proptest! {
        #[test]
        fn every_line_is_sent_or_reported_and_only_sent_lines_are_selected(
            lengths in prop::collection::vec(prop_oneof![6 => 0..300usize, 1 => 9_000..30_000usize], 0..60),
            most in 0..200_000usize,
            ranges in prop::collection::vec((0..70u64, prop_oneof![0..70u64, Just(u64::MAX)]), 0..8),
        ) {
            let text: String = lengths.iter().map(|length| "é".repeat(*length) + "\n").collect();
            let input = Input::new(&Listing::site(&Remote::new(&text)), "é", most);
            let sent: Vec<usize> =
                input.text.lines().map(|line| line.split_once('|').expect("a number").0.parse().expect("a number")).collect();
            for (line, number) in input.text.lines().zip(&sent) {
                prop_assert_eq!(line.chars().count(), number.to_string().len() + 1 + lengths[number - 1]);
            }
            prop_assert!(input.text.chars().count() <= most);
            let mut all: Vec<usize> = input.omitted.iter().cloned().flatten().chain(sent.iter().copied()).collect();
            all.sort_unstable();
            prop_assert!(all.into_iter().eq(1..=lengths.len()), "a line is missing or there twice");
            let needed: usize = (1..).zip(&lengths).map(|(n, length): (usize, _)| n.to_string().len() + 2 + length).sum();
            prop_assert_eq!(input.omitted.is_empty(), needed <= most);

            let selected: Vec<usize> = input.selected(&ranges).into_iter().flatten().collect();
            let named = |line: &usize| ranges.iter().any(|(start, end)| (*start..=*end).contains(&(*line as u64)));
            prop_assert_eq!(selected, sent.into_iter().filter(named).collect::<Vec<_>>());
        }
    }
}

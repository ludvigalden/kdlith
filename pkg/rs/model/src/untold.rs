//! What no message may tell of a reading, as it may be the rest of a
//! secret written without quotes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::source::{Location, SourceId};

/// How long a part of a word is that tells of it.
pub const TELLING: usize = 4;
/// How many words with one part are compared; with more, the part tells.
const COMPARED: usize = 64;

type Part = [char; TELLING];

/// The names and values of a reading that may be the rest of a secret
/// written without quotes: where each stands, and its words. One set is
/// shared by the reading, which adds to it as it binds, and by whoever
/// writes a message of the reading; its [`SourceDocument`]s carry it, so it
/// is whole even where a document ends in an error.
///
/// [`SourceDocument`]: crate::SourceDocument
#[derive(Clone, Default)]
pub struct Untold(Arc<Mutex<Held>>);

#[derive(Clone, Default)]
struct Held {
    /// The end of each place, by where it begins; none begins in another.
    places: BTreeMap<(SourceId, u32), u32>,
    words: HashSet<Arc<str>>,
    /// The words with each part, and those that begin with it.
    with: HashMap<Part, Vec<Arc<str>>>,
    begin: HashMap<Part, Vec<Arc<str>>>,
}

impl Held {
    fn add(&mut self, word: Arc<str>) {
        if !self.words.insert(word.clone()) {
            return;
        }
        let mut seen = HashSet::new();
        for (at, part) in parts(&word).enumerate() {
            if at == 0 {
                keep(self.begin.entry(part).or_default(), &word);
            }
            if seen.insert(part) {
                keep(self.with.entry(part).or_default(), &word);
            }
        }
    }

    fn tells(&self, word: &str) -> bool {
        let any = |held: Option<&Vec<Arc<str>>>, tells: &dyn Fn(&str) -> bool| {
            held.is_some_and(|held| held.len() > COMPARED || held.iter().any(|held| tells(held)))
        };
        let mut within = parts(word).map(|part| self.begin.get(&part));
        self.words.contains(word)
            || parts(word)
                .next()
                .is_some_and(|part| any(self.with.get(&part), &|held| held.contains(word)))
            || within.any(|held| any(held, &|held| word.contains(held)))
    }
}

/// Add `word` to `words`, which hold no more than tell without a look.
fn keep(words: &mut Vec<Arc<str>>, word: &Arc<str>) {
    if words.len() <= COMPARED {
        words.push(word.clone());
    }
}

/// Every run of [`TELLING`] letters in `word`.
fn parts(word: &str) -> impl Iterator<Item = Part> {
    let rest = word.char_indices().map(|(at, _)| &word[at..]);
    rest.map_while(|rest| {
        let mut letters = rest.chars();
        let mut part = ['\0'; TELLING];
        for letter in &mut part {
            *letter = letters.next()?;
        }
        Some(part)
    })
}

impl Untold {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Add what stands from `start` to `end` in `source`.
    pub fn place(&self, source: SourceId, start: u32, end: u32) {
        if !self.stands_at(source, start) {
            let end = end.max(start.saturating_add(1));
            self.held().places.insert((source, start), end);
        }
    }

    /// Add the words of `text`.
    pub fn words(&self, text: &str) {
        let mut held = self.held();
        for word in words(text) {
            if !held.words.contains(word) {
                held.add(word.into());
            }
        }
    }

    /// Whether what stands at `at` in `source` may not be told.
    pub fn stands_at(&self, source: SourceId, at: u32) -> bool {
        let held = self.held();
        let mut before = held.places.range(..=(source, at));
        before
            .next_back()
            .is_some_and(|((of, _), end)| *of == source && at < *end)
    }

    /// Whether what `site` locates may not be told.
    pub fn holds(&self, site: Location) -> bool {
        self.stands_at(site.source, site.span.start.offset)
    }

    /// Whether something between `start` and `end` in `source` may not be
    /// told.
    pub fn touches(&self, source: SourceId, start: u32, end: u32) -> bool {
        self.stands_at(source, start) || {
            let held = self.held();
            let mut within = held.places.range((source, start)..(source, end.max(start)));
            within.next().is_some()
        }
    }

    /// Whether `word` tells of what may not be told: it is a word of it, or
    /// one holds enough of the other to give it away.
    pub fn tells(&self, word: &str) -> bool {
        self.held().tells(word)
    }

    /// Whether everything may be told.
    pub fn is_empty(&self) -> bool {
        let held = self.held();
        held.places.is_empty() && held.words.is_empty()
    }

    /// Whether the two are one set.
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Add what `other` has, its places in `from` as places in `to`.
    pub fn adopt(&self, other: &Self, from: SourceId, to: SourceId) {
        let other = other.held().clone();
        let mut held = self.held();
        let places = other.places.range((from, 0)..=(from, u32::MAX));
        let places = places.map(|((_, start), end)| ((to, *start), *end));
        held.places.extend(places);
        for word in other.words {
            held.add(word);
        }
    }
}

/// The words of `text`: what stands between punctuation and space.
pub fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

/// Two documents are the same whatever may be told of them.
impl PartialEq for Untold {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Untold {}

/// What it holds may be secret, so a dump names none of it.
impl std::fmt::Debug for Untold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Untold")
    }
}

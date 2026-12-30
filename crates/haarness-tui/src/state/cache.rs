//! What the transcript keeps between frames, held to a fixed size however
//! long a chat grows.
//!
//! Every item stays readable from the chat itself, so nothing here is more
//! than a saved computation: what is dropped is worked out again the next
//! time its row is on screen.

use std::cell::Cell;
use std::collections::HashMap;

use haarness_protocol::ItemId;

/// Items each cache keeps. A frame draws a few hundred rows at most, so the
/// ones on screen always fit many times over.
pub(crate) const KEPT_ITEMS: usize = 768;
/// Rows of rendered text kept in all: a few whole-file diffs must not hold
/// more than hundreds of ordinary replies.
pub(crate) const KEPT_ROWS: usize = 60_000;
/// Bytes of cleaned tool output kept in all.
pub(crate) const KEPT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// Block heights kept beyond the open chat's own, so stepping into an
/// agent's chat and back does not measure the conversation again.
const SPARE_HEIGHTS: usize = 8192;

struct Entry<V> {
    used: Cell<u64>,
    cost: usize,
    value: V,
}

/// Values worked out per transcript item, the most recently used of them:
/// at most `items` entries whose costs add up to at most `budget`. The entry
/// added last stays even when it alone is over the budget.
pub struct RecentItems<V> {
    entries: HashMap<ItemId, Entry<V>>,
    clock: Cell<u64>,
    items: usize,
    budget: usize,
    held: usize,
    cost: fn(&V) -> usize,
}

impl<V> RecentItems<V> {
    pub fn new(items: usize) -> Self {
        Self::weighed(items, usize::MAX, |_| 0)
    }

    pub fn weighed(items: usize, budget: usize, cost: fn(&V) -> usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: Cell::new(0),
            items: items.max(1),
            budget,
            held: 0,
            cost,
        }
    }

    fn now(&self) -> u64 {
        let now = self.clock.get() + 1;
        self.clock.set(now);
        now
    }

    /// The value kept for `id`, which counts as a use of it.
    pub fn get(&self, id: &ItemId) -> Option<&V> {
        let entry = self.entries.get(id)?;
        entry.used.set(self.now());
        Some(&entry.value)
    }

    pub fn insert(&mut self, id: ItemId, value: V) {
        let cost = (self.cost)(&value);
        let used = Cell::new(self.now());
        let entry = Entry { used, cost, value };
        if let Some(previous) = self.entries.insert(id, entry) {
            self.held -= previous.cost;
        }
        self.held = self.held.saturating_add(cost);
        if self.entries.len() > self.items || self.held > self.budget {
            self.drop_oldest();
        }
    }

    /// The value kept for `id`, worked out first when there is none.
    pub fn get_or_insert_with(&mut self, id: ItemId, value: impl FnOnce() -> V) -> &V {
        if !self.entries.contains_key(&id) {
            self.insert(id, value());
        }
        self.get(&id).expect("the entry added last is kept")
    }

    /// Make room for a while: down to three quarters of each limit, so a
    /// long run of new items does not sort the cache for every one of them.
    fn drop_oldest(&mut self) {
        let mut oldest: Vec<(u64, ItemId)> = self
            .entries
            .iter()
            .map(|(id, entry)| (entry.used.get(), *id))
            .collect();
        oldest.sort_unstable_by_key(|(used, _)| *used);
        // The newest entry is what the caller is about to draw.
        oldest.pop();
        let (items, budget) = (self.items - self.items / 4, self.budget - self.budget / 4);
        for (_, id) in oldest {
            if self.entries.len() <= items && self.held <= budget {
                break;
            }
            if let Some(entry) = self.entries.remove(&id) {
                self.held -= entry.cost;
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries = HashMap::new();
        self.held = 0;
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// What the kept values cost together.
    #[cfg(test)]
    pub fn held(&self) -> usize {
        self.held
    }
}

/// What every block's height depends on besides the item itself.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Measure {
    pub width: usize,
    pub generation: u64,
    pub language: crate::locale::Language,
    pub thinking: super::ThinkingMode,
    pub tool_details: bool,
    pub fold_key: Option<String>,
    /// MCP servers whose pages are off, which their rows then do not offer.
    pub apps_off: Vec<String>,
}

/// How many rows each transcript item takes, so a frame lays out a long chat
/// without drawing the parts of it that are off screen.
#[derive(Default)]
pub struct BlockHeights {
    measure: Option<Measure>,
    /// By item: what its height was measured for, and the rows it took.
    rows: HashMap<ItemId, (u64, usize)>,
}

impl BlockHeights {
    /// Start a frame drawn under `measure`, with `items` in the open chat:
    /// heights measured under another one are forgotten.
    pub(crate) fn start(&mut self, measure: Measure, items: &[haarness_protocol::Item]) {
        if self.measure.as_ref() != Some(&measure) {
            self.rows.clear();
            self.measure = Some(measure);
        }
        if self.rows.len() > items.len() + SPARE_HEIGHTS {
            let open: std::collections::HashSet<_> = items.iter().map(|item| item.id).collect();
            self.rows.retain(|id, _| open.contains(id));
            self.rows.shrink_to_fit();
        }
    }

    pub(crate) fn get(&self, id: ItemId, state: u64) -> Option<usize> {
        self.rows
            .get(&id)
            .filter(|(measured, _)| *measured == state)
            .map(|(_, rows)| *rows)
    }

    pub(crate) fn set(&mut self, id: ItemId, state: u64, rows: usize) {
        self.rows.insert(id, (state, rows));
    }

    /// The item turned out to take another height: measure it again.
    pub(crate) fn forget(&mut self, id: ItemId) {
        self.rows.remove(&id);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }
}

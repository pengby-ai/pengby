//! Memory that comes from outside Pengby: a place that keeps notes of its own
//! (an extension) and says at the start of a turn what it knows.
//!
//! It is asked on the way to the model, so nothing it does may hold a turn up
//! for long or fail it: whoever implements [`MemoryProvider`] bounds the time
//! and the size of every answer and gives nothing when it has none. What it
//! says reaches the model as the date and the memory index do, in the hidden
//! message stored with the turn (see [`crate::turn_context`]), so the prompt
//! prefix stays as it was.

use std::sync::Arc;

use async_trait::async_trait;
use haarness_protocol::ThreadId;
use parking_lot::RwLock;

use crate::turn_context::MemoryIndexes;

/// The most of a prompt a provider is asked about: past this, a longer text
/// makes no better a question.
const QUERY_BYTES: usize = 8 * 1024;

/// What a turn asks of the memory extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryQuery {
    pub thread_id: ThreadId,
    /// The person's words, cut at [`QUERY_BYTES`]; empty when the turn has
    /// none (background results, a schedule's follow-up), which asks for the
    /// index alone.
    pub text: String,
}

impl MemoryQuery {
    #[must_use]
    pub fn new(thread_id: ThreadId, text: &str) -> Self {
        let text = text.trim();
        let mut end = text.len().min(QUERY_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            thread_id,
            text: text[..end].to_owned(),
        }
    }
}

/// What the memory extensions had to say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProvidedMemory {
    /// What they hold, told to the model when it changes.
    pub index: String,
    /// What they found for this prompt, told with it.
    pub recalled: String,
}

/// See the module's description for what an implementation owes the turn.
#[async_trait]
pub trait MemoryProvider: Send + Sync {
    async fn for_turn(&self, query: &MemoryQuery) -> ProvidedMemory;
}

/// What turns are told to remember: the indexes Pengby keeps, and where to
/// ask for more. Both are replaced while chats go on; the next turn reads
/// what is there then.
#[derive(Default)]
pub(crate) struct MemoryContext {
    pub indexes: RwLock<MemoryIndexes>,
    pub provider: RwLock<Option<Arc<dyn MemoryProvider>>>,
}

impl MemoryContext {
    /// What the extensions say to a turn asking `query`; nothing without any.
    pub async fn provided(&self, query: &MemoryQuery) -> ProvidedMemory {
        let provider = self.provider.read().clone();
        match provider {
            Some(provider) => provider.for_turn(query).await,
            None => ProvidedMemory::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_prompt_is_cut_at_a_character() {
        let id = ThreadId::new();
        let query = MemoryQuery::new(id, &format!("  a{}", "é".repeat(QUERY_BYTES)));
        assert!(query.text.len() <= QUERY_BYTES && query.text.len() > QUERY_BYTES - 2);
        assert!(query.text.ends_with('é'));
        assert_eq!(MemoryQuery::new(id, " short ").text, "short");
    }
}

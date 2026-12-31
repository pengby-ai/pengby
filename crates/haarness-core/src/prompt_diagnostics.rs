//! What the log says about a chat's prompt: each compaction, what it was for
//! and what it left, and each request that read less from the provider's
//! prompt cache than the one before it should have left there. A cache that
//! is missed costs several times the tokens and shows nowhere else.
//!
//! Only sizes, counts and hashes are kept or logged, never a word of a
//! prompt. A system prompt is compared by its hash, so a log can say that it
//! changed without saying what it holds.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use haarness_protocol::{Item, ThreadId, TurnId};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};

use crate::ProviderRequest;

/// Most chats remembered at once; the one unused longest goes first.
const CAPACITY: usize = 512;
/// A read this much smaller than expected is not worth a line: providers
/// cache in blocks and leave the last, partial one out.
const TOLERANCE: u64 = 1_024;
/// The shortest time a provider keeps a cached prompt nobody reads. After a
/// longer pause a miss is to be expected.
const CACHE_LIFETIME: Duration = Duration::from_secs(5 * 60);

/// What made Pengby compact a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompactionTrigger {
    /// The chat grew past the share of the model's window set for it.
    Threshold,
    /// The provider refused a request as too long.
    Overflow,
    /// The person, or a client, asked for it.
    Manual,
}

impl CompactionTrigger {
    const fn name(self) -> &'static str {
        match self {
            Self::Threshold => "auto_threshold",
            Self::Overflow => "overflow_recovery",
            Self::Manual => "manual",
        }
    }
}

/// How much of a chat its next request carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChatSize {
    messages: usize,
    tokens: u64,
}

impl ChatSize {
    pub(crate) fn of(items: &[Item], model: &str) -> Self {
        Self {
            messages: haarness_protocol::tokens::visible_items(items).len(),
            tokens: haarness_protocol::tokens::context(
                items,
                haarness_protocol::tokens::Tokenizer::for_model(model),
            )
            .tokens,
        }
    }
}

/// The part of a request that stays the same from one to the next while the
/// provider's cache works: told apart by its hashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prefix {
    provider: String,
    model: String,
    system: String,
    tools: String,
}

impl Prefix {
    fn of(provider: &str, request: &ProviderRequest) -> Self {
        let mut tools = Sha256::new();
        for tool in &request.tools {
            for part in [
                tool.name.as_str(),
                tool.description.as_str(),
                &tool.input_schema.to_string(),
            ] {
                tools.update(part.len().to_le_bytes());
                tools.update(part);
            }
        }
        Self {
            provider: provider.to_owned(),
            model: request.model.clone(),
            system: short(&Sha256::digest(request.system.as_bytes())),
            tools: short(&tools.finalize()),
        }
    }
}

/// Enough of a hash to tell two prompts apart in a log.
fn short(hash: &[u8]) -> String {
    hash.first_chunk().map_or_else(String::new, |start| {
        format!("{:016x}", u64::from_be_bytes(*start))
    })
}

/// The tokens of one request, as the provider counted them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CacheUse {
    pub(crate) input: u64,
    pub(crate) read: u64,
    pub(crate) written: u64,
}

/// Why a request read less from the cache than the one before it left there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MissCause {
    ModelChanged,
    Compacted,
    SystemChanged,
    ToolsChanged,
    /// Nothing was sent for longer than providers promise to keep a prompt.
    Idle,
    /// The request began as the last one did: its messages differ before
    /// their end, or the provider let the entry go.
    Unexplained,
}

impl MissCause {
    const fn name(self) -> &'static str {
        match self {
            Self::ModelChanged => "model_changed",
            Self::Compacted => "compacted",
            Self::SystemChanged => "system_prompt_changed",
            Self::ToolsChanged => "tools_changed",
            Self::Idle => "idle",
            Self::Unexplained => "unexplained",
        }
    }
    /// Whether this is what is supposed to happen.
    const fn expected(self) -> bool {
        matches!(self, Self::ModelChanged | Self::Compacted | Self::Idle)
    }
}

/// Whether the parts of a prompt that a compaction must not touch are the
/// same in the first request after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Kept {
    system: bool,
    tools: bool,
}

struct Sent {
    prefix: Prefix,
    /// The tokens the provider had cached once it answered.
    cached: u64,
    at: Instant,
}

#[derive(Default)]
struct Chat {
    sent: Option<Sent>,
    /// Compacted since the last request: until one is sent, and until one
    /// is answered.
    unsent_compaction: bool,
    unread_compaction: bool,
    used: Option<Instant>,
}

/// What each chat last sent, shared by every turn of a runtime.
#[derive(Clone, Default)]
pub(crate) struct PromptDiagnostics(Arc<Mutex<HashMap<ThreadId, Chat>>>);

impl PromptDiagnostics {
    fn with<T>(&self, thread: ThreadId, note: impl FnOnce(&mut Chat) -> T) -> T {
        let mut chats = self.0.lock();
        if chats.len() >= CAPACITY && !chats.contains_key(&thread) {
            let oldest = chats
                .iter()
                .min_by_key(|(_, chat)| chat.used)
                .map(|(thread, _)| *thread);
            if let Some(oldest) = oldest {
                chats.remove(&oldest);
            }
        }
        let chat = chats.entry(thread).or_default();
        chat.used = Some(Instant::now());
        note(chat)
    }

    /// `thread` was compacted from `before` to `after`.
    pub(crate) fn compacted(
        &self,
        thread: ThreadId,
        turn: Option<TurnId>,
        trigger: CompactionTrigger,
        (provider, model): (&str, &str),
        before: ChatSize,
        after: ChatSize,
    ) {
        self.with(thread, |chat| {
            chat.unsent_compaction = true;
            chat.unread_compaction = true;
        });
        tracing::info!(
            %thread,
            turn = turn.map(|turn| tracing::field::display(turn.to_string())),
            trigger = trigger.name(),
            provider,
            model,
            messages_before = before.messages,
            messages_after = after.messages,
            tokens_before = before.tokens,
            tokens_after = after.tokens,
            "compacted a chat"
        );
    }

    /// `request` is about to go out. After a compaction it says whether the
    /// system prompt and the tools stayed byte for byte what they were, as
    /// they must for the provider to go on reading them from its cache.
    pub(crate) fn sending(
        &self,
        thread: ThreadId,
        turn: TurnId,
        provider: &str,
        request: &ProviderRequest,
    ) -> (Prefix, Option<Kept>) {
        let prefix = Prefix::of(provider, request);
        let kept = self.with(thread, |chat| {
            if !std::mem::take(&mut chat.unsent_compaction) {
                return None;
            }
            // The first request this process sends for a chat has none to
            // compare with, and one to another model never read its cache.
            let before = &chat.sent.as_ref()?.prefix;
            (before.provider == prefix.provider && before.model == prefix.model).then(|| Kept {
                system: before.system == prefix.system,
                tools: before.tools == prefix.tools,
            })
        });
        if let Some(kept) = kept {
            tracing::info!(
                %thread,
                %turn,
                provider,
                model = %prefix.model,
                system_prompt_identical = kept.system,
                tools_identical = kept.tools,
                system_prompt_hash = %prefix.system,
                tools_hash = %prefix.tools,
                "first request after a compaction"
            );
        }
        (prefix, kept)
    }

    /// The provider answered the request that began with `prefix`. Says when
    /// it read less from its cache than the last request had left there.
    pub(crate) fn answered(
        &self,
        thread: ThreadId,
        turn: TurnId,
        prefix: Prefix,
        tokens: CacheUse,
    ) -> Option<MissCause> {
        self.answered_at(Instant::now(), thread, turn, prefix, tokens)
    }

    /// [`Self::answered`] at `now`.
    fn answered_at(
        &self,
        now: Instant,
        thread: ThreadId,
        turn: TurnId,
        prefix: Prefix,
        tokens: CacheUse,
    ) -> Option<MissCause> {
        let (before, compacted) = self.with(thread, |chat| {
            let before = chat.sent.replace(Sent {
                prefix: prefix.clone(),
                cached: tokens.read.saturating_add(tokens.written),
                at: now,
            });
            (before, std::mem::take(&mut chat.unread_compaction))
        });
        let before = before?;
        if tokens.read.saturating_add(TOLERANCE) >= before.cached {
            return None;
        }
        let idle = now.saturating_duration_since(before.at);
        let was = &before.prefix;
        let cause = if was.provider != prefix.provider || was.model != prefix.model {
            MissCause::ModelChanged
        } else if was.system != prefix.system {
            MissCause::SystemChanged
        } else if was.tools != prefix.tools {
            MissCause::ToolsChanged
        } else if compacted {
            MissCause::Compacted
        } else if idle >= CACHE_LIFETIME {
            MissCause::Idle
        } else {
            MissCause::Unexplained
        };
        macro_rules! say {
            ($level:ident, $message:literal) => {
                tracing::$level!(
                    %thread,
                    %turn,
                    cause = cause.name(),
                    provider = %prefix.provider,
                    model = %prefix.model,
                    system_prompt_hash = %prefix.system,
                    previous_system_prompt_hash = %was.system,
                    tools_hash = %prefix.tools,
                    previous_tools_hash = %was.tools,
                    expected_cached_tokens = before.cached,
                    cache_read_tokens = tokens.read,
                    cache_write_tokens = tokens.written,
                    input_tokens = tokens.input,
                    seconds_since_last = idle.as_secs(),
                    $message
                )
            };
        }
        if cause.expected() {
            say!(debug, "the prompt cache was read less than before");
        } else {
            say!(info, "the prompt cache was missed");
        }
        Some(cause)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RequestParameters, ToolDefinition};
    use serde_json::json;

    fn request(model: &str, system: &str, tools: &[&str]) -> ProviderRequest {
        ProviderRequest {
            model: model.into(),
            system: system.into(),
            messages: Vec::new(),
            tools: tools
                .iter()
                .map(|name| ToolDefinition {
                    name: (*name).into(),
                    description: String::new(),
                    input_schema: json!({"type":"object"}),
                })
                .collect(),
            reasoning_effort: None,
            parameters: RequestParameters::default(),
            output_schema: None,
        }
    }

    struct Fixture {
        log: PromptDiagnostics,
        thread: ThreadId,
        /// How far past now the next round is answered.
        later: std::cell::Cell<Duration>,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                log: PromptDiagnostics::default(),
                thread: ThreadId::new(),
                later: std::cell::Cell::default(),
            }
        }
        /// A request to `provider` that read and wrote so many tokens.
        fn round(
            &self,
            provider: &str,
            request: &ProviderRequest,
            read: u64,
            written: u64,
        ) -> (Option<Kept>, Option<MissCause>) {
            let turn = TurnId::new();
            let (prefix, kept) = self.log.sending(self.thread, turn, provider, request);
            let cache = CacheUse {
                input: read + written + 10,
                read,
                written,
            };
            let now = Instant::now() + self.later.get();
            let missed = self.log.answered_at(now, self.thread, turn, prefix, cache);
            (kept, missed)
        }
        fn compact(&self) {
            let size = |messages, tokens| ChatSize { messages, tokens };
            self.log.compacted(
                self.thread,
                None,
                CompactionTrigger::Manual,
                ("p", "m"),
                size(40, 90_000),
                size(3, 4_000),
            );
        }
    }

    #[test]
    fn a_read_smaller_than_what_was_cached_names_what_changed() {
        let chat = Fixture::new();
        let usual = request("m", "system", &["read", "edit"]);
        assert_eq!(chat.round("p", &usual, 0, 20_000).1, None, "the first");
        assert_eq!(chat.round("p", &usual, 20_000, 1_000).1, None);
        // The last block a provider leaves out is no miss.
        assert_eq!(chat.round("p", &usual, 20_100, 1_000).1, None);
        assert_eq!(
            chat.round("p", &usual, 5_000, 16_000).1,
            Some(MissCause::Unexplained)
        );
        let reworded = request("m", "system, reworded", &["read", "edit"]);
        assert_eq!(
            chat.round("p", &reworded, 0, 21_000).1,
            Some(MissCause::SystemChanged)
        );
        let reordered = request("m", "system, reworded", &["edit", "read"]);
        assert_eq!(
            chat.round("p", &reordered, 0, 21_000).1,
            Some(MissCause::ToolsChanged)
        );
        let other = request("n", "system, reworded", &["edit", "read"]);
        assert_eq!(
            chat.round("p", &other, 0, 21_000).1,
            Some(MissCause::ModelChanged)
        );
        assert_eq!(
            chat.round("q", &other, 0, 21_000).1,
            Some(MissCause::ModelChanged)
        );
        chat.later.set(CACHE_LIFETIME);
        assert_eq!(chat.round("q", &other, 0, 21_000).1, Some(MissCause::Idle));
        // A provider that reports no cache at all is never missed.
        let quiet = Fixture::new();
        for _ in 0..3 {
            assert_eq!(quiet.round("p", &usual, 0, 0).1, None);
        }
    }

    #[test]
    fn a_compaction_says_whether_the_prompt_before_the_messages_stayed() {
        let chat = Fixture::new();
        let usual = request("m", "system", &["read"]);
        // Nothing was sent before it: there is nothing to compare.
        chat.compact();
        assert_eq!(chat.round("p", &usual, 0, 20_000), (None, None));
        chat.compact();
        assert_eq!(
            chat.round("p", &usual, 6_000, 1_000),
            (
                Some(Kept {
                    system: true,
                    tools: true
                }),
                Some(MissCause::Compacted)
            )
        );
        // Said once, and the next request reads what this one left.
        assert_eq!(chat.round("p", &usual, 7_000, 0), (None, None));
        chat.compact();
        let changed = request("m", "system, reworded", &["read"]);
        assert_eq!(
            chat.round("p", &changed, 0, 7_000),
            (
                Some(Kept {
                    system: false,
                    tools: true
                }),
                Some(MissCause::SystemChanged)
            )
        );
    }

    #[test]
    fn only_so_many_chats_are_remembered() {
        let log = PromptDiagnostics::default();
        let usual = request("m", "system", &[]);
        let first = ThreadId::new();
        for thread in std::iter::once(first).chain((0..CAPACITY).map(|_| ThreadId::new())) {
            log.sending(thread, TurnId::new(), "p", &usual);
        }
        assert_eq!(log.0.lock().len(), CAPACITY);
        assert!(!log.0.lock().contains_key(&first));
    }

    #[test]
    fn tools_that_only_join_alike_are_told_apart() {
        let split = |name: &str, description: &str| {
            let mut request = request("m", "s", &[name]);
            request.tools[0].description = description.into();
            Prefix::of("p", &request)
        };
        assert_ne!(split("ab", "c"), split("a", "bc"));
        assert_eq!(split("a", "bc"), split("a", "bc"));
    }
}

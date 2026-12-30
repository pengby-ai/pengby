//! Stops on their way to the server, one for each chat.
//!
//! Pressing Stop again while the first is still travelling asks for nothing
//! new, so it sends nothing. A stop leaves this list when the server answers
//! it, when it fails, or when the turn it was for ends; one that hears
//! nothing for [`STOP_RETRY`] no longer holds back the next press.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use haarness_protocol::ThreadId;

/// How long an unanswered stop keeps another from being sent.
pub(crate) const STOP_RETRY: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Sent {
    /// Tells a stop from the one that replaced it for the same chat.
    count: u64,
    chats: HashMap<ThreadId, Stop>,
}

#[derive(Clone, Copy)]
struct Stop {
    number: u64,
    at: Instant,
    /// It stops the chat's background commands too. A stop that does not
    /// cannot stand in for one that does.
    everything: bool,
}

/// The stops in flight, shared with the requests that carry them.
#[derive(Clone, Default)]
pub struct Stops(Arc<Mutex<Sent>>);

impl Stops {
    fn sent(&self) -> MutexGuard<'_, Sent> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take the right to stop `chat` at `now`, or `None` while a stop that
    /// asks for as much is still in flight. What is returned goes with the
    /// request and is dropped once it is over.
    pub(crate) fn begin(
        &self,
        chat: ThreadId,
        everything: bool,
        now: Instant,
    ) -> Option<StopInFlight> {
        let mut sent = self.sent();
        sent.chats
            .retain(|_, stop| now.saturating_duration_since(stop.at) < STOP_RETRY);
        if sent
            .chats
            .get(&chat)
            .is_some_and(|stop| stop.everything || !everything)
        {
            return None;
        }
        sent.count += 1;
        let number = sent.count;
        sent.chats.insert(
            chat,
            Stop {
                number,
                at: now,
                everything,
            },
        );
        Some(StopInFlight {
            stops: self.clone(),
            chat,
            number,
        })
    }

    /// `chat`'s turn is over, so a stop still in flight has nothing left to
    /// stop: the next turn's Stop goes out at once.
    pub(crate) fn turn_ended(&self, chat: ThreadId) {
        self.sent().chats.remove(&chat);
    }

    #[cfg(test)]
    pub(crate) fn in_flight(&self) -> usize {
        self.sent().chats.len()
    }
}

/// One stop request under way. Dropping it, however the request went, lets
/// the chat be stopped again; a newer stop of the same chat is left alone.
pub(crate) struct StopInFlight {
    stops: Stops,
    chat: ThreadId,
    number: u64,
}

impl Drop for StopInFlight {
    fn drop(&mut self) {
        let mut sent = self.stops.sent();
        if sent
            .chats
            .get(&self.chat)
            .is_some_and(|stop| stop.number == self.number)
        {
            sent.chats.remove(&self.chat);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_has_one_stop_in_flight_and_other_chats_are_free() {
        let stops = Stops::default();
        let (here, there) = (ThreadId::new(), ThreadId::new());
        let now = Instant::now();
        let first = stops.begin(here, false, now).expect("nothing in flight");
        assert!(stops.begin(here, false, now).is_none());
        let other = stops.begin(there, false, now).expect("another chat");
        drop(first);
        assert!(stops.begin(there, false, now).is_none(), "still in flight");
        assert!(stops.begin(here, false, now).is_some(), "answered");
        drop(other);
        assert_eq!(stops.in_flight(), 0);
    }

    #[test]
    fn an_unanswered_stop_can_be_sent_again_after_five_seconds() {
        let stops = Stops::default();
        let chat = ThreadId::new();
        let sent = Instant::now();
        let stalled = stops.begin(chat, false, sent).unwrap();
        let almost = sent + Duration::from_millis(4_999);
        assert!(stops.begin(chat, false, almost).is_none());
        let retry = stops.begin(chat, false, sent + STOP_RETRY).unwrap();
        // The stalled one answering late does not free the retry's place.
        drop(stalled);
        assert!(stops.begin(chat, false, sent + STOP_RETRY).is_none());
        drop(retry);
        assert_eq!(stops.in_flight(), 0);
    }

    #[test]
    fn the_end_of_the_turn_and_a_wider_stop_do_not_wait() {
        let stops = Stops::default();
        let chat = ThreadId::new();
        let now = Instant::now();
        let turn = stops.begin(chat, false, now).unwrap();
        stops.turn_ended(chat);
        let next = stops.begin(chat, false, now).expect("a new turn");
        drop(turn);
        assert_eq!(stops.in_flight(), 1, "the new turn's stop is kept");
        // Stopping the commands in the background too asks for more.
        let wider = stops.begin(chat, true, now).expect("asks for more");
        assert!(stops.begin(chat, true, now).is_none());
        assert!(stops.begin(chat, false, now).is_none(), "already covered");
        drop(next);
        assert_eq!(stops.in_flight(), 1);
        drop(wider);
        assert_eq!(stops.in_flight(), 0);
    }

    #[test]
    fn stalled_stops_of_many_chats_are_not_kept() {
        let stops = Stops::default();
        let start = Instant::now();
        for _ in 0..500 {
            std::mem::forget(stops.begin(ThreadId::new(), false, start));
        }
        assert_eq!(stops.in_flight(), 500);
        let _last = stops.begin(ThreadId::new(), false, start + STOP_RETRY);
        assert_eq!(stops.in_flight(), 1);
    }
}

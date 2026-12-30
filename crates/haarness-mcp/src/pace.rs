//! When a server is asked again: how long after its connection was lost,
//! and not before the time it named itself.

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use http::{HeaderMap, StatusCode, header};
use parking_lot::Mutex;
use rand::Rng as _;

/// The wait before the first try to get a lost connection back; each try
/// after it waits twice as long.
const FIRST_WAIT: Duration = Duration::from_secs(1);
/// The longest wait between the first [`QUICK_TRIES`] tries.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// How many tries in a row, none of which led to a connection that held, go
/// by [`FIRST_WAIT`] and [`LONGEST_WAIT`]. Each after them waits
/// [`COOLDOWN`]: the server is not coming back by being asked often.
const QUICK_TRIES: u32 = 8;
const COOLDOWN: Duration = Duration::from_secs(5 * 60);
/// A connection that lasted this long was a working one: the next loss
/// starts from [`FIRST_WAIT`] again.
pub(super) const HELD: Duration = Duration::from_secs(60);
/// The most a server's own `Retry-After` is followed for. One that says a
/// day would look like a server that never comes back.
const LONGEST_ASKED: Duration = Duration::from_secs(60 * 60);
/// How long a request may wait for the time a server named, rather than
/// fail at once saying when that is.
pub(super) const WORTH_WAITING: Duration = Duration::from_secs(5);

/// How often a server's connection was lost lately.
#[derive(Clone, Copy, Default)]
pub(super) struct Losses {
    /// The tries to get it back since it last held.
    tries: u32,
    connected: Option<Instant>,
    /// Clients were told it is down since it last connected.
    pub told: bool,
}

impl Losses {
    pub fn connected(&mut self) {
        self.connected = Some(Instant::now());
        self.told = false;
    }

    /// Whether tries to get the connection back go on.
    pub fn trying(&self) -> bool {
        self.tries > 0
    }

    /// The wait before the next try, now that the connection was lost or a
    /// try failed.
    pub fn next_wait(&mut self) -> Duration {
        self.next_wait_with(rand::rng().random_range(0.8..1.2))
    }

    fn next_wait_with(&mut self, jitter: f64) -> Duration {
        if self
            .connected
            .take()
            .is_some_and(|since| since.elapsed() >= HELD)
        {
            self.tries = 0;
        }
        let wait = if self.tries < QUICK_TRIES {
            FIRST_WAIT.saturating_mul(1 << self.tries).min(LONGEST_WAIT)
        } else {
            COOLDOWN
        };
        self.tries = self.tries.saturating_add(1);
        // Several servers lost at once (a laptop that slept, a gateway that
        // restarted) do not all ask again in the same moment.
        wait.mul_f64(jitter)
    }
}

/// Until when a remote server asked for no requests, shared by the
/// connections made to it one after the other.
#[derive(Clone, Default)]
pub(super) struct Pause(Arc<Mutex<Paused>>);

#[derive(Default)]
struct Paused {
    until: Option<Instant>,
    /// Refusals in a row that named no time.
    unnamed: u32,
}

impl Pause {
    /// Note a server's answer: a 429 or 503 pauses it for as long as its
    /// `Retry-After` says, or a little longer each time when it says
    /// nothing. Whether it was such an answer.
    pub fn note(&self, status: StatusCode, headers: &HeaderMap) -> bool {
        let mut paused = self.0.lock();
        if !matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            if status.is_success() {
                paused.unnamed = 0;
            }
            return false;
        }
        let wait = retry_after(headers, SystemTime::now()).unwrap_or_else(|| {
            let wait = FIRST_WAIT
                .saturating_mul(1 << paused.unnamed.min(6))
                .min(LONGEST_WAIT);
            paused.unnamed = paused.unnamed.saturating_add(1);
            wait
        });
        let until = Instant::now() + wait.min(LONGEST_ASKED);
        // A request sent before the pause may be refused after it began.
        paused.until = paused.until.max(Some(until));
        true
    }

    /// How long the server still wants no requests.
    pub fn left(&self) -> Option<Duration> {
        let mut paused = self.0.lock();
        let left = paused.until?.checked_duration_since(Instant::now());
        if left.is_none_or(|left| left.is_zero()) {
            paused.until = None;
            return None;
        }
        left
    }

    /// Forget it: a person asked for the server now.
    pub fn end(&self) {
        *self.0.lock() = Paused::default();
    }
}

/// The wait a `Retry-After` header asks for: seconds, or the moment to
/// come back at, read against the server's own clock (its `Date`) when it
/// gives one, since the two computers' clocks may differ.
fn retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    let text = |name| headers.get(name)?.to_str().ok().map(str::trim);
    let value = text(header::RETRY_AFTER)?;
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let at = httpdate::parse_http_date(value).ok()?;
    let from = text(header::DATE)
        .and_then(|date| httpdate::parse_http_date(date).ok())
        .unwrap_or(now);
    Some(at.duration_since(from).unwrap_or_default())
}

/// `wait` as a person reads it: whole seconds, rounded up, or minutes.
pub(super) fn describe_wait(wait: Duration) -> String {
    let seconds = wait.as_millis().div_ceil(1000).max(1);
    if seconds >= 120 {
        format!("{} min", seconds.div_ceil(60))
    } else {
        format!("{seconds} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tries_wait_longer_each_time_then_cool_down_until_a_connection_holds() {
        let mut losses = Losses::default();
        losses.connected();
        let waits: Vec<u64> = (0..11)
            .map(|_| losses.next_wait_with(1.0).as_secs())
            .collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 300, 300, 300]);
        // Connecting for a moment changes nothing.
        losses.connected();
        assert_eq!(losses.next_wait_with(1.0).as_secs(), 300);
        // One that held starts over.
        losses.connected = Instant::now().checked_sub(HELD);
        assert!(losses.connected.is_some());
        assert_eq!(losses.next_wait_with(1.0).as_secs(), 1);
    }

    #[test]
    fn waits_vary_so_servers_lost_together_do_not_return_together() {
        let waits: std::collections::HashSet<Duration> =
            (0..20).map(|_| Losses::default().next_wait()).collect();
        assert!(waits.len() > 1);
        assert!(
            waits
                .iter()
                .all(|wait| (800..=1200).contains(&wait.as_millis()))
        );
    }

    fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(name, value)| (name.clone(), value.parse().unwrap()))
            .collect()
    }

    #[test]
    fn retry_after_is_read_as_seconds_or_as_a_date() {
        let now = httpdate::parse_http_date("Wed, 21 Oct 2026 07:28:00 GMT").unwrap();
        let wait = |pairs: &[(header::HeaderName, &str)]| retry_after(&headers(pairs), now);
        let later = "Wed, 21 Oct 2026 07:28:45 GMT";
        assert_eq!(
            wait(&[(header::RETRY_AFTER, " 17 ")]),
            Some(Duration::from_secs(17))
        );
        assert_eq!(
            wait(&[(header::RETRY_AFTER, later)]),
            Some(Duration::from_secs(45))
        );
        // Against the server's clock, when it says what it is.
        assert_eq!(
            wait(&[
                (header::RETRY_AFTER, later),
                (header::DATE, "Wed, 21 Oct 2026 07:28:40 GMT")
            ]),
            Some(Duration::from_secs(5))
        );
        // A moment gone by asks for no wait; nonsense asks for nothing.
        assert_eq!(
            wait(&[(header::RETRY_AFTER, "Wed, 21 Oct 2020 07:28:00 GMT")]),
            Some(Duration::ZERO)
        );
        assert_eq!(wait(&[(header::RETRY_AFTER, "soon")]), None);
        assert_eq!(wait(&[]), None);
    }

    #[test]
    fn only_a_busy_answer_pauses_a_server_and_never_for_a_day() {
        let pause = Pause::default();
        let day = headers(&[(header::RETRY_AFTER, "86400")]);
        assert!(!pause.note(StatusCode::INTERNAL_SERVER_ERROR, &day));
        assert_eq!(pause.left(), None);
        assert!(pause.note(StatusCode::TOO_MANY_REQUESTS, &day));
        assert!(pause.left().unwrap() <= LONGEST_ASKED);
        // A shorter one meanwhile does not cut it short.
        assert!(pause.note(
            StatusCode::SERVICE_UNAVAILABLE,
            &headers(&[(header::RETRY_AFTER, "1")])
        ));
        assert!(pause.left().unwrap() > Duration::from_secs(3000));
        pause.end();
        assert_eq!(pause.left(), None);
        // Without a time it grows, from a second.
        pause.note(StatusCode::TOO_MANY_REQUESTS, &HeaderMap::new());
        assert!(pause.left().unwrap() <= Duration::from_secs(1));
        pause.note(StatusCode::TOO_MANY_REQUESTS, &HeaderMap::new());
        assert!(pause.left().unwrap() > Duration::from_secs(1));
    }

    #[test]
    fn a_wait_reads_in_seconds_or_minutes() {
        assert_eq!(describe_wait(Duration::from_millis(1200)), "2 s");
        assert_eq!(describe_wait(Duration::ZERO), "1 s");
        assert_eq!(describe_wait(Duration::from_secs(290)), "5 min");
    }
}

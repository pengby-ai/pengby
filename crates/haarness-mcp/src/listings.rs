//! What a server last listed (its resources, resource templates and
//! prompts), kept for a moment. An `@` menu, a prompt list and the model's
//! own tools each ask for the same lists, often several times within a few
//! seconds and from several clients at once; without this every one of them
//! is a request, paged, to the server.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use haarness_core::CoreResult;
use serde_json::Value;

/// How long a listing is given again without asking. Short, for the servers
/// that change what they list and do not say so.
const KEPT_FOR: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Resources,
    ResourceTemplates,
    Prompts,
}

/// The listings of one connection. A new connection begins with none.
#[derive(Default)]
pub(super) struct Listings([Listing; 3]);

#[derive(Default)]
struct Listing {
    /// Held by the one that asks the server; the others wait for its answer.
    asking: tokio::sync::Mutex<()>,
    kept: parking_lot::Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    /// How often the server said the list changed.
    changes: u64,
    values: Option<(Instant, Vec<Value>)>,
}

impl Listing {
    fn fresh(&self) -> Option<Vec<Value>> {
        self.kept
            .lock()
            .values
            .as_ref()
            .filter(|(listed, _)| listed.elapsed() < KEPT_FOR)
            .map(|(_, values)| values.clone())
    }
}

impl Listings {
    fn of(&self, kind: Kind) -> &Listing {
        &self.0[kind as usize]
    }

    /// The list of `kind`, kept or asked for with `ask`. A failure is never
    /// kept, and neither is a list the server said changed while it was
    /// being sent.
    pub async fn get<F, Fut>(&self, kind: Kind, ask: F) -> CoreResult<Vec<Value>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = CoreResult<Vec<Value>>>,
    {
        let listing = self.of(kind);
        let _asking = listing.asking.lock().await;
        if let Some(values) = listing.fresh() {
            return Ok(values);
        }
        let changes = listing.kept.lock().changes;
        let values = ask().await?;
        let mut kept = listing.kept.lock();
        if kept.changes == changes {
            kept.values = Some((Instant::now(), values.clone()));
        }
        Ok(values)
    }

    /// The server said its list of `kind` changed.
    pub fn changed(&self, kind: Kind) {
        let mut kept = self.of(kind).kept.lock();
        kept.changes += 1;
        kept.values = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_core::CoreError;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[tokio::test]
    async fn a_list_is_asked_for_once_until_the_server_says_it_changed() {
        let listings = Listings::default();
        let asked = AtomicU64::new(0);
        let ask = || async {
            let count = asked.fetch_add(1, Ordering::SeqCst) + 1;
            tokio::task::yield_now().await;
            Ok(vec![Value::from(count)])
        };
        let (first, second) = tokio::join!(
            listings.get(Kind::Resources, ask),
            listings.get(Kind::Resources, ask)
        );
        assert_eq!(first.unwrap(), second.unwrap());
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // Each kind is a list of its own.
        listings.get(Kind::Prompts, ask).await.unwrap();
        listings.changed(Kind::Prompts);
        assert_eq!(listings.get(Kind::Resources, ask).await.unwrap(), [1]);
        listings.changed(Kind::Resources);
        assert_eq!(listings.get(Kind::Resources, ask).await.unwrap(), [3]);
    }

    #[tokio::test]
    async fn a_failure_or_a_list_that_changed_on_its_way_is_not_kept() {
        let listings = Listings::default();
        let failed = listings
            .get(Kind::Resources, || async {
                Err(CoreError::Tool("away".into()))
            })
            .await;
        assert!(failed.is_err());
        let overtaken = listings
            .get(Kind::Resources, || async {
                listings.changed(Kind::Resources);
                Ok(vec![Value::from("old")])
            })
            .await;
        assert_eq!(overtaken.unwrap(), ["old"]);
        let now = listings
            .get(Kind::Resources, || async { Ok(vec![Value::from("new")]) })
            .await;
        assert_eq!(now.unwrap(), ["new"]);
    }
}

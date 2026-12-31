//! Which part of Pengby a request comes from, by its headers.
use axum::http::HeaderMap;
use haarness_protocol::ClientSurface;

/// The surface the client names under either of the header's names, if it
/// names one this version knows.
pub(crate) fn named(headers: &HeaderMap) -> Option<ClientSurface> {
    [ClientSurface::HEADER, ClientSurface::LEGACY_HEADER]
        .into_iter()
        .find_map(|name| ClientSurface::parse(headers.get(name)?.to_str().ok()?))
}

/// The surface a request counts under: the one its client names; without
/// one, a published chat's visitor is remote and anyone else a program that
/// calls the server itself.
pub(crate) fn of(headers: &HeaderMap) -> ClientSurface {
    named(headers).unwrap_or_else(|| {
        if crate::remote_scope::root(headers).is_some() {
            ClientSurface::Remote
        } else {
            ClientSurface::Api
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_counts_under_what_its_client_names_or_how_it_came() {
        let chat = uuid::Uuid::now_v7().to_string();
        let scope = crate::remote_scope::HEADERS[0];
        for (headers, expected) in [
            (vec![], ClientSurface::Api),
            (
                vec![("x-pengby-surface", "desktop")],
                ClientSurface::Desktop,
            ),
            (vec![("x-haarness-surface", "TUI")], ClientSurface::Tui),
            (
                vec![("x-pengby-surface", "cli"), ("x-haarness-surface", "tui")],
                ClientSurface::Cli,
            ),
            // A word this version does not know says nothing.
            (
                vec![("x-pengby-surface", "watch"), ("x-haarness-surface", "tui")],
                ClientSurface::Tui,
            ),
            (vec![("x-pengby-surface", "watch")], ClientSurface::Api),
            (vec![("x-pengby-surface", "unknown")], ClientSurface::Api),
            (vec![("x-pengby-surface", "")], ClientSurface::Api),
            (vec![(scope, chat.as_str())], ClientSurface::Remote),
            (
                vec![(scope, chat.as_str()), ("x-pengby-surface", "unknown")],
                ClientSurface::Remote,
            ),
            (
                vec![(scope, chat.as_str()), ("x-pengby-surface", "desktop")],
                ClientSurface::Desktop,
            ),
        ] {
            let mut map = HeaderMap::new();
            for (name, value) in &headers {
                map.insert(
                    axum::http::HeaderName::from_static(name),
                    value.parse().unwrap(),
                );
            }
            assert_eq!(of(&map), expected, "{headers:?}");
        }
    }
}

//! Which part of Pengby a request comes from.
use crate::brand::headers::SURFACE;
use serde::{Deserialize, Serialize};

/// The part of Pengby that started a turn, for the daily usage counts
/// (docs/USAGE-STATISTICS.md). Clients name theirs in the
/// [`ClientSurface::HEADER`] header; it changes nothing about the turn.
/// Pengby Cloud takes these same words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientSurface {
    Desktop,
    /// The terminal UI.
    Tui,
    /// `pengby run` and the other commands that end by themselves.
    Cli,
    /// An editor over ACP.
    Editor,
    /// A schedule's run.
    Schedule,
    /// A phone, a browser or another computer through the relay.
    Remote,
    /// A program that calls the server itself, the SDKs among them.
    Api,
    /// Not recorded, or a word this version does not know.
    #[serde(other)]
    Unknown,
}

impl ClientSurface {
    pub const HEADER: &str = SURFACE[0];
    /// The header's former name.
    pub const LEGACY_HEADER: &str = SURFACE[1];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Tui => "tui",
            Self::Cli => "cli",
            Self::Editor => "editor",
            Self::Schedule => "schedule",
            Self::Remote => "remote",
            Self::Api => "api",
            Self::Unknown => "unknown",
        }
    }

    /// The surface `value` names. `None` for anything else, `unknown`
    /// included: it says no more than saying nothing.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        [
            Self::Desktop,
            Self::Tui,
            Self::Cli,
            Self::Editor,
            Self::Schedule,
            Self::Remote,
            Self::Api,
        ]
        .into_iter()
        .find(|surface| surface.as_str().eq_ignore_ascii_case(value))
    }
}

#[cfg(test)]
mod tests {
    use super::ClientSurface;
    use crate::{
        ExecuteCommandRequest, OpenApi as _, PendingInput, QueueInputRequest, StartTurnRequest,
    };
    use serde_json::{Value, json};

    #[test]
    fn a_surface_is_one_word_everywhere() {
        for (surface, word) in [
            (ClientSurface::Desktop, "desktop"),
            (ClientSurface::Tui, "tui"),
            (ClientSurface::Cli, "cli"),
            (ClientSurface::Editor, "editor"),
            (ClientSurface::Schedule, "schedule"),
            (ClientSurface::Remote, "remote"),
            (ClientSurface::Api, "api"),
        ] {
            assert_eq!(surface.as_str(), word);
            assert_eq!(serde_json::to_value(surface).unwrap(), json!(word));
            assert_eq!(
                serde_json::from_value::<ClientSurface>(json!(word)).unwrap(),
                surface
            );
            assert_eq!(ClientSurface::parse(word), Some(surface));
            assert_eq!(
                ClientSurface::parse(&format!(" {} ", word.to_uppercase())),
                Some(surface)
            );
        }
        // A later version's word reads as unknown, and names nothing.
        assert_eq!(
            serde_json::from_value::<ClientSurface>(json!("watch")).unwrap(),
            ClientSurface::Unknown
        );
        for word in ["", " ", "watch", "unknown", "desktop,tui"] {
            assert_eq!(ClientSurface::parse(word), None, "{word:?}");
        }
        assert_eq!(ClientSurface::HEADER, "x-pengby-surface");
        assert_eq!(ClientSurface::LEGACY_HEADER, "x-haarness-surface");
    }

    /// The header alone says it: no body carries it, in or out, and the
    /// published schema does not name it.
    #[test]
    fn no_request_body_carries_the_surface() {
        let surface = Some(ClientSurface::Desktop);
        let sent = [
            serde_json::to_value(StartTurnRequest {
                surface,
                ..Default::default()
            }),
            serde_json::to_value(QueueInputRequest {
                surface,
                ..Default::default()
            }),
            serde_json::to_value(ExecuteCommandRequest {
                surface,
                ..Default::default()
            }),
            serde_json::to_value(PendingInput {
                surface,
                ..Default::default()
            }),
        ];
        for body in sent {
            assert_eq!(body.unwrap().get("surface"), None);
        }
        let mut body = serde_json::to_value(StartTurnRequest::default()).unwrap();
        body["surface"] = json!("desktop");
        let read: StartTurnRequest = serde_json::from_value(body).unwrap();
        assert_eq!(read.surface, None);

        let schema: Value = serde_json::to_value(crate::ApiDoc::openapi()).unwrap();
        let schemas = &schema["components"]["schemas"];
        assert!(schemas["StartTurnRequest"]["properties"]["text"].is_object());
        for name in [
            "StartTurnRequest",
            "QueueInputRequest",
            "ExecuteCommandRequest",
            "PendingInput",
        ] {
            assert_eq!(schemas[name]["properties"].get("surface"), None, "{name}");
        }
        assert_eq!(schemas.get("ClientSurface"), None);
    }
}

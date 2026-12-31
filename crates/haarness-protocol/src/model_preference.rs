//! The model the person last picked on this computer, kept by the server so
//! that every client of it, a phone among them, starts from the same one.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// `GET /v1/info` says which model a new chat gets here (`selectedProvider`
/// and `selectedModel`), and `/v1/preferences/model` keeps the one picked.
pub const SELECTED_MODEL_CAPABILITY: &str = "selected-model.v1";

/// The most characters a provider's id may have in a [`ModelPreference`].
pub const PROVIDER_ID_LIMIT: usize = 128;
/// The most characters a model's id may have in a [`ModelPreference`].
pub const MODEL_ID_LIMIT: usize = 512;

/// A model of a provider, as `GET /v1/providers` lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelPreference {
    pub provider: String,
    pub model: String,
}

impl ModelPreference {
    /// The preference as it is kept: without space around the ids, and the
    /// provider under the id it is stored by. Otherwise what is wrong with it.
    pub fn checked(&self) -> Result<Self, String> {
        let id = |name: &str, value: &str, limit: usize| {
            // Before trimming, which takes a line break at either end away.
            if value.chars().any(char::is_control) {
                return Err(format!("{name} must not contain control characters"));
            }
            let value = value.trim();
            if value.is_empty() {
                return Err(format!("{name} must not be empty"));
            }
            if value.chars().count() > limit {
                return Err(format!("{name} can have at most {limit} characters"));
            }
            Ok(value.to_owned())
        };
        let provider = id("provider", &self.provider, PROVIDER_ID_LIMIT)?;
        Ok(Self {
            provider: crate::provider_storage_id(&provider).to_owned(),
            model: id("model", &self.model, MODEL_ID_LIMIT)?,
        })
    }
}

/// The model kept on this computer; `preference` is null until one is picked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelPreferenceResponse {
    #[serde(default)]
    pub preference: Option<ModelPreference>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(provider: &str, model: &str) -> Result<(String, String), String> {
        ModelPreference {
            provider: provider.into(),
            model: model.into(),
        }
        .checked()
        .map(|kept| (kept.provider, kept.model))
    }

    #[test]
    fn a_preference_is_kept_trimmed_and_under_the_stored_provider_id() {
        assert_eq!(
            checked(" openai ", " gpt-6.1-sol "),
            Ok(("openai".into(), "gpt-6.1-sol".into()))
        );
        assert_eq!(
            checked("pengby-cloud", "openai/gpt-6.1-sol"),
            Ok(("haarness".into(), "openai/gpt-6.1-sol".into()))
        );
    }

    #[test]
    fn empty_long_and_control_values_are_refused() {
        for (provider, model) in [
            ("", "m"),
            ("  ", "m"),
            ("p", ""),
            ("p", " "),
            ("p\n", "m"),
            ("p", "a\u{0}b"),
            ("p", "\u{1b}[31m"),
        ] {
            assert!(checked(provider, model).is_err(), "{provider:?} {model:?}");
        }
        let long = "x".repeat(MODEL_ID_LIMIT);
        assert!(checked("p", &long).is_ok());
        assert!(checked("p", &(long + "x")).is_err());
        assert!(checked(&"p".repeat(PROVIDER_ID_LIMIT + 1), "m").is_err());
    }
}

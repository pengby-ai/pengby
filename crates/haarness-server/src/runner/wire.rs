//! The runner's own answers, read into what clients are shown.
//!
//! Each is read field by field: one the runner leaves out, renames or adds
//! costs that field, never the whole answer.

use haarness_protocol::{
    RunnerCapabilities, RunnerCatalogEntry, RunnerClusterSummary, RunnerDownload, RunnerEngine,
    RunnerEngineInfo, RunnerHardwareSummary, RunnerInstalledModel, RunnerPeer, RunnerStatus,
    model_display_name,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::HashSet;

/// The rows of `answer`: a list, or an object with the list under `name`.
pub(super) fn list<'a>(answer: &'a Value, name: &str) -> &'a [Value] {
    answer
        .as_array()
        .or_else(|| answer[name].as_array())
        .map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> String {
    haarness_protocol::without_escapes(value.as_str().unwrap_or_default())
        .trim()
        .to_owned()
}

fn some_text(value: &Value) -> Option<String> {
    Some(text(value)).filter(|text| !text.is_empty())
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

fn small_number(value: &Value) -> u32 {
    u32::try_from(number(value)).unwrap_or(u32::MAX)
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(some_text)
        .collect()
}

/// A word the runner uses, as ours; none for one Pengby does not know.
fn word<T: DeserializeOwned>(value: &Value) -> Option<T> {
    serde_json::from_value(value.clone()).ok()
}

/// The models in memory, as `/api/v1/status` lists them.
fn loaded(state: &Value) -> &[Value] {
    list(&state["loaded_models"], "models")
}

pub(super) fn add_state(status: &mut RunnerStatus, state: &Value) {
    status.version = some_text(&state["version"]);
    status.engine = word(&state["engine_choice"]).or_else(|| word(&state["engine"]));
    status.engines = list(&state["engines"], "engines")
        .iter()
        .filter_map(|engine| {
            Some(RunnerEngineInfo {
                engine: word(&engine["kind"])?,
                available: engine["available"].as_bool().unwrap_or_default(),
                detail: text(&engine["detail"]),
            })
        })
        .collect();
    status.loaded_models = loaded(state)
        .iter()
        .filter_map(|model| some_text(&model["id"]))
        .collect();
}

pub(super) fn hardware(profile: &Value) -> Option<RunnerHardwareSummary> {
    let memory = &profile["memory"];
    let gpus = list(&profile["gpus"], "gpus");
    let summary = RunnerHardwareSummary {
        os: text(&profile["os"]),
        arch: text(&profile["arch"]),
        chip: text(&profile["cpu"]["brand"]),
        gpus: gpus
            .iter()
            .filter_map(|gpu| some_text(&gpu["name"]))
            .collect(),
        memory_bytes: number(&memory["total_bytes"]),
        available_memory_bytes: number(&memory["available_bytes"]),
        gpu_memory_bytes: gpus
            .iter()
            .map(|gpu| number(&gpu["memory_total_bytes"]))
            .fold(0, u64::saturating_add),
        unified_memory: memory["unified"].as_bool().unwrap_or_default(),
    };
    (summary != RunnerHardwareSummary::default()).then_some(summary)
}

fn capabilities(entry: &Value) -> RunnerCapabilities {
    let able = |what: &str| {
        entry["capabilities"][what]
            .as_bool()
            .or_else(|| entry[format!("supports_{what}")].as_bool())
            .unwrap_or_default()
    };
    RunnerCapabilities {
        tools: able("tools"),
        reasoning: able("reasoning"),
        vision: able("vision"),
        embeddings: able("embeddings"),
    }
}

/// The files the runner would download here: those of the engine it
/// recommends, else the first it lists.
fn variant_here(entry: &Value, engine: Option<RunnerEngine>) -> &Value {
    let variants = list(&entry["variants"], "variants");
    let format = match engine {
        Some(RunnerEngine::Mlx) => "mlx",
        _ => "gguf",
    };
    variants
        .iter()
        .find(|variant| variant["format"] == format)
        .or_else(|| variants.first())
        // One without variants says it of itself.
        .unwrap_or(entry)
}

fn size(files: &Value) -> u64 {
    ["total_bytes", "size_bytes"]
        .iter()
        .map(|name| number(&files[*name]))
        .find(|bytes| *bytes > 0)
        .unwrap_or_default()
}

fn name(entry: &Value, id: &str) -> String {
    model_display_name(id, some_text(&entry["name"]).as_deref())
}

pub(super) fn catalog_entry(
    row: &Value,
    installed: &HashSet<String>,
) -> Option<RunnerCatalogEntry> {
    // The model beside its fit, or the fit among the model's own fields.
    let model = if row["model"].is_object() {
        &row["model"]
    } else {
        row
    };
    let id = some_text(&model["id"])?;
    let fit = &row["fit"];
    let engine = word(&fit["recommended_engine"]);
    let files = variant_here(model, engine);
    Some(RunnerCatalogEntry {
        name: name(model, &id),
        family: text(&model["family"]),
        tier: text(&model["tier"]),
        capabilities: capabilities(model),
        parameters: number(&model["parameters"]),
        context_length: model["context_length"].as_u64(),
        license: text(&model["license"]),
        format: text(&files["format"]),
        quantization: text(&files["quantization"]),
        size_bytes: size(files),
        fit: word(if fit.is_object() {
            &fit["verdict"]
        } else {
            fit
        })
        .unwrap_or_default(),
        fit_detail: some_text(&fit["explanation"]),
        installed: row["installed"].as_bool() == Some(true) || installed.contains(&id),
        id,
    })
}

/// What `entry` is in memory as. A model can be on the disk in two formats
/// under one id, with one of them loaded, so what the entry says of itself
/// counts before the list of loaded ids.
fn in_memory<'a>(entry: &'a Value, state: &'a Value) -> Option<&'a Value> {
    match entry.get("loaded") {
        Some(own @ Value::Object(_)) => Some(own),
        Some(Value::Null | Value::Bool(false)) => None,
        _ => loaded(state)
            .iter()
            .find(|model| model["id"] == entry["id"]),
    }
}

pub(super) fn installed_model(entry: &Value, state: &Value) -> Option<RunnerInstalledModel> {
    let id = some_text(&entry["id"])?;
    let in_memory = in_memory(entry, state);
    let format = text(&entry["format"]);
    Some(RunnerInstalledModel {
        name: name(entry, &id),
        engine: in_memory
            .and_then(|model| word(&model["engine"]))
            .or_else(|| word(&entry["engine"]))
            .or(match format.as_str() {
                "mlx" => Some(RunnerEngine::Mlx),
                "gguf" => Some(RunnerEngine::Ggml),
                _ => None,
            }),
        format,
        quantization: text(&entry["quantization"]),
        size_bytes: size(entry),
        context_length: entry["context_length"].as_u64(),
        capabilities: capabilities(entry),
        loaded: in_memory.is_some() || entry["loaded"].as_bool() == Some(true),
        memory_bytes: in_memory.map_or(0, |model| number(&model["memory_bytes"])),
        id,
    })
}

pub(super) fn download(row: &Value) -> Option<RunnerDownload> {
    let model = some_text(&row["model_id"]).or_else(|| some_text(&row["model"]))?;
    Some(RunnerDownload {
        id: some_text(&row["id"])?,
        model,
        state: word(&row["state"]).unwrap_or_default(),
        total_bytes: number(&row["total_bytes"]),
        downloaded_bytes: number(&row["downloaded_bytes"]),
        bytes_per_second: row["bytes_per_second"].as_f64().unwrap_or_default(),
        error: some_text(&row["error"]),
    })
}

/// The paired computers. The PIN of a pairing under way stays behind.
pub(super) fn cluster(state: &Value) -> RunnerClusterSummary {
    RunnerClusterSummary {
        running: true,
        enabled: state["enabled"].as_bool().unwrap_or_default(),
        node_name: text(&state["node_name"]),
        peers: list(&state["peers"], "peers")
            .iter()
            .filter_map(|peer| {
                let id = some_text(&peer["node_id"])?;
                Some(RunnerPeer {
                    name: some_text(&peer["name"]).unwrap_or_else(|| id.clone()),
                    address: text(&peer["address"]),
                    health: word(&peer["health"]).unwrap_or_default(),
                    free_memory_bytes: number(&peer["free_memory_bytes"]),
                    total_memory_bytes: number(&peer["total_memory_bytes"]),
                    loaded_models: texts(&peer["loaded_models"]),
                    active_requests: small_number(&peer["active_requests"]),
                    id,
                })
            })
            .collect(),
        nearby: u32::try_from(
            list(&state["discovered"], "discovered")
                .iter()
                .filter(|node| node["paired"].as_bool() != Some(true))
                .count(),
        )
        .unwrap_or(u32::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_protocol::RunnerFit;
    use serde_json::json;

    fn entry() -> Value {
        json!({
            "id": "qwen3:0.6b", "name": "Qwen3 0.6B", "family": "qwen3", "tier": "fast",
            "capabilities": {"tools": true, "reasoning": true},
            "parameters": 596_049_920, "context_length": 40_960, "license": "apache-2.0",
            "variants": [
                {"format": "gguf", "quantization": "Q8_0", "total_bytes": 639_446_688},
                {"format": "mlx", "quantization": "4bit", "total_bytes": 351_384_491},
            ],
        })
    }

    #[test]
    fn a_catalog_model_shows_the_files_this_computer_would_get() {
        let fit = |engine: &str| {
            json!({
                "verdict": "fits_fast", "explanation": "Runs on the GPU.",
                "recommended_engine": engine,
            })
        };
        let mut row = entry();
        row["fit"] = fit("mlx");
        let nowhere = HashSet::new();
        let shown = catalog_entry(&row, &nowhere).unwrap();
        assert_eq!(
            (shown.format.as_str(), shown.size_bytes),
            ("mlx", 351_384_491)
        );
        assert_eq!(shown.fit, RunnerFit::FitsFast);
        assert_eq!(shown.fit_detail.as_deref(), Some("Runs on the GPU."));
        assert!(!shown.installed);
        // Beside its fit rather than around it, for another engine.
        let row = json!({"model": entry(), "fit": fit("ggml")});
        let shown = catalog_entry(&row, &HashSet::from(["qwen3:0.6b".into()])).unwrap();
        assert_eq!(
            (shown.format.as_str(), shown.size_bytes),
            ("gguf", 639_446_688)
        );
        assert!(shown.installed && shown.capabilities.tools && !shown.capabilities.vision);
        // The verdict alone, or none at all.
        let mut row = entry();
        row["fit"] = json!("too_large");
        assert_eq!(
            catalog_entry(&row, &nowhere).unwrap().fit,
            RunnerFit::TooLarge
        );
        assert_eq!(
            catalog_entry(&entry(), &nowhere).unwrap().fit,
            RunnerFit::Unknown
        );
        assert!(catalog_entry(&json!({"name": "nameless"}), &nowhere).is_none());
    }

    #[test]
    fn of_two_copies_only_the_one_that_is_loaded_is_in_memory() {
        let running = json!({"id": "qwen3:4b", "engine": "ggml", "memory_bytes": 12});
        let state = json!({"loaded_models": [running]});
        let copy = |format: &str, engine: &str, loaded: Value| {
            let entry = json!({
                "id": "qwen3:4b", "format": format, "engine": engine, "loaded": loaded,
            });
            let shown = installed_model(&entry, &state).unwrap();
            (shown.engine, shown.loaded, shown.memory_bytes)
        };
        assert_eq!(
            copy("gguf", "ggml", running.clone()),
            (Some(RunnerEngine::Ggml), true, 12)
        );
        assert_eq!(
            copy("mlx", "mlx", Value::Null),
            (Some(RunnerEngine::Mlx), false, 0)
        );
        // One that says nothing of itself is looked up by its id.
        let entry = json!({"id": "qwen3:4b", "format": "gguf"});
        assert!(installed_model(&entry, &state).unwrap().loaded);
    }

    #[test]
    fn lists_are_read_bare_or_wrapped() {
        assert_eq!(list(&json!([1, 2]), "models").len(), 2);
        assert_eq!(list(&json!({"models": [1]}), "models").len(), 1);
        assert!(list(&json!({"other": [1]}), "models").is_empty());
        assert!(list(&Value::Null, "models").is_empty());
    }

    #[test]
    fn a_pairing_pin_never_leaves_the_runner() {
        let summary = cluster(&json!({
            "enabled": true, "node_name": "studio",
            "peers": [{"node_id": "n2", "name": "laptop", "health": "online", "free_memory_bytes": 5}],
            "discovered": [{"node_id": "n2", "paired": true}, {"node_id": "n3", "paired": false}],
            "pairing": {"pin": "482913", "expires_at_ms": 1},
        }));
        assert_eq!((summary.peers.len(), summary.nearby), (1, 1));
        let sent = serde_json::to_string(&summary).unwrap();
        assert!(!sent.contains("482913"), "{sent}");
    }

    #[test]
    fn terminal_codes_in_a_name_are_left_out() {
        let shown = installed_model(
            &json!({"id": "acme", "name": "\u{1b}[31mAcme\u{1b}[0m", "format": "gguf"}),
            &Value::Null,
        )
        .unwrap();
        assert_eq!(shown.name, "Acme");
        assert_eq!(shown.engine, Some(RunnerEngine::Ggml));
        assert!(!shown.loaded);
    }
}

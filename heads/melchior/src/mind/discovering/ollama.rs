//! What ollama's OpenAI surface leaves out of a model: its window, and whether it reasons or sees.
//! `/v1/models` names a model and nothing else; `/api/show` beside it says the rest.

use crate::mind::model::ThinkingLevel;
use crate::mind::provider::model::{Modality, Model};

/// What ollama calls no reasoning. It refuses "off" outright.
const NONE: &str = "none";

pub(super) async fn details(
    models: Vec<Model>,
    root: &str,
    client: &crate::mind::provider::Http,
    headers: &reqwest::header::HeaderMap,
    until: tokio::time::Instant,
) -> Vec<Model> {
    let mut out = Vec::with_capacity(models.len());
    let mut iter = models.into_iter();
    for model in iter.by_ref() {
        if tokio::time::Instant::now() >= until {
            out.push(model);
            break;
        }
        match tokio::time::timeout_at(until, detailed(model.clone(), root, client, headers)).await {
            Ok(Some(found)) => out.push(found),
            Ok(None) => {}
            Err(_) => {
                out.push(model);
                break;
            }
        }
    }
    out.extend(iter);
    out
}

/// `model` with what `/api/show` says of it, `None` for embedding-only models, or as it was when
/// `/api/show` cannot be asked.
pub(super) async fn detailed(
    model: Model,
    root: &str,
    client: &crate::mind::provider::Http,
    headers: &reqwest::header::HeaderMap,
) -> Option<Model> {
    let shown = async {
        let mut request = client.post(format!("{root}/api/show"));
        for (name, value) in headers {
            request = request.header(name.clone(), value.clone());
        }
        let response = request
            .json(&serde_json::json!({ "model": model.id }))
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        super::loading::bounded(response).await
    }
    .await;
    match shown {
        Some(shown) if is_embedding_only(&shown) => None,
        Some(shown) => Some(apply(model, &shown)),
        None => Some(model),
    }
}

fn is_embedding_only(shown: &serde_json::Value) -> bool {
    let Some(list) = shown
        .get("capabilities")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    let has = |what: &str| list.iter().any(|it| it.as_str() == Some(what));
    has("embedding") && !has("completion")
}

/// Where `/api/show` lives, from the OpenAI base it sits beside.
pub(super) fn root(base: &str) -> String {
    let base = base.trim_end_matches('/');
    base.strip_suffix("/v1").unwrap_or(base).to_owned()
}

/// `model` with `shown`'s window and capabilities written over what the listing assumed.
pub(super) fn apply(mut model: Model, shown: &serde_json::Value) -> Model {
    let can = |what: &str| {
        shown
            .get("capabilities")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|list| list.iter().any(|it| it.as_str() == Some(what)))
    };
    // Keyed by architecture, `qwen3.context_length` and so on; there is only ever one.
    let window = shown
        .get("model_info")
        .and_then(serde_json::Value::as_object)
        .and_then(|info| {
            info.iter()
                .find(|(key, _)| key.ends_with(".context_length"))
                .and_then(|(_, value)| value.as_u64())
        })
        .filter(|window| *window > 0);
    if let Some(window) = window {
        model.context_window = window;
        model.max_tokens = (window / 4).max(1);
    }
    if can("thinking") {
        model.reasoning = true;
        model
            .thinking
            .insert(ThinkingLevel::Off, Some(NONE.to_owned()));
    }
    if can("vision") && !model.input.contains(&Modality::Image) {
        model.input.push(Modality::Image);
    }
    let thinking = super::capabilities::names(shown.pointer("/thinking/values"));
    if !thinking.is_empty() {
        model.reasoning = thinking.iter().any(|level| level != "off");
    }
    model.capabilities = Some(crate::mind::model::Capabilities {
        session_identity: None,
        input: model
            .input
            .iter()
            .map(|modality| match modality {
                Modality::Text => "text".into(),
                Modality::Image => "image".into(),
            })
            .collect(),
        output: vec!["text".into()],
        thinking: (!thinking.is_empty()).then_some(thinking),
        thinking_levels: None,
        strict_tools: None,
        input_limits: None,
    });
    model
}

#[cfg(test)]
#[path = "ollama/tests.rs"]
mod tests;

// Modified by MOSS-dev-code, 2026-12;
use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};

use crate::LlmSettings;

const SEARCH_RESULTS_PER_QUERY: u64 = 6;
const SEARCH_MAX_RESULTS: usize = 9;
const SEARCH_MAX_QUERIES: usize = 4;
const SEARCH_QUERY_CHARS: usize = 400;
const SEARCH_SUMMARY_CHARS: usize = 500;
const FETCH_DEFAULT_CHARS: u64 = 12_000;
const FETCH_MIN_CHARS: u64 = 1_000;
const FETCH_MAX_CHARS: u64 = 40_000;
const WEB_TIMEOUT_SECS: u64 = 30;
const MAX_WEB_RESPONSE: usize = 4 * 1024 * 1024;
const ORIGINAL_QUESTION_CHARS: usize = 128;

pub(super) async fn search(
    client: &reqwest::Client,
    llm: &LlmSettings,
    args: &Value,
    question: &str,
) -> Result<Value, String> {
    let queries = parse_queries(args)?;
    let endpoint = format!("{}/search", tools_base(llm)?);
    let question = bounded_question(question);
    let mut tasks = tokio::task::JoinSet::new();
    for (index, query) in queries.iter().cloned().enumerate() {
        let client = client.clone();
        let llm = llm.clone();
        let endpoint = endpoint.clone();
        let question = question.clone();
        let search_query = query.clone();
        tasks.spawn(async move {
            let mut body = json!({
                "query": query,
                "count": SEARCH_RESULTS_PER_QUERY,
                "need_content": false,
            });
            if let Some(question) = question {
                body["ori_question"] = json!(question);
            }
            let value = post(&client, &endpoint, &llm, &body).await?;
            Ok::<_, String>((index, search_query, value))
        });
    }
    let mut replies = Vec::with_capacity(queries.len());
    while let Some(reply) = tasks.join_next().await {
        let (index, query, value) = reply.map_err(|error| error.to_string())??;
        replies.push((index, query, value));
    }
    replies.sort_by_key(|(index, _, _)| *index);

    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut truncated = false;
    for (_, _, value) in replies {
        let items = value
            .get("results")
            .and_then(Value::as_array)
            .ok_or("The web service returned an invalid search response")?;
        for item in items {
            let Some(url) = item.get("url").and_then(Value::as_str) else {
                continue;
            };
            let Ok(parsed) = reqwest::Url::parse(url) else {
                continue;
            };
            if !matches!(parsed.scheme(), "http" | "https") {
                continue;
            }
            if !seen.insert(url.to_owned()) {
                continue;
            }
            if results.len() >= SEARCH_MAX_RESULTS {
                truncated = true;
                continue;
            }
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| parsed.host_str().unwrap_or(url));
            let summary = item
                .get("summary")
                .and_then(Value::as_str)
                .filter(|summary| !summary.trim().is_empty())
                .or_else(|| item.get("snippet").and_then(Value::as_str))
                .map(compact);
            let mut result = json!({
                "title": title,
                "url": url,
            });
            if let Some(summary) = summary.filter(|summary| !summary.is_empty()) {
                result["summary"] = json!(truncate_chars(&summary, SEARCH_SUMMARY_CHARS));
            }
            if let Some(date) = item
                .get("date")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|date| !date.is_empty())
            {
                result["published_at"] = json!(date);
            }
            results.push(result);
        }
    }
    let empty = results.is_empty();
    log::info!(
        "LingoSoul web search: {} queries, {} results, truncated={}",
        queries.len(),
        results.len(),
        truncated
    );
    log::Log::flush(log::logger());
    let mut value = json!({
        "queries": queries,
        "results": results,
        "truncated": truncated,
    });
    if empty {
        value["message"] = json!("No results found");
    }
    Ok(value)
}

pub(super) async fn fetch(
    client: &reqwest::Client,
    llm: &LlmSettings,
    args: &Value,
) -> Result<Value, String> {
    let raw = args
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or("Missing text field: url")?;
    let url = reqwest::Url::parse(raw).map_err(|error| format!("Invalid URL: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only HTTP and HTTPS URLs can be fetched".into());
    }
    let max_chars = match args.get("max_chars") {
        None | Some(Value::Null) => FETCH_DEFAULT_CHARS,
        Some(value) => value
            .as_u64()
            .filter(|value| (FETCH_MIN_CHARS..=FETCH_MAX_CHARS).contains(value))
            .ok_or_else(|| {
                format!("max_chars must be an integer from {FETCH_MIN_CHARS} to {FETCH_MAX_CHARS}")
            })?,
    };
    let endpoint = format!("{}/fetch", tools_base(llm)?);
    let value = post(client, &endpoint, llm, &json!({"url": url.as_str()})).await?;
    let content = value
        .get("content")
        .and_then(Value::as_str)
        .filter(|content| !content.trim().is_empty())
        .ok_or("The page did not return usable content")?;
    let original_chars = content.chars().count();
    let max_chars = usize::try_from(max_chars).unwrap_or(usize::MAX);
    let truncated = original_chars > max_chars;
    let content: String = content.chars().take(max_chars).collect();
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or_default();
    let returned_chars = content.chars().count();
    let mut result = json!({
        "url": url.as_str(),
        "title": title,
        "content": content,
        "chars": returned_chars,
        "original_chars": original_chars,
        "truncated": truncated,
    });
    if truncated {
        result["note"] =
            json!("Content truncated. Request a larger max_chars or fetch a more specific URL.");
    }
    log::info!(
        "LingoSoul web fetch: {} chars (original {} chars)",
        returned_chars,
        original_chars
    );
    log::Log::flush(log::logger());
    Ok(result)
}

fn parse_queries(args: &Value) -> Result<Vec<String>, String> {
    let mut queries = Vec::new();
    if let Some(items) = args.get("queries").and_then(Value::as_array) {
        for item in items {
            let query = item
                .as_str()
                .ok_or("queries must contain only strings")?
                .trim();
            if query.is_empty() {
                return Err("Each query must be a non-empty string".into());
            }
            if query.chars().count() > SEARCH_QUERY_CHARS {
                return Err(format!(
                    "Each query must be at most {SEARCH_QUERY_CHARS} characters"
                ));
            }
            if !queries
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(query))
            {
                queries.push(query.to_owned());
            }
        }
    } else if let Some(query) = args.get("query").and_then(Value::as_str) {
        let query = query.trim();
        if !query.is_empty() {
            queries.push(query.to_owned());
        }
    }
    if queries.is_empty() {
        return Err("queries must contain at least one non-empty query".into());
    }
    if queries.len() > SEARCH_MAX_QUERIES {
        return Err(format!(
            "Use at most {SEARCH_MAX_QUERIES} queries per search"
        ));
    }
    Ok(queries)
}

fn tools_base(llm: &LlmSettings) -> Result<String, String> {
    if llm.api_key.trim().is_empty() {
        return Err(
            "Web tools need the API key configured in 550W·MOSS settings. They use the DeepSeek Search and Fetch APIs at the configured API host."
                .into(),
        );
    }
    let url = reqwest::Url::parse(llm.base_url.trim())
        .map_err(|error| format!("The AI API URL is invalid: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("The AI API URL must use HTTP or HTTPS".into());
    }
    let host = url.host_str().ok_or("The AI API URL has no host")?;
    let port = url
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    Ok(format!("{}://{host}{port}/v1/tools", url.scheme()))
}

fn bounded_question(question: &str) -> Option<String> {
    let question = compact(question);
    if question.is_empty() {
        return None;
    }
    Some(question.chars().take(ORIGINAL_QUESTION_CHARS).collect())
}

fn compact(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut text: String = text.chars().take(max.saturating_sub(1)).collect();
    text.push('…');
    text
}

async fn post(
    client: &reqwest::Client,
    endpoint: &str,
    llm: &LlmSettings,
    body: &Value,
) -> Result<Value, String> {
    let mut response = client
        .post(endpoint)
        .bearer_auth(&llm.api_key)
        .timeout(Duration::from_secs(WEB_TIMEOUT_SECS))
        .header("accept", "application/json")
        .header("user-agent", "WinIsland-LingoSoul")
        .json(body)
        .send()
        .await
        .map_err(|error| format!("Web request failed: {}", error.without_url()))?;
    let status = response.status();
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("Web response failed: {}", error.without_url()))?
    {
        if chunk.len() > MAX_WEB_RESPONSE.saturating_sub(data.len()) {
            return Err("The web service response exceeds the size limit".into());
        }
        data.extend_from_slice(&chunk);
    }
    let value: Option<Value> = serde_json::from_slice(&data).ok();
    if !status.is_success() {
        let message = value
            .as_ref()
            .and_then(error_message)
            .unwrap_or_else(|| "The web service rejected the request".into());
        return Err(format!("Web service error (HTTP {status}): {message}"));
    }
    value.ok_or_else(|| "The web service returned an invalid response".into())
}

fn error_message(value: &Value) -> Option<String> {
    let message = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .or_else(|| value.get("message").and_then(Value::as_str))
        .or_else(|| value.get("error").and_then(Value::as_str))?;
    Some(message.chars().take(500).collect())
}

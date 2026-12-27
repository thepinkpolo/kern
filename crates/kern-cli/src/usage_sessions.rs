//! `kern usage sessions`: measured token usage per harness session.

use kern_adapter_claude_code::transcript::TranscriptState;
use kern_core::Result;
use kern_storage::Store;
use serde_json::json;

use crate::util;

pub fn run(json: bool, store: &Store, limit: usize) -> Result<()> {
    let mut rows = Vec::new();
    let mut report = Vec::new();
    for (session_id, state, updated_at) in store.recent_session_states(limit)? {
        let usage: TranscriptState =
            serde_json::from_value(state["transcript"].clone()).unwrap_or_default();
        if usage.requests == 0 {
            continue;
        }
        let average = (usage.input_tokens + usage.cache_read_tokens + usage.cache_creation_tokens)
            / usage.requests;
        rows.push(vec![
            session_id.clone(),
            updated_at.clone(),
            usage.requests.to_string(),
            average.to_string(),
            usage.peak_context_tokens.to_string(),
            usage.cache_read_tokens.to_string(),
            usage.cache_creation_tokens.to_string(),
            usage.output_tokens.to_string(),
        ]);
        report.push(json!({
            "session_id": session_id,
            "updated_at": updated_at,
            "requests": usage.requests,
            "average_context_tokens": average,
            "peak_context_tokens": usage.peak_context_tokens,
            "input_tokens": usage.input_tokens,
            "cache_read_tokens": usage.cache_read_tokens,
            "cache_creation_tokens": usage.cache_creation_tokens,
            "output_tokens": usage.output_tokens,
            "price_weighted_tokens": usage.weighted_tokens(),
            "models": usage.models,
        }));
    }
    if json {
        return util::print_json(&report);
    }
    if rows.is_empty() {
        println!("No measured sessions yet. Usage is read from the harness transcript when a turn or session ends.");
        return Ok(());
    }
    util::print_table(
        &[
            "SESSION",
            "UPDATED",
            "REQUESTS",
            "AVG CONTEXT",
            "PEAK",
            "CACHE READ",
            "CACHE WRITE",
            "OUTPUT",
        ],
        &rows,
    );
    println!("Tokens as reported by the harness. Every request re-reads its whole context, so a smaller average context is what stretches a usage limit.");
    Ok(())
}

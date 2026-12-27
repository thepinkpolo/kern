//! `cargo run --example usage -- <transcript.jsonl>...`: print aggregate usage.
use kern_adapter_claude_code::transcript::TranscriptState;

fn main() {
    for path in std::env::args().skip(1) {
        let mut state = TranscriptState::default();
        match state.update_from_file(std::path::Path::new(&path)) {
            Ok(()) => println!(
                "{} {} {} {} {} {}",
                state.requests,
                state.input_tokens,
                state.output_tokens,
                state.cache_read_tokens,
                state.cache_creation_tokens,
                state.peak_context_tokens
            ),
            Err(err) => eprintln!("{err}"),
        }
    }
}

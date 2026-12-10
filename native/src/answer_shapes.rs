//! D14 READ-SHAPE CONTRACT: the answers of the reads the executor consumes, written by the server's own serializers
//! from fixed in-memory inputs (no game, no session). See `launch::macos::answer_samples` for what each sample goes
//! through and what is not covered.

/// Every sample name: the tool name, then variants after a dot (`hoi4_wars.unread`, ...).
pub const NAMES: &[&str] = crate::launch::macos::ANSWER_SAMPLES;

/// The answer of `name` as the server writes it; None for a name not in `NAMES`.
pub fn sample(name: &str) -> Option<serde_json::Value> {
    crate::launch::macos::answer_sample(name)
}

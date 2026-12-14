use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    /// Structured facts a caller acts on (round 3, FRONT-ANSWERS.md: codes and fields, never the message text).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
    /// `events_open`: one of the player's own event windows lies over the screen, so no click was sent (transient:
    /// the order is good and goes once the events are answered). Coordinator 9, 05:58 (w24e2: hoi4_air_mission
    /// refused at the first tick behind germany_mefo_bills.1 with no typed data).
    pub fn events_open(events: &[String], message: impl Into<String>) -> Self {
        Self::new("events_open", message).with_data(serde_json::json!({
            "blocked_by": "event",
            "events": events,
            "transient": true,
            "retry": true,
            "answer_with": "hoi4_event_choose",
        }))
    }
    /// The same error naming the step that met it (outermost last in `data.during`, and in the message):
    /// a low-level failure such as a process read says which reader asked. Keeps the code.
    pub fn during(mut self, step: &str) -> Self {
        self.message = format!("{} (during {step})", self.message);
        let mut data = match self.data.take() {
            Some(serde_json::Value::Object(m)) => m,
            Some(other) => {
                let mut m = serde_json::Map::new();
                m.insert("cause_data".into(), other);
                m
            }
            None => serde_json::Map::new(),
        };
        let during = data
            .entry("during")
            .or_insert_with(|| serde_json::json!([]));
        if let Some(a) = during.as_array_mut() {
            a.push(serde_json::json!(step));
        }
        self.data = Some(serde_json::Value::Object(data));
        self
    }
    /// The same error with structured facts for the caller.
    pub fn with_data(mut self, data: serde_json::Value) -> Self {
        self.data = Some(data);
        self
    }
    /// Preserve the diagnostic cause without weakening the post-input category.
    /// Keep one bounded line for durable navigation reports; this grants no retry.
    pub(crate) fn after_possible_input(context: &'static str, cause: Error) -> Self {
        let mut message = format!("{context}; cause={}: ", cause.code);
        for c in cause.message.chars().filter(|c| !c.is_control()) {
            if message.len() + c.len_utf8() > 512 {
                break;
            }
            message.push(c);
        }
        // review 1210 S2-6: the cause's structured facts (why, alternative) travel with it
        let mut out = Self::new("action_uncertain", message);
        out.data = cause.data;
        out
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new(
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                "permission_denied"
            } else {
                "io_error"
            },
            e.to_string(),
        )
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    #[test]
    fn c12_a_wrapped_post_input_error_keeps_its_structured_facts() {
        let cause = Error::new("x", "y").with_data(serde_json::json!({"why":"w"}));
        let e = Error::after_possible_input("ctx", cause);
        assert_eq!(e.code, "action_uncertain");
        assert_eq!(e.data.unwrap()["why"], "w");
    }
    #[test]
    fn a_failure_names_the_steps_it_met_outermost_last_and_keeps_its_code() {
        let e = Error::new("read_failed", "at 0x10")
            .with_data(serde_json::json!({"address": "0x10"}))
            .during("own snapshot")
            .during("in-game binding");
        assert_eq!(e.code, "read_failed");
        assert_eq!(
            e.message,
            "at 0x10 (during own snapshot) (during in-game binding)"
        );
        let d = e.data.unwrap();
        assert_eq!(d["address"], "0x10");
        assert_eq!(
            d["during"],
            serde_json::json!(["own snapshot", "in-game binding"])
        );
    }

    #[test]
    fn an_open_event_refusal_is_typed_transient_and_names_the_events() {
        let e = super::Error::events_open(
            &["germany_mefo_bills.1".to_string()],
            "Answer the open event(s) first",
        );
        assert_eq!(e.code, "events_open");
        let d = e.data.unwrap();
        assert_eq!(d["blocked_by"], "event");
        assert_eq!(d["events"][0], "germany_mefo_bills.1");
        assert_eq!(d["retry"], true);
        assert_eq!(d["transient"], true);
    }
    use super::*;
    #[test]
    fn possible_input_keeps_cause_bounded_but_never_its_retryable_category() {
        for code in [
            "torn_read",
            "permission_denied",
            "ownership_changed",
            "io_error",
        ] {
            let e = Error::after_possible_input(
                "Own readback unavailable; never replay",
                Error::new(code, "field\n".to_owned() + &"é".repeat(600)),
            );
            assert_eq!(e.code, "action_uncertain");
            assert!(e.message.contains(&format!("cause={code}: field")));
            assert!(e.message.len() <= 512);
            assert!(!e.message.chars().any(char::is_control));
        }
    }
}

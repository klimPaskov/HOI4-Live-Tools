//! Where one tool call's milliseconds went (R-q21, 11 Dec): the server's checks before the adapter, the adapter's
//! role resolution, the pause scope, the tool's own work and what follows it. Every MCP tool call opens a book on
//! its thread; the parts are written into the answer's `_meta.phases_ms` (outside the answer's content, so no
//! answer changes) and the broker logs them with the call. Time no part claims is `other`. Nested calls (a skill's
//! steps, a verified act's reads) add to the outer call's parts.
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Book {
    depth: u32,
    start: Option<Instant>,
    parts: Vec<(&'static str, Duration)>,
}
thread_local! {
    static BOOK: RefCell<Book> = RefCell::new(Book::default());
}

/// One call's book; the outermost one is read with [`Call::finish`].
pub(crate) struct Call(bool);

/// Open the book of a call (an inner call joins the outer one's book).
pub(crate) fn begin() -> Call {
    BOOK.with(|b| {
        let mut b = b.borrow_mut();
        b.depth += 1;
        if b.depth == 1 {
            b.start = Some(Instant::now());
            b.parts.clear();
            Call(true)
        } else {
            Call(false)
        }
    })
}

impl Call {
    /// The parts in milliseconds (0.1 ms), `other` for the rest and `total`; None for an inner call.
    pub(crate) fn finish(self) -> Option<Value> {
        let outer = self.0;
        let out = BOOK.with(|b| {
            let b = b.borrow();
            let start = b.start?;
            outer.then(|| summarize(&b.parts, start.elapsed()))
        });
        drop(self);
        out
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        BOOK.with(|b| {
            let mut b = b.borrow_mut();
            b.depth = b.depth.saturating_sub(1);
            if b.depth == 0 {
                b.start = None;
                b.parts.clear();
            }
        });
    }
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 10_000.0).round() / 10.0
}

fn summarize(parts: &[(&'static str, Duration)], total: Duration) -> Value {
    let mut sums: std::collections::BTreeMap<&str, Duration> = Default::default();
    for (label, d) in parts {
        *sums.entry(label).or_default() += *d;
    }
    let claimed: Duration = sums.values().sum();
    let mut out: Map<String, Value> = sums
        .into_iter()
        .map(|(k, d)| (k.to_string(), json!(ms(d))))
        .collect();
    out.insert("other".into(), json!(ms(total.saturating_sub(claimed))));
    out.insert("total".into(), json!(ms(total)));
    Value::Object(out)
}

/// Run `f` as the named part of the open call (nothing is recorded outside a call). Parts must not nest: an
/// inner part's time would be counted twice.
pub(crate) fn part<T>(label: &'static str, f: impl FnOnce() -> T) -> T {
    let open = BOOK.with(|b| b.borrow().depth > 0);
    if !open {
        return f();
    }
    let t = Instant::now();
    let out = f();
    let d = t.elapsed();
    BOOK.with(|b| b.borrow_mut().parts.push((label, d)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_names_its_parts_and_the_rest_is_other() {
        let call = begin();
        part("guards", || std::thread::sleep(Duration::from_millis(3)));
        part("tool", || std::thread::sleep(Duration::from_millis(2)));
        part("tool", || std::thread::sleep(Duration::from_millis(2)));
        // an inner call joins the outer book and reports nothing itself
        let inner = begin();
        part("roles", || ());
        assert!(inner.finish().is_none());
        let v = call.finish().unwrap();
        assert!(v["guards"].as_f64().unwrap() >= 3.0);
        assert!(v["tool"].as_f64().unwrap() >= 4.0);
        assert!(v.get("roles").is_some());
        let sum: f64 = ["guards", "tool", "roles", "other"]
            .iter()
            .map(|k| v[*k].as_f64().unwrap())
            .sum();
        assert!((sum - v["total"].as_f64().unwrap()).abs() < 0.5, "{v}");
        // closed: nothing is recorded outside a call
        part("guards", || ());
        let again = begin();
        assert!(again.finish().unwrap().get("guards").is_none());
    }
}

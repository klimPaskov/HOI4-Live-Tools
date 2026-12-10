//! The JSON-schema subset the test plan schema uses (the same rules as
//! hoi4_live/protocol/schema.py): type, properties, required, additionalProperties, enum, const,
//! default (filled in), minimum/maximum, exclusiveMinimum/Maximum, minLength/maxLength,
//! pattern, items, minItems/maxItems, uniqueItems, oneOf/anyOf. Patterns are matched by a small
//! backtracking matcher (anchors, literals, classes, groups with `|`, `* + ? {n} {n,m}`).
use serde_json::{Map, Value};

/// The plan schema. The crate keeps its own copy (it is built from native/ alone, e.g. the macOS
/// 1.20 variant copies only native/); a test here and one in tests/test_testplan.py require it to
/// be byte-identical to hoi4_live/testplan/test_plan.schema.json, the Python server's copy.
pub const PLAN_SCHEMA: &str = include_str!("test_plan.schema.json");

pub fn plan_schema() -> Value {
    serde_json::from_str(PLAN_SCHEMA).unwrap_or(Value::Null)
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_type(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "null" => v.is_null(),
        _ => false,
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn eq(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// `path: message` on failure; the value with defaults filled in on success.
pub fn validate(schema: &Value, value: &Value, path: &str) -> Result<Value, String> {
    let Some(s) = schema.as_object() else {
        return Ok(value.clone());
    };
    if s.is_empty() {
        return Ok(value.clone());
    }
    if let Some(opts) = s
        .get("oneOf")
        .or_else(|| s.get("anyOf"))
        .and_then(Value::as_array)
    {
        let mut errors = Vec::new();
        for o in opts {
            match validate(o, value, path) {
                Ok(v) => return Ok(v),
                Err(e) => errors.push(e),
            }
        }
        return Err(format!(
            "{path}: does not match any allowed form: {}",
            errors.join(" | ")
        ));
    }
    if let Some(t) = s.get("type") {
        let types: Vec<&str> = match t {
            Value::String(x) => vec![x.as_str()],
            Value::Array(xs) => xs.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !types.iter().any(|x| is_type(x, value)) {
            return Err(format!(
                "{path}: expected {}, got {}",
                types.join(" or "),
                type_name(value)
            ));
        }
    }
    if let Some(c) = s.get("const") {
        if !eq(c, value) {
            return Err(format!("{path}: must be {c}"));
        }
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        if !e.iter().any(|x| eq(x, value)) {
            return Err(format!("{path}: must be one of {e:?}, got {value}"));
        }
    }
    if let (Some(x), false) = (value.as_f64(), value.is_boolean()) {
        let lim = |k: &str| s.get(k).and_then(Value::as_f64);
        if lim("minimum").is_some_and(|m| x < m) {
            return Err(format!("{path}: must be >= {}, got {x}", s["minimum"]));
        }
        if lim("maximum").is_some_and(|m| x > m) {
            return Err(format!("{path}: must be <= {}, got {x}", s["maximum"]));
        }
        if lim("exclusiveMinimum").is_some_and(|m| x <= m) {
            return Err(format!(
                "{path}: must be > {}, got {x}",
                s["exclusiveMinimum"]
            ));
        }
        if lim("exclusiveMaximum").is_some_and(|m| x >= m) {
            return Err(format!(
                "{path}: must be < {}, got {x}",
                s["exclusiveMaximum"]
            ));
        }
    }
    if let Some(text) = value.as_str() {
        let n = text.chars().count() as u64;
        if s.get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|m| n < m)
        {
            return Err(format!(
                "{path}: must have at least {} characters",
                s["minLength"]
            ));
        }
        if s.get("maxLength")
            .and_then(Value::as_u64)
            .is_some_and(|m| n > m)
        {
            return Err(format!(
                "{path}: must have at most {} characters",
                s["maxLength"]
            ));
        }
        if let Some(p) = s.get("pattern").and_then(Value::as_str) {
            if !pattern_search(p, text) {
                return Err(format!("{path}: must match pattern {p}, got {text:?}"));
            }
        }
    }
    if let Some(list) = value.as_array() {
        let n = list.len() as u64;
        if s.get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|m| n < m)
        {
            return Err(format!(
                "{path}: must have at least {} items",
                s["minItems"]
            ));
        }
        if s.get("maxItems")
            .and_then(Value::as_u64)
            .is_some_and(|m| n > m)
        {
            return Err(format!("{path}: must have at most {} items", s["maxItems"]));
        }
        if s.get("uniqueItems") == Some(&Value::Bool(true)) {
            for (i, v) in list.iter().enumerate() {
                if list[..i].iter().any(|w| eq(w, v)) {
                    return Err(format!("{path}: items must be unique, {v} repeats"));
                }
            }
        }
        if let Some(items) = s.get("items").filter(|i| i.is_object()) {
            let mut out = Vec::new();
            for (i, v) in list.iter().enumerate() {
                out.push(validate(items, v, &format!("{path}[{i}]"))?);
            }
            return Ok(Value::Array(out));
        }
    }
    if let Some(obj) = value.as_object() {
        let empty = Map::new();
        let props = s
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let mut out = Map::new();
        for (k, v) in obj {
            if let Some(sub) = props.get(k) {
                out.insert(k.clone(), validate(sub, v, &join(path, k))?);
            } else {
                match s.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        let mut allowed: Vec<&String> = props.keys().collect();
                        allowed.sort();
                        let allowed: Vec<&str> = allowed.iter().map(|s| s.as_str()).collect();
                        return Err(format!(
                            "{}: unknown argument (allowed: {})",
                            join(path, k),
                            if allowed.is_empty() {
                                "none".to_string()
                            } else {
                                allowed.join(", ")
                            }
                        ));
                    }
                    Some(extra @ Value::Object(_)) => {
                        out.insert(k.clone(), validate(extra, v, &join(path, k))?);
                    }
                    _ => {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        for k in s
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(k) = k.as_str() {
                if !out.contains_key(k) {
                    return Err(format!("{}: is required", join(path, k)));
                }
            }
        }
        for (k, sub) in props {
            if !out.contains_key(k) {
                if let Some(d) = sub.get("default") {
                    out.insert(k.clone(), d.clone());
                }
            }
        }
        return Ok(Value::Object(out));
    }
    Ok(value.clone())
}

// -- a small pattern matcher ------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Atom {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Group(Vec<Vec<Piece>>),
    Start,
    End,
}
#[derive(Debug, Clone)]
struct Piece {
    atom: Atom,
    min: usize,
    max: usize,
}

struct P<'a> {
    c: Vec<char>,
    i: usize,
    _s: &'a str,
}
impl P<'_> {
    fn alts(&mut self) -> Vec<Vec<Piece>> {
        let mut alts = vec![Vec::new()];
        while self.i < self.c.len() {
            match self.c[self.i] {
                ')' => break,
                '|' => {
                    self.i += 1;
                    alts.push(Vec::new());
                }
                _ => {
                    let a = self.atom();
                    let (min, max) = self.quant();
                    if let Some(last) = alts.last_mut() {
                        last.push(Piece { atom: a, min, max });
                    }
                }
            }
        }
        alts
    }
    fn esc(c: char) -> Atom {
        match c {
            'd' => Atom::Class(vec![('0', '9')], false),
            'w' => Atom::Class(vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], false),
            's' => Atom::Class(
                vec![(' ', ' '), ('\t', '\t'), ('\n', '\n'), ('\r', '\r')],
                false,
            ),
            c => Atom::Char(c),
        }
    }
    fn atom(&mut self) -> Atom {
        let c = self.c[self.i];
        self.i += 1;
        match c {
            '^' => Atom::Start,
            '$' => Atom::End,
            '.' => Atom::Any,
            '\\' if self.i < self.c.len() => {
                self.i += 1;
                Self::esc(self.c[self.i - 1])
            }
            '(' => {
                if self.c.get(self.i) == Some(&'?') && self.c.get(self.i + 1) == Some(&':') {
                    self.i += 2;
                }
                let g = self.alts();
                self.i += 1;
                Atom::Group(g)
            }
            '[' => {
                let neg = self.c.get(self.i) == Some(&'^');
                if neg {
                    self.i += 1;
                }
                let mut ranges = Vec::new();
                let mut first = true;
                while self.i < self.c.len() && (first || self.c[self.i] != ']') {
                    first = false;
                    let mut a = self.c[self.i];
                    self.i += 1;
                    if a == '\\' && self.i < self.c.len() {
                        a = self.c[self.i];
                        self.i += 1;
                        if let Atom::Class(r, _) = Self::esc(a) {
                            ranges.extend(r);
                            continue;
                        }
                    }
                    if self.c.get(self.i) == Some(&'-')
                        && self.c.get(self.i + 1).is_some_and(|&n| n != ']')
                    {
                        let b = self.c[self.i + 1];
                        self.i += 2;
                        ranges.push((a, b));
                    } else {
                        ranges.push((a, a));
                    }
                }
                self.i += 1;
                Atom::Class(ranges, neg)
            }
            c => Atom::Char(c),
        }
    }
    fn quant(&mut self) -> (usize, usize) {
        match self.c.get(self.i) {
            Some('*') => {
                self.i += 1;
                (0, usize::MAX)
            }
            Some('+') => {
                self.i += 1;
                (1, usize::MAX)
            }
            Some('?') => {
                self.i += 1;
                (0, 1)
            }
            Some('{') => {
                let close = self.c[self.i..].iter().position(|&c| c == '}');
                let Some(close) = close else { return (1, 1) };
                let body: String = self.c[self.i + 1..self.i + close].iter().collect();
                self.i += close + 1;
                match body.split_once(',') {
                    Some((a, b)) => (
                        a.trim().parse().unwrap_or(0),
                        b.trim().parse().unwrap_or(usize::MAX),
                    ),
                    None => {
                        let n = body.trim().parse().unwrap_or(1);
                        (n, n)
                    }
                }
            }
            _ => (1, 1),
        }
    }
}

fn one(atom: &Atom, s: &[char], i: usize) -> Vec<usize> {
    match atom {
        Atom::Start => {
            if i == 0 {
                vec![i]
            } else {
                vec![]
            }
        }
        Atom::End => {
            if i == s.len() || (i + 1 == s.len() && s[i] == '\n') {
                vec![i]
            } else {
                vec![]
            }
        }
        Atom::Any => {
            if i < s.len() && s[i] != '\n' {
                vec![i + 1]
            } else {
                vec![]
            }
        }
        Atom::Char(c) => {
            if s.get(i) == Some(c) {
                vec![i + 1]
            } else {
                vec![]
            }
        }
        Atom::Class(r, neg) => match s.get(i) {
            Some(&c) if r.iter().any(|&(a, b)| a <= c && c <= b) != *neg => vec![i + 1],
            _ => vec![],
        },
        Atom::Group(alts) => {
            let mut out = Vec::new();
            for a in alts {
                seq(a, s, i, &mut |e| {
                    out.push(e);
                    false
                });
            }
            out
        }
    }
}

/// Calls `k` with every end of `pieces` matched from `i`; stops when `k` returns true.
fn seq(pieces: &[Piece], s: &[char], i: usize, k: &mut dyn FnMut(usize) -> bool) -> bool {
    let Some((p, rest)) = pieces.split_first() else {
        return k(i);
    };
    rep(p, rest, s, i, 0, k)
}

fn rep(
    p: &Piece,
    rest: &[Piece],
    s: &[char],
    i: usize,
    n: usize,
    k: &mut dyn FnMut(usize) -> bool,
) -> bool {
    if n < p.max {
        for e in one(&p.atom, s, i) {
            if (e != i || n < p.min) && rep(p, rest, s, e, n + 1, k) {
                return true;
            }
        }
    }
    n >= p.min && seq(rest, s, i, k)
}

/// Python's re.search(pattern, text) for the patterns the schemas use.
pub fn pattern_search(pattern: &str, text: &str) -> bool {
    let mut p = P {
        c: pattern.chars().collect(),
        i: 0,
        _s: pattern,
    };
    let alts = p.alts();
    let s: Vec<char> = text.chars().collect();
    (0..=s.len()).any(|start| alts.iter().any(|a| seq(a, &s, start, &mut |_| true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_schema_is_the_python_servers_schema() {
        let python = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../hoi4_live/testplan/test_plan.schema.json");
        // Only a build from native/ alone has no Python copy beside it.
        if let Ok(text) = std::fs::read_to_string(&python) {
            assert_eq!(
                text,
                PLAN_SCHEMA,
                "native/src/testplan/test_plan.schema.json differs from {}",
                python.display()
            );
        }
    }
    #[test]
    fn patterns() {
        assert!(pattern_search("^[A-Z][A-Z0-9]{2}$", "GER"));
        assert!(!pattern_search("^[A-Z][A-Z0-9]{2}$", "GERM"));
        assert!(pattern_search("^[A-Za-z0-9_.-]+$", "pls-rearm.1"));
        assert!(!pattern_search("^[A-Za-z0-9_.-]+$", "a b"));
        assert!(pattern_search(
            "^(crash|claim:[A-Za-z0-9_.-]+)$",
            "claim:C1"
        ));
        assert!(pattern_search("^(crash|claim:[A-Za-z0-9_.-]+)$", "crash"));
        assert!(!pattern_search(
            "^(crash|claim:[A-Za-z0-9_.-]+)$",
            "crashes"
        ));
        assert!(pattern_search("^hoi4_[a-z0-9_]+$", "hoi4_economy"));
        assert!(!pattern_search("^hoi4_[a-z0-9_]+$", "hoi4_"));
    }
    #[test]
    fn the_schema_parses_and_fills_defaults() {
        let s = plan_schema();
        assert!(s.is_object());
        let plan = serde_json::json!({"format":"hoi4-test-plan/1","id":"x","claims":[{"id":"C1","says":"s","expect":[{"trigger":"always = yes"}]}],"explore":{}});
        let v = validate(&s, &plan, "plan").unwrap();
        assert_eq!(v["claims"][0]["expect"][0]["is"], true);
        assert_eq!(v["explore"]["max_items"], 60);
        assert!(validate(
            &s,
            &serde_json::json!({"format":"hoi4-test-plan/1","id":"x","claims":[{"id":"C1"}]}),
            "plan"
        )
        .is_err());
    }
}

//! A small Clausewitz script reader that keeps line numbers, for test plans (the same rules as
//! hoi4_live/testplan/clausewitz.py). A block's value is a list of nodes; a bare word inside a
//! block (`{ a b }`) is a node with no operator. A broken file never fails: unbalanced braces
//! close at the end of the text.

#[derive(Clone, Debug, PartialEq)]
pub enum V {
    /// A bare word (no operator, no value).
    None,
    Str(String),
    Block(Vec<Node>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub key: String,
    pub op: Option<String>,
    pub value: V,
    pub line: usize,
    /// The line of a block's closing brace (the node's own line for scalars).
    pub end: usize,
}

impl Node {
    pub fn is_block(&self) -> bool {
        matches!(self.value, V::Block(_))
    }
    pub fn block(&self) -> &[Node] {
        match &self.value {
            V::Block(b) => b,
            _ => &[],
        }
    }
    pub fn str(&self) -> Option<&str> {
        match &self.value {
            V::Str(s) => Some(s),
            _ => None,
        }
    }
}

const OPS: [&str; 7] = ["=", "==", "<", ">", "<=", ">=", "!="];

fn tokens(text: &str) -> Vec<(&str, usize)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c == b'#' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                if b[i] == b'\\' && i + 1 < b.len() && b[i + 1] != b'\n' {
                    i += 2;
                } else if b[i] == b'\\' {
                    break;
                } else {
                    i += 1;
                }
            }
            if i < b.len() && b[i] == b'"' {
                i += 1;
            }
            out.push((&text[start..i], line));
            continue;
        }
        if (c == b'>' || c == b'<' || c == b'!' || c == b'=') && i + 1 < b.len() && b[i + 1] == b'='
        {
            out.push((&text[i..i + 2], line));
            i += 2;
            continue;
        }
        if matches!(c, b'=' | b'{' | b'}' | b'<' | b'>') {
            out.push((&text[i..i + 1], line));
            i += 1;
            continue;
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        let start = i;
        while i < b.len() {
            let ch = text[i..].chars().next().unwrap_or(' ');
            if ch.is_whitespace() || matches!(ch, '=' | '<' | '>' | '{' | '}' | '#' | '"') {
                break;
            }
            i += ch.len_utf8();
        }
        out.push((&text[start..i], line));
    }
    out
}

fn unquote(t: &str) -> String {
    if let Some(rest) = t.strip_prefix('"') {
        if rest.ends_with('"') && !rest.is_empty() {
            return rest[..rest.len() - 1].to_string();
        }
        return rest.to_string();
    }
    t.to_string()
}

pub fn parse(text: &str) -> Vec<Node> {
    let text = text.trim_start_matches('\u{feff}');
    let toks = tokens(text);
    let mut pos = 0;
    let mut result = Vec::new();
    while pos < toks.len() {
        if toks[pos].0 == "}" {
            pos += 1;
            continue;
        }
        result.extend(block(&toks, &mut pos).0);
    }
    result
}

fn block(toks: &[(&str, usize)], pos: &mut usize) -> (Vec<Node>, usize) {
    let mut nodes = Vec::new();
    while *pos < toks.len() {
        let (t, line) = toks[*pos];
        if t == "}" {
            *pos += 1;
            return (nodes, line);
        }
        if t == "{" {
            *pos += 1;
            let (inner, end) = block(toks, pos);
            nodes.push(Node {
                key: String::new(),
                op: None,
                value: V::Block(inner),
                line,
                end,
            });
            continue;
        }
        *pos += 1;
        if *pos < toks.len() && OPS.contains(&toks[*pos].0) {
            let op = toks[*pos].0.to_string();
            *pos += 1;
            if *pos >= toks.len() {
                nodes.push(Node {
                    key: unquote(t),
                    op: Some(op),
                    value: V::Str(String::new()),
                    line,
                    end: line,
                });
                break;
            }
            let v = toks[*pos].0;
            *pos += 1;
            if v == "{" {
                let (inner, end) = block(toks, pos);
                nodes.push(Node {
                    key: unquote(t),
                    op: Some(op),
                    value: V::Block(inner),
                    line,
                    end,
                });
            } else {
                nodes.push(Node {
                    key: unquote(t),
                    op: Some(op),
                    value: V::Str(unquote(v)),
                    line,
                    end: line,
                });
            }
        } else {
            nodes.push(Node {
                key: unquote(t),
                op: None,
                value: V::None,
                line,
                end: line,
            });
        }
    }
    let end = toks.last().map_or(0, |t| t.1);
    (nodes, end)
}

pub fn read(path: &std::path::Path) -> Vec<Node> {
    match std::fs::read(path) {
        Ok(data) => parse(&String::from_utf8_lossy(&data)),
        Err(_) => Vec::new(),
    }
}

/// The first node of `key` among nodes.
pub fn get<'a>(nodes: &'a [Node], key: &str) -> Option<&'a Node> {
    nodes.iter().find(|n| n.key == key)
}

/// The first value of `key` when it is a string.
pub fn get_str<'a>(nodes: &'a [Node], key: &str) -> Option<&'a str> {
    get(nodes, key).and_then(Node::str)
}

/// Every node, depth first.
pub fn walk<'a>(nodes: &'a [Node], out: &mut Vec<&'a Node>) {
    for n in nodes {
        out.push(n);
        walk(n.block(), out);
    }
}

fn quote(v: &str) -> String {
    if v.is_empty()
        || v.chars()
            .any(|c| c.is_whitespace() || matches!(c, '{' | '}' | '=' | '<' | '>' | '#'))
    {
        format!("\"{v}\"")
    } else {
        v.to_string()
    }
}

/// Nodes written back as one line of script (for hoi4_check_trigger).
pub fn to_text(nodes: &[Node]) -> String {
    let mut parts = Vec::new();
    for n in nodes {
        match &n.value {
            V::None => parts.push(quote(&n.key)),
            V::Block(b) => {
                let inner = to_text(b);
                let head = if n.key.is_empty() {
                    String::new()
                } else {
                    format!("{} {} ", n.key, n.op.as_deref().unwrap_or("="))
                };
                if inner.is_empty() {
                    parts.push(format!("{head}{{ }}"));
                } else {
                    parts.push(format!("{head}{{ {inner} }}"));
                }
            }
            V::Str(s) => parts.push(format!(
                "{} {} {}",
                n.key,
                n.op.as_deref().unwrap_or("="),
                quote(s)
            )),
        }
    }
    parts.join(" ")
}

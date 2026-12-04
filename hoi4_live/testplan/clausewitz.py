"""A small Clausewitz script reader that keeps line numbers, for test plans.

`parse(text)` gives a list of Node(key, op, value, line); a block's value is a list of Nodes, and a bare word inside a
block (`{ a b }`) is a Node with op None. `to_text(nodes)` writes nodes back as one line of script (for
hoi4_check_trigger). A broken file never raises: unbalanced braces close at the end of the text.
"""

import re

_TOKEN = re.compile(r'#[^\n]*|"(?:[^"\\\n]|\\.)*"?|>=|<=|!=|==|[={}<>]|[^\s=<>{}#"]+|\n')


class Node:
    __slots__ = ("key", "op", "value", "line")

    def __init__(self, key, op, value, line):
        self.key, self.op, self.value, self.line = key, op, value, line

    def is_block(self):
        return isinstance(self.value, list)

    def __repr__(self):
        return f"Node({self.key!r}, {self.op!r}, {self.value!r}, {self.line})"


def _unquote(tok):
    if tok.startswith('"'):
        return tok[1:-1] if len(tok) > 1 and tok.endswith('"') else tok[1:]
    return tok


def tokens(text):
    line = 1
    out = []
    for m in _TOKEN.finditer(text):
        t = m.group(0)
        if t == "\n":
            line += 1
            continue
        if t.startswith("#"):
            continue
        out.append((t, line))
    return out


def parse(text):
    toks = tokens(text.lstrip("﻿"))
    pos = 0

    def block():
        nonlocal pos
        nodes = []
        while pos < len(toks):
            t, line = toks[pos]
            if t == "}":
                pos += 1
                return nodes
            if t == "{":                                  # an anonymous block: keep its content flat
                pos += 1
                nodes.append(Node("", None, block(), line))
                continue
            pos += 1
            if pos < len(toks) and toks[pos][0] in ("=", "==", "<", ">", "<=", ">=", "!="):
                op = toks[pos][0]
                pos += 1
                if pos >= len(toks):
                    nodes.append(Node(_unquote(t), op, "", line))
                    break
                v, _ = toks[pos]
                pos += 1
                if v == "{":
                    nodes.append(Node(_unquote(t), op, block(), line))
                else:
                    nodes.append(Node(_unquote(t), op, _unquote(v), line))
            else:
                nodes.append(Node(_unquote(t), None, None, line))
        return nodes

    result = []
    while pos < len(toks):
        if toks[pos][0] == "}":                          # a stray closing brace at top level
            pos += 1
            continue
        result.extend(block())
    return result


def read(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return []
    return parse(data.decode("utf-8", errors="replace"))


def get(nodes, key):
    """The first value of `key` among nodes, or None."""
    for n in nodes or []:
        if n.key == key:
            return n.value
    return None


def all_of(nodes, key):
    return [n for n in nodes or [] if n.key == key]


def walk(nodes):
    """Every node, depth first."""
    for n in nodes or []:
        yield n
        if n.is_block():
            yield from walk(n.value)


def _quote(v):
    return f'"{v}"' if (not v or re.search(r'[\s{}=<>#]', v)) else v


def to_text(nodes):
    parts = []
    for n in nodes or []:
        if n.op is None and n.value is None:
            parts.append(_quote(n.key))
        elif n.is_block():
            inner = to_text(n.value)
            head = f"{n.key} {n.op} " if n.key else ""
            parts.append(f"{head}{{ {inner} }}" if inner else f"{head}{{ }}")
        else:
            parts.append(f"{n.key} {n.op} {_quote(n.value)}")
    return " ".join(parts)

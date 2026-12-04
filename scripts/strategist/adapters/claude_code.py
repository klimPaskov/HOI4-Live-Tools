"""Claude Code CLI adapter (checked against `claude --help`, Claude Code 2.1.319).

Non-interactive run:
    claude -p --model <alias> --effort <low|medium|high|xhigh|max> --output-format json
           --allowed-tools <A,B,..> [--add-dir DIR ..] [--permission-mode M] [--mcp-config FILE]
           [extra_args ..]   < prompt file
`-p` reads the prompt from stdin. `--effort` takes the same five levels as the normalised scale, so the
map is the identity; a provider config can narrow `effort_levels` (then the level is clamped) or rename
levels with `effort_map`. `--output-format json` returns one result object whose `modelUsage` keys are
the resolved model ids. Provider config keys: binary, effort_levels, effort_map, permission_mode,
extra_args (e.g. ["--dangerously-skip-permissions"] in a sandbox), env (e.g. {"CLAUDE_CONFIG_DIR": ...}),
unset_env (e.g. ["ANTHROPIC_API_KEY"] to use the subscription login), isolate (default true for the
planning roles: `--tools`, `--disable-slash-commands`, `--strict-mcp-config`, no auto-memory and no CLAUDE.md
files; see ISOLATION_ENV).
Role keys: model, effort, tools, mcp_config.
"""

import json
import os

from .base import Adapter, Invocation


def scoped_tools(tools, run_dir):
    """Write and Edit only inside the run folder (permission rules with an absolute `//path`), so a
    planning model can never change the tools, skills or plans it is checked with; it reports gaps in
    RUN/tool-gaps.md instead. Other tools pass through unchanged."""
    # One Edit rule governs every file-writing tool (Write, Edit, MultiEdit, NotebookEdit); a bare
    # Write would allow any path (checked live with the CLI, 9 Nov 2026).
    root = os.path.abspath(run_dir).replace(os.sep, "/").lstrip("/")
    out, scoped = [], False
    for t in tools:
        if t in ("Write", "Edit", "MultiEdit", "NotebookEdit"):
            if not scoped:
                out.append("Edit(//%s/**)" % root)
                scoped = True
        else:
            out.append(t)
    return out


# A planning role sees only what its prompt and skill give it (provider key `isolate`, default true for
# them): the user's own MCP servers, skills, CLAUDE.md files and auto-memory stay out of its context. Measured with Claude
# Code 2.1.325: the first request carries about 7k tokens instead of about 30k, and every later turn re-reads
# that start, so a 150-turn strategist call reads about 3M fewer tokens. Auto-memory off also keeps a
# planning model from writing notes into the user's memory folder, which the run folder rule cannot stop.
ISOLATED_ROLES = ("strategist", "critic", "planner", "reviewer", "researcher")  # the player keeps its MCP registration and skills
ISOLATION_ENV = {"CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1", "CLAUDE_CODE_DISABLE_CLAUDE_MDS": "1"}
BUILTIN_TOOLS = ("Read", "Write", "Edit", "MultiEdit", "Glob", "Grep", "Bash", "NotebookEdit", "WebFetch",
                 "WebSearch", "TodoWrite")


def isolation_args(tools, mcp_config=None):
    """--tools (the built-in tools the role names, so no other tool is described to the model),
    --disable-slash-commands, and --strict-mcp-config unless the role uses an MCP tool from the user's own
    registration (an `mcp__` tool and no `mcp_config` of its own)."""
    names = []
    for t in tools or []:
        base = str(t).split("(", 1)[0]
        if base in BUILTIN_TOOLS and base not in names:
            names.append(base)
    # The scoped Edit rule also governs Write, so a role allowed to edit may create files.
    if "Edit" in names and "Write" not in names:
        names.append("Write")
    out = []
    if names:
        out += ["--tools", ",".join(names)]
    out.append("--disable-slash-commands")
    uses_user_mcp = any(str(t).startswith("mcp__") for t in tools or []) and not mcp_config
    if not uses_user_mcp:
        out.append("--strict-mcp-config")
    return out


class ClaudeCode(Adapter):
    name = "claude-code"
    default_binary = "claude"
    fallback_binaries = (os.path.expanduser("~/.local/bin/claude"),)

    def build(self, binary, role, effort, prompt_file, run_dir, cwd, add_dirs=()):
        conf = self.role(role)
        level, native = self.effort(effort)
        argv = [binary, "-p", "--model", conf["model"], "--effort", native, "--output-format", "json"]
        tools = conf.get("tools")
        if tools:
            argv += ["--allowed-tools", ",".join(scoped_tools(tools, run_dir))]
        for d in [run_dir] + list(add_dirs):
            argv += ["--add-dir", d]
        if self.pconf.get("permission_mode"):
            argv += ["--permission-mode", self.pconf["permission_mode"]]
        if conf.get("mcp_config"):
            argv += ["--mcp-config", conf["mcp_config"]]
        isolate = self.pconf.get("isolate", role in ISOLATED_ROLES)
        if isolate:
            argv += isolation_args(tools, conf.get("mcp_config"))
        argv += list(self.pconf.get("extra_args") or [])
        notes = []
        if level != effort:
            notes.append("effort %s clamped to %s (effort_levels %s)" % (effort, level, list(self.supported_levels())))
        env = dict(ISOLATION_ENV) if isolate else {}
        env.update(self.pconf.get("env") or {})
        for name in self.pconf.get("unset_env") or []:
            env[name] = None
        return Invocation(argv, stdin_path=prompt_file, env=env, cwd=cwd, notes=notes)

    def parse_output(self, stdout_text, invocation):
        """resolved_model (the model with the most output tokens), models_seen, session_id, cost."""
        try:
            result = json.loads(stdout_text.strip().splitlines()[-1]) if stdout_text.strip() else {}
        except ValueError:
            return {}
        if not isinstance(result, dict):
            return {}
        usage = result.get("modelUsage") or {}
        out = {"session_id": result.get("session_id"), "cost_usd": result.get("total_cost_usd"),
               "is_error": result.get("is_error"), "duration_ms": result.get("duration_ms"),
               "num_turns": result.get("num_turns")}
        totals = {}
        for row in usage.values():
            for key in ("inputTokens", "outputTokens", "cacheReadInputTokens", "cacheCreationInputTokens"):
                totals[key] = totals.get(key, 0) + int((row or {}).get(key) or 0)
        if totals:
            out["usage"] = totals
        if usage:
            ranked = sorted(usage.items(), key=lambda kv: -(kv[1] or {}).get("outputTokens", 0))
            out["resolved_model"] = ranked[0][0]
            out["models_seen"] = [k for k, _ in ranked]
        return out

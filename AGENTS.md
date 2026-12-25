# Instructions for coding agents and contributors

HOI4 Live Tools is an MCP server that lets an outside agent play and test Hearts of Iron IV live, like a player.
Start with the [README](README.md) and [docs/README.md](docs/README.md). Local machine workflow (work folder, live
state command, merge and test queues): `CLAUDE.local.md` when present; it is not in Git.

## Objective and bar
- The agent wins campaigns the way a skilled human player does: overwhelming, on time, every domain managed
  (land, air, navy, economy, research, diplomacy, espionage), for any country and with mods. The benchmark is
  skilled human play and our best runs, never the game AI. The goal past any plan is world conquest.
- Done means: a mechanism in the runtime, wired to its caller, a regression test, the gate, and a game record that
  shows the effect plus its knowledge row (the five steps: the `land-a-fix` skill; invoke it before answering "is it
  done?"). Passing tests alone is not done. A capability nobody calls is not a capability.

## Layout
- `native/`: the Rust runtime (memory reads, input, executor, MCP server). macOS first; Linux via `native/layouts/`.
- `inproc/`: the in-game command module (macOS, C); off unless the game is started with it.
- `hoi4_live/`: the Python package (`hoi4-live` install, doctor, play, report; the planner; the play proxy).
- `skills/`: shipped agent skills: [playbook](skills/hoi4-campaign-playbook/SKILL.md) (with `plan.schema.json`),
  live campaign, [strategist](skills/hoi4-strategist/SKILL.md).
- `scripts/hoi4facts/`: game-fact CLI and the plan-key reconcile; `tests/`: Python tests.

## Rules that bind every session
- Secrets: nothing runs on the owner's Claude API key. Never read, print or copy stream keys, OAuth tokens or API
  key files.
- Runs: no hand orders in the game during a campaign; fixes reach the agent as code or as a plan change the owner
  decided. Nobody ends, pauses or restarts a run or stream, or closes the game, without the owner's word.
- One game instance. Check process ownership (creation time, executable), not a PID alone; never take over or close
  an unrelated game. Never list every process (`ps aux`); ask for the process you need by name.
- PLAY is the default and refuses test tools. Explicit TESTING opens every tool, including the console, without
  FAIR/META checks. A CAMPAIGN uses a standing plan and follows FAIR unless the plan says META.
  Campaigns forbid console commands, save editing, reload-to-undo and
  hidden enemy information; automation never calls a test tool; the in-game module posts only player commands.
- Nothing hardcoded: costs, caps and thresholds come from game files or live state. No bare-number play rules;
  timing is a computed choice. Never copy the game AI.
- Builds: never reuse offsets across platforms or builds; unknown builds and torn reads fail (`unsupported_build`).
  Updates follow [docs/GAME_VERSIONS.md](docs/GAME_VERSIONS.md).
- Evidence: say "written" for code, "proven" only for what ran against the game. Scope claims to records read.
- Portability: Python 3.9+, stdio MCP, stdout is protocol JSON only; native APIs behind `hoi4_live/platform/`.
- Live testing uses only this project's own tools and runtime; no other live-testing server as base or fallback.
- Licence: PolyForm Noncommercial 1.0.0. Never call the project "open source" or Apache in new text; say "free".
  Monetised use is the owner's alone.
- Fix root causes in tools or strategy; record lessons as principles, never as a restated rule.

## Checks
```sh
python -m unittest discover -s tests -v
python scripts/hoi4facts/plan_keys.py check          # every plan key has one reader
python scripts/gen_tool_reference.py --check        # docs/TOOL_REFERENCE.md matches the tool schema
cargo fmt --manifest-path native/Cargo.toml --check
cargo clippy --manifest-path native/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path native/Cargo.toml --locked
```

## Git
- Commits carry the owner's configured identity and never a Co-Authored-By, "Generated with" or other AI
  attribution line (commits, pull requests, release notes).
- No push without an audit of the full reachable history; never push `--all`, `--mirror` or unrelated tags.
  Never force push, reset or clean in a way that loses work, or delete a branch with unmerged work.
- Keep game files, saves, recordings, call logs, journals, dumps, credentials, private mod data and personal paths
  out of Git. Third-party code keeps its licence, NOTICE entry and file headers.
- Releases: [docs/dev/RELEASING.md](docs/dev/RELEASING.md); the workflow only creates drafts.

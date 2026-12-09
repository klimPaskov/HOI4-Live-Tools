# Instructions for coding agents and contributors

HOI4 Live Tools is an MCP server that lets an AI agent play and test Hearts of Iron IV live. Start with the
[README](README.md) and the [documentation index](docs/README.md); development records are under
[docs/dev/](docs/dev/README.md).

## Layout

- `native/`: the Rust runtime (memory reads, input, the executor, the MCP server). macOS is the primary platform;
  Linux reads through per-build tables in `native/layouts/`; the Windows adapter is in progress.
- `inproc/`: the experimental in-game command module (macOS, C). Off unless the game is started with it.
- `hoi4_live/`: the Python package: the `hoi4-live` command (install, doctor, play, report), the play supervisor and
  the `hoi4-live-play` proxy, and the Windows screen-reading server.
- `skills/`: the [campaign playbook](skills/hoi4-campaign-playbook/SKILL.md) (strategy, the plan schema, shipped
  plans) and the [strategist](skills/hoi4-strategist/SKILL.md), which writes and reviews campaign plans.
- `scripts/`: game-file facts (`scripts/hoi4facts/`), the strategist, build-variant and migration tools, release
  packaging.
- `install.py`, `install.sh`, `install.ps1`: the installer and the one-line wrappers.

## Rules

- **Two session kinds.** Every session starts in TESTING mode, the default and main mode (the agentic modding
  workflow): every tool is open, console, effects, events and logs included, and no FAIR/META rule is checked. A
  CAMPAIGN starts only with a standing plan (`hoi4_plan`, `hoi4-live play`); its rules (FAIR unless the plan says
  META) apply to every action.
- **Fair play in a campaign.** Campaigns use no console or debug commands, no save editing, no reload-to-undo and no
  hidden enemy information. Campaign automation (the executor, the autopilot) never calls a test tool by itself. The
  agent may still call one explicitly during a campaign; that use is allowed and marks the run (`test_marks.jsonl`,
  `hoi4_session`, `hoi4_status`), and a marked run is never bar evidence and never a FAIR showcase. The in-game module posts only commands a player could give, through the game's own checks,
  in single player only.
- **Nothing hardcoded.** Costs, caps and thresholds come from the game's files or live state, so other versions and
  mods work. No bare-number play rules.
- **Ownership.** Check process ownership (creation time, executable), not a PID alone. Never take over or close a
  user's unrelated game. Never change a system security setting, re-sign the game or run as root.
- **Builds.** Never reuse offsets across platforms or builds. Unknown builds and torn reads fail explicitly
  (`unsupported_build`). A new game build is brought up as described in [docs/GAME_VERSIONS.md](docs/GAME_VERSIONS.md).
- **Evidence.** Offline tests are not live evidence. Say "written" for code and "proven" only for what ran against the
  game. A tool or module family is used automatically only after its live test passed
  ([docs/dev/LIVE_VALIDATION_QUEUE.md](docs/dev/LIVE_VALIDATION_QUEUE.md)).
- **Portability.** Python 3.9+, stdio MCP, stdout is protocol JSON only (logs to stderr or files). Native APIs stay
  behind `hoi4_live/platform/`; no eager Windows-only imports in portable code.
- **Live testing.** HOI4 Live Tools is the live game testing tool. Test live game behaviour with its own tools and
  runtime; never install, run, vendor or recommend another live-testing MCP server as an integration, a fallback or a
  base to migrate to.

## Checks

```sh
python -m unittest discover -s tests -v
python scripts/hoi4facts/plan_keys.py check
python scripts/gen_tool_reference.py --check        # docs/TOOL_REFERENCE.md matches the tool schema
cargo fmt --manifest-path native/Cargo.toml --check
cargo clippy --manifest-path native/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path native/Cargo.toml --locked
```

When a tool's schema changes, rebuild the catalogue (`python3 scripts/hoi4facts/tool_schemas.py build`) and the
reference (`python3 scripts/gen_tool_reference.py > docs/TOOL_REFERENCE.md`).

## Git

- Pull requests with tests, merged by squash once the checks pass. Never force push, never reset or clean in a way
  that loses work, never delete a branch with unmerged work.
- Never add Co-Authored-By, "Generated with" or any other AI attribution line to commits, pull requests or release
  notes.
- Keep game files, saves, recordings, call logs, journals, dumps, credentials, private mod data and personal paths
  out of Git. Audit the full reachable history of anything pushed; never push `--all`, `--mirror` or unrelated tags.
- Third-party code keeps its licence, its NOTICE entry and the headers of files derived from it. A derived file's
  header points to its licence file and to `native/PROVENANCE.md`; the licence files, NOTICE and PROVENANCE.md hold
  the attribution.
- Releases: [docs/dev/RELEASING.md](docs/dev/RELEASING.md). The release workflow only creates drafts; a maintainer
  publishes.

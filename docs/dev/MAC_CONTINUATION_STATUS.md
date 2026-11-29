# Mac continuation checkpoint — 24 October 2026

The public Rust preview has recorded native 1080p component evidence for structured
own-country reads, Research/Focus handoffs, production changes, durable daily
plans, construction opening, template selection, Find navigation and one-point
placement. No clean two-year Luna run or complete Germany, China or Poland
campaign has been accepted. Mixed-plan and wider warfare automation remain open.

The latest Linux check reached the actual 1920×1080 game using the pinned
unified GL profile, but its one Research transit still timed out at five seconds.
Three bounded historical samples showed changing own-root animation values;
all remained in transition. Dispatch took 21 ms and readback 4,951 ms. No retry,
Research-close, replay or late settlement followed. Ordinary closure and the
independent audit passed, with no owned game, grant or lease remaining and
unchanged global FEX inputs. No video was recorded. This does not change the
native Mac campaign requirement. See [the animation check](CLAUSEWITZ_VALIDATION.md#fex-bounded-animation-diagnostic--24-october-2026).

A fresh noninteractive Mac task-port preflight still returned -60007. It
launched no game, displayed no authorization UI and changed no shared policy.
Native Mac memory access remains externally blocked pending local authorization.

Earlier Linux no-game controls isolated a mixed-loader GL mismatch and qualified
a private unified GL definition in both tested context methods. Six controls
succeeded and two stock GL1 controls remained typed failures. The new explicit
Rust launcher profile is separately hash-pinned; broader gameplay and
performance remain unqualified. See
[the graphics controls](CLAUSEWITZ_VALIDATION.md#fex-mixed-loader-graphics-controls--24-october-2026).

The preceding Linux diagnostic still failed on a four-CPU, 8 GB VM: its one Research
request took 5,004 ms, including 24 ms dispatch and 4,931 ms readback. The observer
returned 48 complete Idle results and 98 transition rejections naming the Research
panel; only the last pair `[0,1]` is retained. No settled Research result, retry,
replay or later settlement was accepted. The setup-only sample had zero process swap,
but cause and final panel state remain unknown. The shorter private lease passed
its live handoff after an earlier pre-input refusal. Ordinary closure and the
independent exit census passed; all game processes and authority are closed.
Linux component checks do not replace native Mac campaign recordings. See the
[capacity comparison](CLAUSEWITZ_VALIDATION.md#fex-transition-origins-and-capacity-comparison--24-october-2026)
and [current next work](LINUX_RUST_HANDOFF.md#next-work).

## Memory access no longer needs renewal

The task-port "lapses" noted below (status -60007 after about 10 hours) came from
the tool's own preflight, which asked about `system.privilege.taskport`. macOS
judges a binary signed with the debugger entitlement on
`system.privilege.taskport.debug` instead, which a `_developer` member holds with
no password and no timeout while Developer mode is on. The preflight now asks
about the right that applies to the running binary: the `.debug` right for a
signed build, the plain right for an unsigned one. A signed build therefore needs
Developer mode, `_developer` membership and the signature once, and no periodic
`security authorize -u`. The port request itself is bounded to five seconds and
is not repeated while the system holds it open.

## 25 October update

A noninteractive `system.privilege.taskport` query (same flags as the Rust
preflight) returned 0 from a normal user shell; Developer mode is enabled and the
user is in `_developer`. This is a process-context observation, not live evidence:
re-run the Rust preflight from the owning session before the decimal-character gate.
Host checks: 2,310 Rust tests pass in release mode; the venv Python suite passes
956 tests (37 skips). The system `python3` lacks numpy/cv2, so run the suite with
`.venv/bin/python`. Private disk cleanup reclaimed about 74 GB of free space
(Cargo `target` caches, duplicate screenshots, Codex/Docker caches). No campaign,
two-year run or recording was produced in that session.

Later on 25 October a private Haiku medium run (FAIR Germany, native 1920x1108, 68-tool
native server) played 1 Jan 1936 to 2 Jan 1938 in two sessions, 415 calls, 31 errors, about
17-26 real minutes per game year. It is **not** an acceptance pass: a tool restart killed the
broker, recorder and display holder mid-run (game survived, resumed), the foreground was
repeatedly taken, and play left political power, divisions, naval production, special projects
and doctrines unmanaged. See the private OUTCOME note; fix tooling and the brief first.

**Update (late 25 October):** four more private Haiku runs of the same gate followed. Attempts 1-3 each ended in
a frozen input journal (a 5 s focus deadline mid-pan; a research settle that required all other slots unchanged; an
unresolved plan-runner focus intent that retries could not settle). Fixed: 12 s up-front action deadlines, scoped pure settle
rules (`settle.rs`, `research::settle`), a baseline-free retry settle for focus/research and bounded `torn_read` retries
in settlement (2,352 Rust tests pass). Attempt 4 then played 1 Jan 1936 to 3 Mar 1938 in about 39 minutes (about 18 real
minutes per game year at speed 3) with 651 calls, no uncertain action, no freeze and one final pause, recorded at native
1920x1108. It is a reliability result only: management quality was far below the playbook (idle factories, unassigned
divisions, no generals, no navy/air/espionage/special projects). `hoi4_country_status` (top-bar text read) matched the screen
for all eight fields in a live check. No acceptance, showcase or recording of a campaign is claimed.

**Update (26 October, early hours):** new management tools were built and checked live at native 1080p:
`hoi4_commanders` (names and assignments; skill/traits stay null), `hoi4_army_commander` typed pre-checks,
`hoi4_wars` Stage A (borders, occupation, coverage heuristic; war participants not read), `hoi4_army_assign`
(new army, or fold unassigned divisions into the standing army by RIGHT-clicking its card with exactly those
divisions selected; refuses `selection_mismatch` before the click when the box also takes another army's
divisions, tries up to seven boxes), standing-plan construction by state name (the old runner silently dropped
names), `stop_on_date`, research/focus fallbacks and a validated Germany plan template
(`skills/hoi4-campaign-playbook/plans/`, `scripts/validate_plan.py`). 2,417 Rust tests pass. A stricter two-year
gate with these tools ran reliably (no freeze) but left alarms open; the final rerun is waiting on macOS
task-port reauthorization (the right's 10-hour timeout expired: -60007; it needs a local password prompt).

**Update (26 October, morning):** the macOS server now exposes 119 tools (`docs/dev/TOOLS_MACOS.md`, generated), 2,641 Rust
tests pass. Checked live at native 1080p: special projects (six tools), template editor, equipment/ship designs and production
retargeting, naval missions/regions/admirals/fleets and naval production, air wings/rebase/missions, diplomacy by tag with trade,
war goals and declare war, resources/shortages/industry/economy detail, supply (state side validated against the game's formula),
templates and commander stats, front/encirclement planner, server-side date stop (offline-tested), reads of doctrines, MIOs,
intelligence, fleets, convoys, air and designs. Not live-validated (19 tools marked UNVALIDATED, queue in
`docs/dev/LIVE_VALIDATION_QUEUE.md`): peace conference actions, doctrine adoption, agency/operatives, MIO actions, fleet merge/split/
balance/reserve/delete/assign, naval invasion, faction create/leave, incoming proposals. Known gaps: per-division supply percentage
unconfirmed on screen, trade deals/manpower/stability/war support exact values not in memory, per-wing air controls.
The macOS task-port right expired at about 09:19; the next live session starts with `security authorize -u system.privilege.taskport`
(the user approves the dialog), then the queue, then the strict gate and the recorded Germany FAIR campaign.

## Ordinary cancellation checkpoint

The later ordinary Find-button component passed with one move/click in 603.114 ms;
same-ID historical replay took 144.838 ms and appended no journal row. The complete
baseline/queue stayed unchanged. Its 1920×1108 H.264 recording explicitly stopped
and finalized with 1,609 matching encoded/decoded frames and capture callbacks.
All leases, grants, servers and recorders are closed. The next decimal gate refused
during startup on macOS task-port authorization (-60007), before any grant, lease
or input. The system also stopped that recording (-3821); it remains failed.
Offline source checks now pass 2,158 Rust tests, 327 optimized checks, the full
Python suite, four-target strict checks, release and unchanged unbound stdio.
The combined construction actor remains private and unqualified.

The default-off cancellation source passed 2,015 Rust tests, 130 optimized fixtures,
956 workspace Python tests (37 skips), strict all-target checks on four platforms,
release and unchanged 28-tool unbound stdio. Its recorded one-Escape action and
separate zero-input replay are described below. These are component checks;
construction standing plans and advancing-time acceptance remain unfinished.

## Preceding published placement checkpoint

`0b963fb` passed all nine CI jobs across macOS, Linux and Windows. Its default-off
`hoi4_construction_place` qualification retains original point, target and full
queue identities, checks the complete typed direct-GUI route and verifies one
exact +1 effect after a single ordinary click. Replay returns a historical
receipt without input. Unknown paths refuse; no possible-input retry is allowed.

The recorded private component increased an own Brandenburg military-factory
queue from 1 to 2. Its 17-call driver took 4.661 seconds including guards;
placement took 2.326 seconds and replay 72.178 ms. There was no activation,
cursor displacement, keyboard input, clock action, worker, screenshot or
observation pause. Native H.264 recording finalized at 1920×1108, 93.211667 seconds,
with 2,737 encoded/decoded frames and 2,737 complete capture callbacks. The owned
session later exited 0 before its original fixed expiry; default settings stayed
unchanged. See [the placement contract](MAC_CONTROLLER.md#construction-placement-qualification).

Source checks passed 1,941 Rust tests and 956 workspace Python tests (37 skips),
four-target strict checks, release build and unchanged 28-tool unbound stdio.
Another 149 optimized fixtures passed on byte-identical private code. These are
offline checks, separate from the recorded component. The 38 unrelated legacy
Python/package/test WIP paths remain untouched.

## Private continuation and retained failures

A fresh owned native Mac session started at 1920×1080, Normal difficulty,
historical AI and vanilla rules. It later closed with exit 0 through its verified
supervisor's owned SIGTERM cleanup; default settings stayed unchanged. The
conditional window-restore watcher detected a later change in the Docker window
position and preserved it. No live grant, lease, game client or recorder remains.
The last task-port check refused with -60007. Future gates need fresh ownership,
authorization and an original lifetime; never reuse the closed session's bounds.

- The first opener harness refused before input because its lease holder differed.
- The corrected opener sent one verified ordinary T, then its harness mishandled
  a nullable diagnostic field. A separate zero-key continuation verified both
  historical replay and the already-open path without repeating T.
- The first cancellation gate verified an inactive no-op, its historical replay
  and one ordinary template-selection click. Selected cancellation then refused
  before Escape because a GUI lifetime collection was nonempty. Its recording
  hit the storage guard; the decodable video does not make that recording gate
  successful.
- A later cancellation gate refused before intent or Escape at the owned outer
  event-receiver check. Its 11 RPCs included one error, zero game input and zero
  journal rows; lease release and MCP EOF were clean. Its component recording
  finalized at 1920×1108, 108.873333 seconds, 3,200 encoded/decoded frames and 3,199
  independent complete callbacks. The counter difference is retained.
- Read-only diagnosis identified one exact hidden plane-selection lifetime object
  and the owned HotkeyManager forwarding path for ordinary Escape. A subsequent
  read-only binding check refused because the renderer source list changed
  between fresh snapshots. No key or intent was sent. The private fix retains
  the original close target and callback while recomputing the complete current
  keyboard predicate; the subsequent ordinary action result follows below.

The next private gate sent one ordinary Escape and received a Verified receipt
in 686.065 ms, with canonical inactive selection and exact complete-queue
preservation checked within that attempt. The harness then compared raw queue
observations, including their changing `freshness` metadata, and stopped. Both
complete typed queue projections are equal; the raw failure remains preserved.
There were 12 RPCs, zero RPC errors, one Escape, no historical replay, and exactly
one Dispatching → Verified journal pair. Lease release and MCP EOF exited cleanly.
The native recording finalized at 1920×1108, 64.770 seconds, 1,906 encoded/decoded
frames and 1,906 independent complete callbacks, with explicit stop and exit 0.

A separate historical-only continuation passed with cancellation permission
disabled and the old qualification deadline unchanged. Its 19 RPCs took 2.417
seconds with zero errors; replay took 76.368 ms and sent no input. The complete
baseline, inactive selection, cursor and original two-row journal bytes/mtime
stayed unchanged. Native recording finalized at 1920×1108, 33.881667 seconds and
993 encoded/decoded frames, matching all 993 complete callbacks. Both phases'
grants, leases, MCP servers and recorders are closed. The game has not advanced;
there is no real-time-per-game-year result.

## Continue from here

The separate Linux FEX Rust-adapter trial also closed. Its one Research opener
timed out, leaving one uncertain Intent without a Verified receipt; a later
visible panel was not promoted. Preserve that failure while investigating
rendering/input delay. The internal retained queue foundation passed 21 fixtures
on both the Mac host and actual ARM Linux, with no action or worker permission.
The later GL1 frontend attempt failed during graphics initialization with Missing
GL version and SIGSEGV; ordinary close also failed. Its exact owned processes,
including a forked crash process missed by the helper, were separately closed.
The fresh no-recorder GL0 trial also timed out at the original Research deadline,
with a shown root still in transition [0, 1]. Its oversized frontend diagnostic
blocked helper cleanup before a close intent; a separate ordinary close exited
the game, and exact resource cleanup finished without a game signal. Both failures
are retained. No game or input authority remains. The internal queue now also offers an opt-in
typed Linux selection read in that same witness, with default readers unchanged.
Current standalone checks pass 2,286 Rust tests, four-target strict checks,
release and unchanged 28-tool unbound stdio; actual ARM Linux passed 32 optimized
queue/selection fixtures. The workspace Python suite passed 956 tests (37 skips).
Another 18 optimized fixtures passed on actual ARM Linux for the internal
navigation-only Research transit. It retains the original Focus/production goal
without an empty Research slot dependency; executable routing, worker permissions
and persisted journals remain unchanged.
These checks do not qualify the private composite worker or a live campaign.

A later lower-decoration 1080p Linux diagnostic stopped during menu setup before
Start or Research input; it provides no new Research-latency result. Its compact
metadata allowed ordinary close with oversized telemetry, but full cleanup hit
an exit-time descendant census race. Independent cleanup closed the exact owned
display resources without a game signal. No live authority remains. A separate
offline correction passed 111 mocked helper fixtures; live qualification remains
open. Preserve the menu refusal and original cleanup failure.

The new retained Linux typed Research reader also passed 30 optimized sparse
fixtures on actual ARM Linux without a game or input. It preserves original
ownership, membership and caller deadlines; it grants no executable navigation
or worker permission.

The internal Linux ordinary-navigation stage now has a separate durable journal,
once-only stationary W adapter and post-idle original-scope readback. Actual ARM
Linux passed 56 targeted synthetic fixtures, including transaction and cross-domain
quarantine checks; there was no game or input. Historical receipts grant no current
proof, and input-bearing controller restart recovery is still blocked. Public tools
and mixed-worker permissions remain unchanged; this is not a new live acceptance.

Finish the new decimal-character gate when macOS authorization is available, then integrate
construction into mixed standing plans. Continue with one Luna-medium player,
fresh original scope, complete queue, native geometry and strict once-only
receipts. Complete advancing-time acceptance, shortage repair and warfare
automation before the full campaigns.
All showcase recordings must come from native macOS at 1920×1080 or higher.

Read [the current handoff](LINUX_RUST_HANDOFF.md),
[controller contract](MAC_CONTROLLER.md),
[validation record](CLAUSEWITZ_VALIDATION.md) and
[playbook](../../skills/hoi4-campaign-playbook/SKILL.md).
The former long checkpoint is preserved byte-for-byte in
[the 24 October Mac archive](archive/MAC_CHECKPOINT_HISTORY_20261024.md).
Earlier stop times and process identities in that archive are historical.

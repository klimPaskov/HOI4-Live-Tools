---
name: publish
description: How a change reaches the public repository hoopsmc/HOI4-Live-Tools or the owner's other public repositories (HOI4-Mod-Setup, Agentic-HOI4-Modding), and how GitHub issues are kept. Use for "publish/push this README or docs fix", "open a PR on the public repo", "update the public page", before any git push, when a GitHub issue says something is broken, and when closing, triaging or re-verifying issues.
---
# Publish

**Without asking** (memory publish-autonomously.md): README, docs, routine fixes and reasonable changes, after your
own review. **Ask the owner first**: releases, version tags, release drafts, licence changes, a change of direction,
anything sensitive or with large consequences, deleting history or branches with unmerged work. Follow docs/dev/RELEASING.md for releases and downstream pins.

1. Branch from `origin/master` in its own worktree. Fetch the latest public changes first.
2. Public text: the AGENTS.md rules (licence PolyForm Noncommercial 1.0.0, "free", never "open source"/Apache;
   monetised use is the owner's alone). Confident voice: docs may state real limits, promotional text none
   (memory confident-public-voice.md). IC Graphs gets exactly one credit line (ic-graphs-is-ours.md). Never name
   the retired external live-testing project (no-mention-of-retired-external-project.md). No personal paths, run
   names, working notes, saves, keys or private mod data.
3. Audit before every push, the full new history: `git log --format='%h %an <%ae> %cn' origin/master..HEAD` (all
   the owner's identity), `git log --format=%B origin/master..HEAD | grep -iE 'co-authored|generated with|claude|anthropic'`
   (must be empty), read every file in `git diff origin/master..HEAD` and audit the history as described in docs/dev/RELEASING.md. Then `HOI4_AUDITED_PUSH=1 git push origin <branch>` (the hook blocks
   any other push; never --all, --mirror, --force or unrelated tags).
4. `gh pr create -R hoopsmc/<repo>` with a plain-text body (what changed, why, the issue it closes); no
   attribution line. The coordinator reads the rendered page on GitHub (links, images, tables), then merges.
5. Afterwards check the published documentation and issue status for new discrepancies. Remove the worktree after merge.

Issues (owner, 15 Dec: every open issue fixed, closed with the exact reason, or rewritten; never closed for looks):
- First reproduce or read the record; a product fix goes through the land-a-fix skill, and its PR or commit says
  `Fixes #N` with the exact commit. Close only with that commit or a stated reason (duplicate of #M, not
  reproducible on build X with the record, superseded by Y).
- Re-verified but still open: a dated comment with what was checked and on which build. `gh issue ... -R` always.
- `Fixes #N` only when the PR fully resolves the issue without a game; a fix a game must prove writes `Refs #N` and
  the issue stays open with "fixed in PR #M, unit-tested; to be confirmed in the game".
- A fault found in a game that a user of the public release would see gets an issue (component, build, steps, done).
- Every open issue is re-verified at least every 30 days ("Verified <date> against <commit>: ..."); check for missed
  issues and those still open after their `Fixes` PR merged.

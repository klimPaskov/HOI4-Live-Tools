# Releasing

These packaging steps apply to the released Windows Python package. Run them
from the repository root on Windows. The Rust source remains a development
preview; this guide does not package it or establish its release acceptance.

Do not create a release or change downstream pins until the required live
acceptance passes. Current component tests and offline CI are insufficient.
See [the current acceptance requirements](LINUX_RUST_HANDOFF.md). Source preview
commits can be published separately after tests and a full reachable-history
audit of the exact branch.

## Docs on master never link an unpublished release

README.md and docs/ on master are what a first-time user reads. They never link, and never give as a command, a
release that is not published: a draft's files answer 404 to everyone but the maintainers. Until a release is
published, the docs point the install at the latest published release, and the new release's commands live only in the
release's own docs pull request, which is merged on the day of publication (not in HTML comments: a reader of the
raw file copies them too). On that day remove the "not published yet" lines and check every release link with
`curl -sIL -o /dev/null -w "%{http_code}" <url>` (200 after redirects).

## Checklist

1. **Version.** Set the same version in `hoi4_live/__init__.py`, `pyproject.toml` and the top entry of
   `CHANGELOG.md` (`## <version> - date`). Semantic versioning: a new tool or argument is a minor release, a fix a patch,
   a removed or renamed tool a major one. Update the tool count in `README.md` and `docs/STATUS.md` if it changed
   (`python -m hoi4_live docs` regenerates `docs/tools.md`).
2. **Tests.** `python -m unittest discover -s tests -v`. The top-bar and panel readers need
   the Windows OCR host and the game's files; run the installer tests alone with `python -m unittest discover -s tests -p test_installer.py -v`.
3. **Live check.** Install the candidate into a scratch prefix with the game
   closed. A later game check must use an exact owned test instance; never take
   over a user's unrelated game. Installation selftest and a short scenario do
   not replace campaign acceptance:

   ```
   python scripts/build_release.py --allow-dirty --out %TEMP%\hoi4live_candidate
   mkdir %TEMP%\hoi4live_try && tar -xf %TEMP%\hoi4live_candidate\hoi4-live-tools-<version>.zip -C %TEMP%\hoi4live_try
   python %TEMP%\hoi4live_try\hoi4-live-tools-<version>\install.py --prefix %TEMP%\hoi4live_prefix --register none
   %TEMP%\hoi4live_prefix\app\hoi4-live-tools.cmd selftest
   python install.py uninstall --prefix %TEMP%\hoi4live_prefix
   ```

   The install must end with `server answers: N tools` and exit code 0. On a machine with a game, run one short
   scenario (`hoi4_status`, `hoi4_screen`) through the installed launcher.
4. **Licence.** `LICENSE` is the PolyForm Noncommercial License 1.0.0. `NOTICE` lists the Rust crates compiled into
   the native runtime and the packages the installer fetches; re-check it when `native/Cargo.lock` or
   `requirements.txt` changes (no dependency may be added whose licence conflicts with these terms).
5. **Commit** everything that goes into the archive. `build_release.py` refuses uncommitted changes to payload files.
6. **Build.** `python scripts/build_release.py`. It writes `dist/hoi4-live-tools-<version>.zip` and
   `dist/SHA256SUMS.txt` and prints the SHA-256. The archive is deterministic: the same commit gives the same
   bytes, so a rebuilt file can be compared with the published one.
7. **Pin it in the Agentic HOI4 Modding repository.** In `.tools/mcp/bootstrap_hoi4_live_tools.py` set `RELEASE_VERSION`,
   `RELEASE_URL`, `RELEASE_SHA256`, `RELEASE_SIZE`, and update the same values in the `mcp.hoi4_live.bootstrap`
   component of `hoi4-mod-setup.manifest.json` (the contract test `scripts/test_live_bootstrap_contract.py` fails
   until both agree). Run `python -m unittest discover -s scripts -p "test_*.py"` there.
8. **Publish.** After live acceptance, audit every reachable commit/tag/blob of
   the exact branch and release tag for credentials, private paths, mod data and
   unintended artifacts. Use only explicit branch/tag refspecs; never push
   `private/*`, `--all`, `--mirror` or unrelated tags. Tag and push this repository,
   create the GitHub release `v<version>` with the changelog entry as its
   notes and attach exactly the built `hoi4-live-tools-<version>.zip` and `SHA256SUMS.txt`:

   ```
   git tag -a v<version> -m "HOI4 Live Tools <version>"
   git push origin refs/heads/master:refs/heads/master refs/tags/v<version>:refs/tags/v<version>
   gh release create v<version> dist/hoi4-live-tools-<version>.zip dist/SHA256SUMS.txt --title "HOI4 Live Tools <version>" --notes "<the changelog entry>"
   ```

   Download the asset from the release page and compare its SHA-256 with the pinned value before pushing the
   Agentic HOI4 Modding repository.
9. **Push the dependents** in this order: Agentic HOI4 Modding (CI refreshes its manifest), then HOI4 Agentic Setup
   (its source manifest copy follows the published manifest).
10. **After release.** Record the version in `docs/STATUS.md` and, for a machine that runs agents, run
    `python install.py` from the new archive so the installed copy matches.

## What the release workflow builds

`.github/workflows/release.yml` runs when a tag `v<version>` is pushed, or by hand (Actions > Release > Run
workflow, with the tag name as input) from a branch. It builds:

- `hoi4-live-tools-<version>.zip`: the Python server and the `hoi4-live` command (every system);
- `hoi4-live-native-<version>-macos-arm64.tar.gz`: the native runtime for the current macOS game build, generated
  from the canonical sources and the migration map named in the workflow (`MACOS_MAP`), signed ad hoc with the
  debugger entitlement, plus the experimental in-game command module (`libhoi4live_inproc.dylib`, x86_64 like the
  game under Rosetta) and its README (`MODULE.md`);
- `hoi4-live-native-<version>-linux-x86_64.tar.gz`: the native runtime for Linux (it reads every build that has a
  table in `native/layouts/`);
- `install.py`, `install.sh`, `install.ps1`: the one-line installers. The attached copies of `install.sh` and
  `install.ps1` are pinned to the release they came from (`scripts/pin_installer_version.py`), because a
  pre-release is never GitHub's "latest";
- `SHA256SUMS.txt` over all of them, and a build attestation for each file.

It installs the release from those files with `install.sh` as a last check and then creates the GitHub release as a
**draft**. A version with a pre-release identifier (`1.5.0-beta.1`) is also flagged as a pre-release. Nothing is
public until a maintainer reads the draft and presses Publish; a draft made by hand from a branch creates its tag
only then. The version in `hoi4_live/__init__.py`, `pyproject.toml` and `native/Cargo.toml` must equal the tag.

## What the archive contains

The files listed by `install.py` (`PAYLOAD_DIRS`, `PAYLOAD_DOCS`, `PAYLOAD_FILES`): the package, the campaign skill,
the installer, the launcher, the licence and notice, the readme, changelog and the main docs. Tests, fixtures and
the evidence images stay in the repository.

## Known limits to repeat in the release notes

The Python server drives the game on Windows (and, untested live, on macOS); the native runtime reads HOI4
1.19.4.1 only, on macOS (Apple silicon) and Linux x86_64, and has no Windows adapter; nothing in the install starts
a native game yet (`hoi4-live play` hands the campaign to the coding client through the Python server on Windows and
macOS and names the missing piece on Linux); windowed or borderless at interface scale 1; the screen language of
the game must match the OCR language; no full campaign has been accepted on any runtime (see `docs/STATUS.md`).

## What the first release with the installer needs

1. Merge the installer, doctor and play changes, then set the new version in `hoi4_live/__init__.py`,
   `pyproject.toml`, `native/Cargo.toml` (and `Cargo.lock`) and the top `CHANGELOG.md` entry.
2. Push the tag `v<version>` (the owner does this). The workflow builds, checks the one-line installer against the
   built files, attests and publishes `install.py`, `install.sh` and `install.ps1` beside the archives.
3. On each system, run the README's one-line install from the published release into a fresh account, then
   `hoi4-live doctor` and `hoi4-live play`, and record what each printed. Until this is done the one-line install is
   tested only against release folders in CI.

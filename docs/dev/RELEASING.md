# Releasing

The release workflow packages the Python server, the selected native readers, the one-line installers and their
checksums. Run the candidate against the game on each platform you intend to ship. Before pushing, audit the
full reachable history of the exact branch and tag.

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
8. **Publish.** Audit every reachable commit, tag and blob of the exact branch and release tag for credentials,
   private paths, mod data and unintended artifacts. Push only explicit branch and tag refspecs; never push `--all`,
   `--mirror` or unrelated tags. Pushing the tag starts the release workflow, which builds every archive, checks the
   one-line installer against them and creates a **draft** release; read the draft, then publish it:

   ```
   git tag -a v<version> -m "HOI4 Live Tools <version>"
   git push origin refs/heads/master:refs/heads/master refs/tags/v<version>:refs/tags/v<version>
   ```

   Download the assets from the release page and compare their SHA-256 with the pinned values before pushing the
   Agentic HOI4 Modding repository.
9. **Push the dependents** in this order: Agentic HOI4 Modding (CI refreshes its manifest), then HOI4 Agentic Setup
   (its source manifest copy follows the published manifest).
10. **After release.** Record the version in `docs/STATUS.md` and, for a machine that runs agents, run
    `python install.py` from the new archive so the installed copy matches.

## What the release workflow builds

`.github/workflows/release.yml` creates a Windows draft on a tag push. To include other verified readers, use
**Actions > Release > Run workflow** on the branch and enter the tag and platform selection. Choose
`windows-macos`, `windows-linux` or `all` as appropriate. The draft names any platforms that will follow.
Check the selected archives against the proof records before publishing. The installer downloads and verifies
both the app and the matching reader before replacing either package.

**Keep Latest on the previous complete release during a staged rollout.** Older updaters can replace the app
before discovering a missing native archive. For a partial 1.6.0 release, leave **Set as the latest release**
unchecked at publication (`gh release edit v1.6.0 --draft=false --latest=false`). Verify that Latest still
resolves to 1.5.2. Link the README, release page and Setup manifest directly to the v1.6.0 downloads.
Only attach readers built for that version. Verify their installation and live records, then update the
checksums, attestations and release notes. Once every platform is available, mark 1.6.0 Latest and verify it.

The draft contains the shared files and only the selected runtime archives.

- `hoi4-live-tools-<version>.zip`: the Python server and the `hoi4-live` command (every system);
- `hoi4-live-native-<version>-macos-arm64.tar.gz`: the native runtime for the current macOS game build, generated
  from the canonical sources and the migration map named in the workflow (`MACOS_MAP`), signed ad hoc with the
  debugger entitlement, plus the experimental in-game command module (`libhoi4live_inproc.dylib`, x86_64 like the
  game under Rosetta) and its README (`MODULE.md`);
- `hoi4-live-native-<version>-linux-x86_64.tar.gz` contains the Linux reader for supported builds.
- `hoi4-live-native-<version>-windows-x86_64.tar.gz` contains the Windows reader, `hoi4-live-native.exe`.
- `install.py`, `install.sh`, `install.ps1`: the one-line installers. The attached copies of `install.sh` and
  `install.ps1` are pinned to the release they came from (`scripts/pin_installer_version.py`), because a
  pre-release is never GitHub's "latest";
- `SHA256SUMS.txt` over all of them, and a build attestation for each file.

The workflow tests the packaged Windows reader with the Python server. When Linux is included it also installs the
release from the assembled files with `install.sh`. It then creates the GitHub release as a
**draft**. A version with a pre-release identifier (`1.5.0-beta.1`) is also flagged as a pre-release. Nothing is
public until a maintainer reads the draft and presses Publish; a draft made by hand from a branch creates its tag
only then. The version in `hoi4_live/__init__.py`, `pyproject.toml` and `native/Cargo.toml` must equal the tag.

## What the archive contains

The files listed by `install.py` (`PAYLOAD_DIRS`, `PAYLOAD_DOCS`, `PAYLOAD_FILES`): the package, the campaign skill,
the installer, the launcher, the licence and notice, the readme, changelog and the main docs. Tests, fixtures and
the evidence images stay in the repository.

## Limits to state in the release notes

The release notes repeat the limits [Status](../STATUS.md) lists for the release: which game build each native
archive reads, which systems have MCP client registration and campaigns, and which tool families have not passed a
live test.

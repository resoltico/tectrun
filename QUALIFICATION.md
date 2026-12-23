# Qualification

Run from the Tectrun checkout root with Git and the CPython release in [.python-version](.python-version). Artifact checks through the build and verify commands require committed generator inputs. The builder and tests share the same interpreter. The generated artifacts run with the platform’s native tools.

## Qualification targets and evidence

The workflow configures macOS on Intel and ARM64, Linux on x86-64 and ARM64, and Windows on x86-64 and ARM64. The Windows matrix includes Windows PowerShell 5.1 and the pinned PowerShell 7 LTS and STS editions. A configured job describes the scope to test. Record evidence against the exact source revision and generated bundle that the check exercises.

Use the **Required qualification** run for the candidate commit to check hosted coverage. Record operating-system architecture and engine separately for Windows, since the installer selects payloads by operating-system architecture. Keep service-session tests, standard-user tests, and signed-in language and clipboard checks distinct. Record each tested revision if suite and follow-up runs use different inputs. Report manual console, locale and clipboard checks and fluent review alongside the automated results.

## GitHub checks

| Check | Purpose |
|---|---|
| [Qualification](.github/workflows/qualify.yml) | Runs on pull requests (including drafts), merge groups, pushes to `main`, pushes of tags outside the `v*` filter, and manual dispatch. Branches without an open pull request do not run it automatically; open a draft pull request or dispatch manually. The macOS legs assert the operating-system major version, native architecture, absence of Rosetta translation on Apple Silicon, and stock `/bin/sh` and `/bin/bash` versions before qualifying, and record the measured environment in the job summary. The pinned workflow linter checks GitHub Actions syntax and job references. Native and container jobs exercise the installer behavior. A newer run for the same pull request cancels the superseded run. |
| [Release qualification](.github/workflows/release-qualification.yml) | Runs when a `v*` tag is pushed or manually selected. It checks the tag and either runs Qualification on that exact source commit or verifies bundles from an eligible prior run. The tests use synthetic product releases. |
| [Dependabot](.github/dependabot.yml) | Opens grouped weekly updates for GitHub Actions pins. Python and the native test tool pins are maintained separately. |

Use **Required qualification** as the pull-request status check when configuring branch protection. It succeeds only when workflow lint, POSIX, Linux userlands, and Windows all report success. If a macOS job is cancelled without a runner being assigned (hosted capacity shedding), re-run the failed jobs; that is an infrastructure outcome, not qualification evidence either way.

When changing CPython, update both [`.python-version`](.python-version) and the tag and digest of the Alpine Python image in [Qualification](.github/workflows/qualify.yml).

## Qualify and publish a Tectrun source tag

Release qualification checks a stable tag matching [`VERSION`](VERSION) on the default branch’s history. The tagged commit must contain both workflow files and a `CHANGELOG.md` section headed `## [X.Y.Z] - YYYY-MM-DD` with at least one release-note bullet outside a code fence. See the [product integration guide](RELEASE.md) for a downstream product’s release.

1. Prepare `VERSION` and the dated changelog section on the default branch. Tag the reviewed commit with `vX.Y.Z` and push that tag. The tag push starts fresh release qualification.
2. In the **Release qualification** run for the tag, confirm that **Verify the tagged Tectrun source** and **qualification / Required qualification** passed. Keep the run URL with the release.
3. Publish a GitHub Release from the existing tag using the matching changelog section as its release notes. The workflow retains synthetic qualification bundles in Actions. The source release uses GitHub’s source archives.

With GitHub CLI, set `TECTRUN_SOURCE_TAG` to the qualified tag and `TECTRUN_RELEASE_NOTES` to a file containing that tag’s notes. Then publish from the checkout. The command requires the tag to already exist on the remote. [GitHub CLI release creation](https://cli.github.com/manual/gh_release_create)

~~~sh
gh release create "${TECTRUN_SOURCE_TAG:?Set the qualified source tag}" \
  --verify-tag --title "Tectrun $TECTRUN_SOURCE_TAG" \
  --notes-file "${TECTRUN_RELEASE_NOTES:?Set the release notes file}"
~~~

### Dispatch fresh qualification for an existing tag

Use this route if the tag has no usable fresh release qualification run. Use a checkout whose default branch contains the release-qualification workflow. [GitHub workflow dispatch](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_dispatch)

~~~sh
gh workflow run release-qualification.yml --ref "${TECTRUN_SOURCE_TAG:?Set the Tectrun source tag}"
~~~

Review **Required qualification** in the resulting run.

### Reuse bundles from a qualified run

A fresh release qualification retains the Windows and Unix fixture bundles from its Ubuntu x86-64 job as a GitHub Actions artifact. These bundles support qualification and are separate from product release assets.

To reuse the bundles, set `QUALIFIED_RUN_ID` to the numeric run ID from a successful fresh **Release qualification** run for the same source tag.

~~~sh
gh workflow run release-qualification.yml --ref "${TECTRUN_SOURCE_TAG:?Set the Tectrun source tag}" \
  -f qualified_run_id="${QUALIFIED_RUN_ID:?Set the successful qualification run ID}"
~~~

Review **Reuse qualified bundles** in the resulting run. It requires the same source commit and repository, a successful **Required qualification** job in the selected run’s latest attempt, and that attempt’s unexpired artifact. It downloads by artifact ID, checks the download digest, and verifies both bundles against the tagged checkout. If the artifact is missing or expired, dispatch without a run ID to qualify fresh bundles.

## Local setup

Install Ruff into a virtual environment using the pinned interpreter. On macOS or Linux, start a dedicated `sh -e` session in the checkout and run the setup and platform commands in that same session. An unexpected command failure ends the run. On Windows, use the same PowerShell session for setup and qualification.

~~~sh
qualification_env=$(mktemp -d)
python3 -m venv "$qualification_env"
. "$qualification_env/bin/activate"
python -m tests.qualify --install-ruff
python -m tests.qualify
~~~

~~~powershell
$ErrorActionPreference = 'Stop'
$qualificationEnv = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$qualificationBasePython = (Get-Command python -CommandType Application -TotalCount 1).Source
& $qualificationBasePython -m venv $qualificationEnv
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$python = Join-Path $qualificationEnv 'Scripts\python.exe'
$env:PATH = (Split-Path $python) + ';' + $env:PATH
& $python -m tests.qualify --install-ruff
if ($LASTEXITCODE) { exit $LASTEXITCODE }
& $python -m tests.qualify
if ($LASTEXITCODE) { exit $LASTEXITCODE }
~~~

`tests.qualify` is the qualification entry point. Its default lane runs Ruff checks and formatting over project `.py`, `.pyi` and `.pyw` files, checks negative lint controls, and requires a complete nonempty portable suite. Ruff does not need a writable checkout or cache. Set `PYTHONDONTWRITEBYTECODE=1` if you also want Python to avoid attempting bytecode-cache writes. `python -m unittest discover` runs the portable tests without the lint gate. Select a native lane explicitly with `--posix SHELL` or `--windows POWERSHELL --disposable-registry`.

Ruff’s pin, `py315` target, `ALL` rule selection and exceptions live in [pyproject.toml](pyproject.toml). The gate rejects nested Ruff configuration and inline lint and formatting bypasses in the files it checks. ShellCheck checks the generated scripts and both shell harnesses. shfmt checks the POSIX fragments and both shell harnesses. PowerShell compatibility checks and the console-output exception are in [PSScriptAnalyzerSettings.psd1](tests/PSScriptAnalyzerSettings.psd1). The [remaining tool pins](tests/toolchains.json) cover ShellCheck, shfmt, PSScriptAnalyzer, Pester and both PowerShell 7 test engines.

ShellCheck is GPL-3.0. PowerShell, Ruff and PSScriptAnalyzer use the MIT license. CPython uses the PSF terms. shfmt is BSD-3-Clause and Pester is Apache-2.0. Tectrun obtains these tools separately. [shfmt license](https://github.com/mvdan/sh/blob/master/LICENSE) · [Pester license](https://github.com/pester/Pester/blob/main/LICENSE)

## macOS and Linux

Run the reference checks from the checkout using the environment set up above. This recipe requires `/bin/bash` and, on Linux, `/bin/dash`. The native suite uses `/bin/sh` for its fixture scripts and searches its fixture directory, `/usr/bin`, and `/bin` for commands. The [POSIX runtime tools](RELEASE.md#posix-runtime-requirements), including `setsid` on Linux, must be available in those system directories. On other Linux environments with that tool layout, use `python -m tests.qualify --posix SHELL` with the full path to an installed POSIX shell. The dedicated container lanes below cover stock Alpine and Fedora.

~~~sh
work=$(mktemp -d)
revision=$(git rev-parse HEAD)
python -m tests.tools "$work/tools"
for profile in minimal-unix versioned-rooted; do
  output="$work/$profile"
  python -m tectrun build --profile "examples/$profile.toml" \
    --tag v1.2.3 --product-revision "$revision" --output "$output"
  python -m tectrun verify --profile "examples/$profile.toml" \
    --tag v1.2.3 --product-revision "$revision" --output "$output"
  "$work/tools/shellcheck" --shell=sh "$output"/*.sh
  python -m tests.quick_body "$output/quick-install.sh" > "$work/quick-body.sh"
  "$work/tools/shellcheck" --shell=sh "$work/quick-body.sh"
  for script in "$output"/*.sh; do /bin/sh -n "$script"; done
done
"$work/tools/shellcheck" --shell=bash tests/posix-lane.sh
"$work/tools/shellcheck" --shell=sh tests/linux-userland.sh
"$work/tools/shfmt" -ln posix -i 4 -ci -d posix/
"$work/tools/shfmt" -ln bash -i 4 -ci -d tests/posix-lane.sh
"$work/tools/shfmt" -ln posix -i 4 -ci -d tests/linux-userland.sh
test_shell=/bin/sh
if [ "$(uname -s)" = Linux ]; then test_shell=/bin/dash; fi
export TECTRUN_TEST_REVISION="$revision"
/bin/bash tests/posix-lane.sh "$test_shell" python
/bin/bash tests/posix-lane.sh /bin/bash python
if /bin/bash tests/posix-lane.sh /bin/bash /usr/bin/true; then
  printf '%s\n' 'The harness accepted a premature successful exit.' >&2
  false
fi
~~~

The Bash harness requires a completion marker. The final control must reject an interpreter that exits zero without running the corpus. Tests build and verify manifest-bound bundles in a temporary directory, isolate HOME and inject controlled public transfer outcomes through fixture curl.

On WSL, use an ext4 workspace and output directory, such as a work directory under the Linux home directory. For a shared-checkout control, check the same clean Windows worktree from Windows Git and WSL Git. Test unsupported atomic publication separately on the Windows mount and check that no output or staging directory remains.

On systems with an affected uutils `mkdir`, point `TECTRUN_TEST_MKDIR` at the absolute executable path of a conforming provider for the native corpus. The suite supplies it as `mkdir` in each fixture PATH. Test refusal with the stock provider separately. [POSIX runtime requirements](RELEASE.md#posix-runtime-requirements)

### Linux distribution coverage

| Environment | Scope |
|---|---|
| Ubuntu 24.04, x86-64 and ARM64 | Full POSIX corpus under dash and Bash. |
| Alpine, ARM64 | Stock BusyBox userland smoke and full POSIX corpus in the pinned CPython image for Alpine. |
| Fedora, ARM64 | Stock-image refusal for missing `cmp`, followed by install, update, PATH restoration and offline uninstall with the runtime prerequisite provided. |

The [Linux userland workflow](.github/workflows/qualify.yml) pins the container images. It builds and verifies the fixture bundles on the host. The unprivileged userland smoke runs without a network or a Python test setup inside the stock image. After each install or update, a fresh shell sources the fixture startup file and checks that PATH selects the installed command. The Fedora refusal must report the missing command and leave the install directory absent. Both the refusal and the full lifecycle verify the original startup file byte for byte using its digest. The Alpine controls suppress PATH setup on the first install or append a NUL after uninstall. Neither can emit a completion marker. The scenarios cover the container userspace and synthetic releases. Qualify the exact downstream executable and any host policy relevant to that product separately. See [Linux compatibility](RELEASE.md#linux-compatibility).

## Windows

Run the native suite only in a disposable Windows account or VM. The suite edits that account’s user PATH and restores the original raw value. Give overlapping full suites independent disposable Windows identities. The fixture verifies the selected PowerShell host uses the private scratch root before executing Quick Install, including early refusals. For SYSTEM hosts it restricts that directory to SYSTEM and Administrators and sets the process-scoped SystemTemp alongside TEMP and TMP. Use a short writable test root to keep ordinary paths separate from overlong component and aggregate path cases. The .NET Framework command-line C# compiler builds the fixture executables.

The Windows matrix uses inbox Windows PowerShell 5.1 and the PowerShell 7 LTS and STS ZIP releases in [the toolchain pins](tests/toolchains.json). The static analyzer checks syntax and command compatibility. The native Core lanes cover the ZIP distributions.

The analyzer invocation uses CI’s process-scoped policy for the reviewed qualification script in a disposable environment. Follow your organization’s execution policy. If the test directory would be too long, set `$work` to a short location before creating it. If you plan to use the standard-user launcher, choose a location its account can read and traverse for the engine binaries. [PowerShell execution policies](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_execution_policies)

~~~powershell
$work = Join-Path ([IO.Path]::GetTempPath()) ('trq-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
$null = New-Item -ItemType Directory -Path $work
$tools = Join-Path $work 'tools'
$fixture = Join-Path $work 'fixture'
$native = Join-Path $work 'native'
$null = New-Item -ItemType Directory -Path $native
python -m tests.tools $tools
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$revision = git rev-parse HEAD
if ($LASTEXITCODE) { exit $LASTEXITCODE }
python -m tectrun build --profile examples/versioned-rooted.toml --tag v1.2.3 --product-revision $revision --output $fixture
if ($LASTEXITCODE) { exit $LASTEXITCODE }
python -m tectrun verify --profile examples/versioned-rooted.toml --tag v1.2.3 --product-revision $revision --output $fixture
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$env:TECTRUN_TEST_MODULES = Join-Path $tools 'modules'
Remove-Item -LiteralPath Env:\PSModulePath -ErrorAction SilentlyContinue
$desktop = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
$pins = Get-Content -LiteralPath tests/toolchains.json -Raw | ConvertFrom-Json
$editions = @($desktop) + @(
  foreach ($pin in $pins.powershell.PSObject.Properties.Value) {
    Join-Path $tools "powershell\$($pin.version)\pwsh.exe"
  }
)
foreach ($edition in $editions) {
  & $edition -NoProfile -ExecutionPolicy Bypass -File .\tests\powershell-check.ps1 -Bundle $fixture
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
  python -m tests.qualify --windows $edition --temp $native --source $revision --disposable-registry
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
~~~

Run the standard-user cases in addition to the full native suite. They cover ACL denial, long-path behavior, interrupted uninstall and failed rollback. When signed in under a disposable standard account, run each `tests.qualify --windows` command again with `--standard-user` to select this subset. To launch a separate standard account from an elevated process in a disposable VM, use the command below. The base CPython executable and all PowerShell executables must be readable and executable by the separate account. The worker checks the disposable account’s identity and access to its user registry and must return a completion record. The SYSTEM launcher loads the account’s profile before starting the worker.

~~~powershell
.\tests\windows-standard.ps1 -DisposableVm -Python $qualificationBasePython -Edition $editions -SourceRevision $revision
~~~

The launcher gives each edition its own worker and a ten-minute default budget. On timeout it terminates the Windows job and waits for its descendants to exit before removing the disposable profile, account and workspace. The failed edition’s captured output accompanies the error. Use `-WorkerTimeoutSeconds` for a bounded timeout control in a disposable VM.

If the supervisor is stopped abruptly, Windows closes its job handle and terminates the worker and its job descendants. The PowerShell cleanup cannot run after an abrupt stop. The disposable account, its profile, and the `TectrunCheck-*` workspace under `ProgramData` may remain. Discard the VM after an interrupted qualification.

Run the cancellation control in an elevated disposable Windows Sandbox. It stops its own supervisor and checks both fixture processes and the held file. Account and workspace presence are reported separately.

~~~powershell
.\tests\windows-standard-cancel.ps1 -DisposableVm -SourceRevision $revision
~~~

The full Windows suite exercises the saved installer with a BOM-bearing `Console.InputEncoding` and nonempty caller input. It verifies the first byte seen by the child and checks that the caller’s managed reader, encoding, and input are preserved on Desktop 5.1 and Core.

## Installer localization

The portable lane validates the source and eight translated catalogs, rejects bad source fingerprints and message parameters, and checks that the documented language inventory matches the generator. The native POSIX and Windows lanes use the independent [locale vectors](tests/language-vectors.json) to check rendered help and diagnostics. The Windows pipe cases decode stdout and stderr separately as UTF-8. English text assertions pin `TECTRUN_LANG=en`. The userland smoke runs localized help with an empty tool PATH and automatic selection without an installed libc locale.

For release evidence, build both existing example profiles twice from the same clean committed sources under different builder locales. Compare all five artifact bytes and verify both bundles. In a separate checkout, edit one catalog and check that build refuses dirty generator inputs. Record the four script sizes and qualify the complete Quick Install block with both a saved invocation and the documented paste route.

Use a disposable signed-in account or VM for native display-language and clipboard checks. Use a display language different from the formatting locale and start without `TECTRUN_LANG`. On macOS, set an unsupported preferred language ahead of a supported one and use a terminal whose `LANG` differs. On Windows, compare the account display language, `Get-UICulture` and `Get-Culture` on Desktop, LTS and STS. Record `Get-WinUILanguageOverride` on Desktop, where the signed-in display language can differ from the host UI culture. Check automatic selection in the wrapper and its child. Repeat with a manual override and continue into an offline uninstall using the original verified installer after a language change. Record the terminal and engine, and check console, PowerShell streams and redirected pipes separately. [PowerShell UI culture](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.utility/get-uiculture) · [Windows display-language override](https://learn.microsoft.com/en-us/powershell/module/international/get-winuilanguageoverride)

Check Arabic mixed-direction output with Latin paths, Japanese or Chinese widths, and long German messages in the native console. Copy and run the actual printed commands in a new fixture shell. Use a directory with spaces, apostrophes, and combining or CJK characters. Record exact arguments and terminal shaping behavior separately. Fluent reviewers should read the high-consequence messages in context, particularly unmanaged replacement, retained recovery files, PATH retention, receipt refusal, rollback and offline uninstall. Record who reviewed each locale and update the status with the [catalogs](tectrun/catalogs/README.md).

## Acceptance evidence

| Area | Enforced cases | Evidence limits |
|---|---|---|
| Profile | Exact types and names, bounded input, TOML 1.1, quote round trips and literal `#!` in installer help. | The pinned CPython parser defines the accepted grammar. |
| Bundle | Fragment and encoding rejection, deterministic bytes, exact inventory, staging-write failure and concurrent output creation at publication. | The build filesystem must support atomic no-replace directory rename. |
| Quick Install | Pinned selection, bad selectors, failed and partial transfers, invalid digests, public overrides, Windows child startup failure, retry retention, cleanup denial and console Ctrl+C. | Fixture transport. Check an actual exact-tag release separately. |
| Payload | Version and asset checks, flat and rooted archives, duplicate and irregular members, and missing legal files. POSIX cases cover timeout and interruption of the version probe and its foreground helper, with preserved install state. The timeout case also verifies that an unrelated process in the caller’s group survives. | POSIX cleanup covers the probe’s process group. Record the test architecture and shell. |
| Ownership | Shared paths, aliases, locks, moved records and unmanaged backups. Both native suites exercise unexpected receipt files, directories, links or reparse points, inert names or fallback, and separately resealed unsupported receipt formats. | The suites use synthetic records and verify that refused operations preserve the installation. Windows needs native file and registry tests. |
| Product lifecycle | Fresh install, refused update, update, binary downgrade, shared-directory offline uninstall and reinstall with preserved external settings, separate app data and an unowned sibling. A packaged probe with correct version bytes and a write fails the same observation check as the conforming probe. | Only observed synthetic paths and activity. Publishers qualify the exact product bytes and any real service deployment. [Publisher rehearsal](RELEASE.md#rehearse-the-packaged-executable) |
| Update | Live Windows process retirement, byte identity, second-update refusal, path casing and cleanup after the child exits. | Standard-user cases separately exercise overlong components, native aggregate path behavior and ACLs. |
| Activation and uninstall | POSIX move failure, uninstall interruption and failed rollback. Windows receipt-move denial, termination between moves and commit, failed rollback with a concurrent file, retained evidence and verified retry. Offline uninstall on both. | Fault cases use disposable systems and stop the actual generated installer at an observed filesystem move boundary. |
| PATH | POSIX aliases, edited and duplicate entries, shared directories and unsupported delimiters. Windows raw registry values and types, expansion, a missing value and duplicates. Both check opt-out, sharing, stale or absent ownership records and a retry after retaining PATH. POSIX checks advice with identical lines retained for sharing and opt-out. | Windows registry cases require a disposable account. |
| Qualification | Exact staged bytes, pinned lint and syntax checks, and rejected empty, skipped or premature completion. | Record native, emulated, hosted and published-byte results separately. |

The offline cases use saved scripts for both matching and earlier product tags. To qualify compatibility across generator revisions, build actual bundles from each clean generator revision with the same profile and release identity, install with the earlier generator and remove using the later one in a disposable scope. Record the revisions, platform and direction exercised. A different product tag built with the same generator checks product-version admission.

A canceled, skipped or undiscovered required case does not qualify a release. Record runner, architecture, PowerShell edition, count and the artifact identity for each successful run.

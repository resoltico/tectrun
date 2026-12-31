# Qualification and Tectrun releases

## Qualification targets and evidence

The [qualification workflow](.github/workflows/qualify.yml) requires lint and Rust checks, native lifecycle and model runs, launcher cases, and independent release builds. The [test inventory](tests/inventory.toml) names the Python cases expected in each lane. The runner compares discovered IDs with that inventory and checks required completion. A missing, extra, skipped or early-returning required case fails qualification.

Regular macOS qualification and the Qualification workflow's reproduction lane wait for lint to pass before requesting runners. The required verdict still fails when lint blocks either lane. Each macOS target runs its native checks on one runner, with separate timings for the build, adapters, installer, launcher, lifecycle model, and filesystem checks. Scheduled runs do not depend on lint.

| Lane | Configured environments and coverage |
| --- | --- |
| Rust and portable tests | Ubuntu 24.04. Zero-retry Rust tests, Python inventory checks, ShellCheck-enabled actionlint, Clippy, cargo-deny, and rejecting fixtures for the build and policy gates. |
| macOS | `macos-15`, `macos-15-intel` and `macos-26`. Each macOS leg first asserts its environment identity: the pinned macOS major version (15 on the floor legs, 26 on the current leg), native architecture, no Rosetta translation on Apple Silicon, and stock `/bin/sh` and `/bin/bash` 3.2; the identity is recorded in the job summary. Native engine and adapter tests, sh startup and launcher cases, lifecycle model, case-sensitive APFS, and ARM64 launcher selection under Rosetta. |
| Linux | Ubuntu 24.04 x64 and ARM64, with matching native Alpine runs. Static musl build, glibc and musl target selection, sh launch in Bash POSIX mode, dash, mksh and BusyBox ash, lifecycle and model, and dedicated filesystem lanes. |
| Windows | `windows-2025` x64 and `windows-11-arm` ARM64. Native engine and model, standard-user ACLs, long paths, cancellation, console code pages and disposable registry state. Launcher lanes cover Windows PowerShell 5.1 and the pinned PowerShell 7 LTS and STS versions, including x64 PowerShell on ARM64. |
| Reproducibility | Two independent copies per native architecture on macOS, Linux and Windows. All six engine pairs must match before building the six publisher pairs. |
| Nightly | Fixed model seeds distributed across the configured architecture shards, with interleaved faults. A Linux job runs cargo-mutants over core tests. |

Use the [Linux workflow](.github/workflows/qualify-linux.yml), [Windows workflow](.github/workflows/qualify-windows.yml), and [reproduction workflow](.github/workflows/reproduce.yml) for the current jobs and runner inputs. Docker stages and image digests are pinned in the [qualification Dockerfile](.github/qualification/Dockerfile). Rust tools, PowerShell versions, PSScriptAnalyzer, actionlint, ShellCheck and shfmt are pinned in the [toolchain inventory](tests/toolchains.json).

### Read qualification results

Use the run for the candidate commit and its Required qualification result. Job logs identify the tested operating system, architecture, toolchain and fixture prerequisites. The reproduction jobs compare the two builds for each target before assembling the release assets. The release workflow also scans the Windows candidates with Defender.

Use neutral product bundles for native release smoke and transition checks. Separately rehearse an installed-engine HTTPS update across two compatible immutable tags and offline removal on native Windows. Publishing a fixture requires authorization for the fixture repository. A downstream release may corroborate results independently.

For the installed Windows HTTPS rehearsal, set `$fixture_repo` to an authorized neutral repository with two immutable Plan-2 product tags. Start with a new rehearsal directory on a disposable native Windows host.

```powershell
python -m tests.release_windows_https online $fixture_repo v1.2.3 v1.2.4 $rehearsal_dir
```

Disconnect the rehearsal host before verifying offline removal. Retain the resulting `result.json` with the native qualification evidence.

```powershell
python -m tests.release_windows_https offline $rehearsal_dir
```

Record the OS build, CPU architecture, Windows edition, PowerShell versions, transfer route and exact asset digests. For real WDAC or AppLocker, record the effective allow or refuse policy and the application-control event or verifier outcome. Use approved environments and retain architecture-specific evidence. The ordinary Windows lanes exercise local mirrors, HTTPS refusals, controlled sharing violations and simulated language modes.

On macOS 15, obtain the exact verified asset through a browser and record its quarantine attribute and Gatekeeper result along with the match against published asset verification. Test native macOS 26 Intel separately. Retain access to macOS 15 hardware or an approved native runner after hosted floor retirement. Qualification tracks the tested OS versions and architectures in each run.

For a browser-saved floor run, save the launcher from the exact published tag in Safari and retain the original download. Verify the release and that file as described in the [saved installer guide](RELEASE.md#verify-a-saved-installer). Capture `sw_vers`, `uname -m`, and `xattr -p com.apple.quarantine ./install.sh`. Run the saved command with a disposable absolute destination under the account’s existing policy, then capture its exit result, diagnostics and installed engine signature. A terminal download is a separate transfer path.

For the Windows policy run, use separately provisioned disposable hosts or policy profiles with an applicable allow rule and with an applicable deny rule. Run the same verified saved launcher with the host’s configured policy. Capture the effective policy identity and the relevant Code Integrity or AppLocker event for the exact executable, along with stdout, stderr, exit result and before/after installation state. Check that the refused run leaves no active installation and that the allowed run exercises status and offline removal.

## Set up a clean checkout

Start from a clean Git checkout. Install Rust through rustup. The [Rust toolchain file](rust-toolchain.toml) pins the compiler, components and cross-target libraries. Use the exact CPython patch version in [.python-version](.python-version) for the harness and reference model.

```sh
rustc --version
python --version
python -m venv .venv
. .venv/bin/activate
python -m pip install --require-hashes -r tests/requirements-dev.txt
cargo build --locked --workspace
cargo test --locked --workspace
```

On Windows, run `.\.venv\Scripts\Activate.ps1` in PowerShell instead of the POSIX activation command. The only Python packages for lint and type checking are in the hash-pinned [development requirements](tests/requirements-dev.txt). Use the pinned binaries or the [tool fetcher](tests/tools.py) for external lint tools. For example, `python -m tests.tools target/qualification-tools --actionlint` installs the workflow lint tools for the current host.

Run the inventoried portable Python checks and the source checks from the checkout root.

```sh
python -m tests.engine_qualification --lane portable
python -m tests.qualification_checks --all
ruff check .
ty check --python-version 3.15 --error all
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets
```

The hosted gate uses the pinned `cargo-nextest` from `tests/toolchains.json` with `cargo nextest run --locked --workspace --retries 0 --no-tests fail`. It runs actionlint with ShellCheck enabled. It also checks the no-std core and I/O boundaries, dependency policy, fault-feature exclusion, launcher syntax and size, pin consistency, assertion inventory and changelog rules with rejecting fixtures. [Qualification gates](tests/gates) · [Required qualification job](.github/workflows/qualify.yml)

### Native interpreter and test discovery

Use `python -m tests.engine_qualification --lane NAME` to select the platform's inventoried suite. `portable` runs harness and policy checks. `e2e`, `model`, `model-nightly`, `model-filesystems`, `boot-sh`, `boot-sh-noexec`, `boot-powershell` and `windows-standard` select native or specialized prerequisites. The runner enforces the pinned CPython patch version before discovery. Ambient `unittest` discovery has no lane context and can collect cases whose platform, mounts or binary fixtures are unavailable. Use an explicit unittest ID for a focused experiment and the inventoried runner for a qualification result. [Lane definitions](tests/engine_qualification.py) · [Inventory](tests/inventory.toml)

### macOS and native Unix

On macOS, build the test publisher and both normal and fault-enabled engines into a disposable output directory. Apply this same recipe to native Unix developer checks. Use the pinned musl build below for Linux release qualification.

```sh
export TECTRUN_TEST_BIN_DIR="$PWD/target/qualification-bin"
export TECTRUN_TEST_FAULT_ENGINE="$TECTRUN_TEST_BIN_DIR/tectrun-engine-fault"
sh .github/qualification/build-test-engines.sh "$TECTRUN_TEST_BIN_DIR"
python -m tests.engine_qualification --lane e2e
TECTRUN_TEST_BOOT_SH=sh python -m tests.engine_qualification --lane boot-sh
python -m tests.engine_qualification --lane model
```

The [bootstrap driver](tests/bootstrap/driver.py) accepts `TECTRUN_TEST_BOOT_SH=sh`, `bash`, `dash`, `mksh` or `busybox`. It runs Bash in POSIX mode and uses `ash` with BusyBox. `TECTRUN_TEST_BOOT_SHELL` can name a different executable for the selected shell, including an `arch -x86_64` wrapper for Rosetta. A `TECTRUN_TEST_BOOT_SPY` binary can be supplied for the native argument tests. `TECTRUN_TEST_FS_ROOT` places fixture workspaces on the selected filesystem. [macOS CI commands](.github/workflows/qualify.yml)

### Linux distribution coverage

The Linux workflow exercises Ubuntu glibc and Alpine musl on both architectures. The stock checks run network-disabled against pinned Alpine, Alpine with gcompat, Void musl, Fedora, Debian, Ubuntu and Amazon Linux images. A Nix-style chroot checks target selection when the shell's loader lives under `/nix/store` and there is no `/lib` or `/lib64`. The static binary gate checks ELF program headers and dynamic tags, and it rejects a dynamically linked control. Product executables still require their own platform rehearsal on the oldest supported userspace. [Linux CI](.github/workflows/qualify-linux.yml) · [Product rehearsal](RELEASE.md#rehearse-the-packaged-executable)

Ubuntu runs the Bash POSIX and dash launcher cases with the runner's installed shells. The pinned Alpine qualification image runs mksh and BusyBox ash with its own verified probes and loopback curl. These shell cases run on both native architectures.

To build the pinned native Linux test tools and run the Alpine harness on the host's Linux architecture, use Docker and run this from the checkout root. The `true` build option also produces the LazyFS test executable.

```sh
out=$(mktemp -d)
rust_version=$(python -c 'import tomllib; print(tomllib.load(open("rust-toolchain.toml", "rb"))["toolchain"]["channel"])')
docker build --target rust -t tectrun-qualification-rust -f .github/qualification/Dockerfile .
docker run --rm \\
    -v "$PWD:/source:ro" -v "$out:/out" -w /source \\
    -e "RUSTUP_TOOLCHAIN=$rust_version" tectrun-qualification-rust \\
    sh .github/qualification/linux-build.sh /out true
sh .github/qualification/check-static-linux.sh \\
    "$out/tectrun" "$out/tectrun-engine" "$out/tectrun-engine-fault" "$out/argv-spy"
docker build --target python -t tectrun-qualification-python -f .github/qualification/Dockerfile .
docker run --rm --network none \\
    -v "$PWD:/source:ro" -v "$out:/artifacts:ro" -w /source \\
    -e PYTHONDONTWRITEBYTECODE=1 -e TECTRUN_TEST_BIN_DIR=/artifacts \\
    -e TECTRUN_TEST_FAULT_ENGINE=/artifacts/tectrun-engine-fault \\
    tectrun-qualification-python sh -ec '
        python -m tests.engine_qualification --lane e2e
        python -m tests.engine_qualification --lane model
    '
```

On a native Linux qualification runner, [the special-filesystem helper](.github/qualification/linux-filesystems.sh) creates dedicated mounts and runs the read-only, ENOSPC and noexec cases against native fixture binaries. It needs mount privileges and cleans up the mounts on exit. For individually prepared mounts, use `TECTRUN_TEST_FULL_FS_ROOT` and `TECTRUN_TEST_READONLY_FS_ROOT` with `--lane model-filesystems`, and `TECTRUN_TEST_BOOT_NOEXEC_DIR` with `--lane boot-sh-noexec`. The full-disk test requires a writable disposable mount no larger than 128 MiB. The read-only test requires an empty, already read-only mount.

### Windows

The [Windows workflow](.github/workflows/qualify-windows.yml) runs `tests/windows-qualification.ps1` on isolated GitHub-hosted runners. Run that wrapper only in its hosted job context. It checks CPython and native process architecture, builds the target binaries, and selects either native, boot or nightly cases. Its native lane authorizes registry edits in the disposable account with `TECTRUN_TEST_DISPOSABLE_REGISTRY=1`. The standard-user and cancellation helpers receive `-DisposableVm`, the exact source revision and the tested binaries.

For explicit PowerShell launcher tests, `TECTRUN_TEST_BOOT_PS` names the PowerShell executable and `TECTRUN_TEST_BOOT_PS_MODE` selects `full` or `constrained`. `TECTRUN_TEST_MODULES` identifies the pinned analyzer module. The analyzer checks the rendered launchers against the bundled Windows PowerShell 5.1 and PowerShell 7.0 x64 profiles. PowerShell 7 jobs add a profile collected from the tested runtime and its Core, Management and Utility modules. Windows PowerShell 5.1 jobs resolve the launchers’ literal commands and types directly in the tested Desktop runtime. The matrix tests the pinned modern editions, native ARM64 and x64 emulation separately. The saved unsigned-script AllSigned case expects policy refusal. [PowerShell launcher lane](tests/windows-qualification.ps1) · [Compatibility gate](tests/gates/bootstrap-static.ps1)

The PowerShell launcher lane also runs a native argument round trip for copyable commands. It invokes a fixture through the selected shell and compares the executable path, plan file and arguments containing Unicode, whitespace and quotation marks. To replay this check on a host with PowerShell installed, set `TECTRUN_TEST_BOOT_PS` to the executable under test and run:

```sh
cargo test --locked -p tectrun-engine --bin tectrun-engine \
  shell::tests::powershell_round_trips_native_path_and_arguments -- --ignored --exact
```

The operational Windows PowerShell 5.1 constrained fixture models a host whose policy trusts the inbox Utility module. It imports the module from `$PSHOME` before setting ConstrainedLanguage, then runs the saved or evaluated launcher in that mode. It performs no hash before entering ConstrainedLanguage. PowerShell 7 runs the same cases without that import. Separate cold saved and evaluated cases leave the module unloaded and check provider availability in an independent process. They require a visible hashing refusal with no engine launch when the cold provider is unavailable. The production launcher imports the inbox module in its current language mode. These runs exercise simulated language constraints. Qualification under enforced WDAC or AppLocker remains separate. [PowerShell test driver](tests/bootstrap/driver.py) · [Microsoft App Control behavior](https://learn.microsoft.com/en-us/powershell/scripting/security/app-control/how-app-control-works)

The evaluation fixture uses a script block to model interactive Quick Install paste without inheriting the invocation metadata of its saved test wrapper. It supplies no caller arguments and observes the Quick Install flag and continued host execution. The saved launcher cases cover the full argument vector and the broken forwarding control.

## Installer localization

The catalog compiler checks keys, source fingerprints, declared parameter kinds, plural forms and forbidden control characters. The engine's [locale vectors](tests/language-vectors.json) cover precedence and fallback. Verify native Windows console and redirected UTF-8 output separately. On macOS, test system preferred languages alongside differing formatting preferences. With an opt-in pending catalog, look for the machine-translation label and check right-to-left text with a real Latin path. Review high-consequence output in context and have a fluent reviewer approve translations. [Catalog workflow](catalogs/README.md)

## Model, faults and durability

The [reference model](tests/model/reference.py) computes expected installation outcomes independently in Python. Its driver reads the executable, record files, legal files, saved engine, native PATH state and lock from outside the engine. A regular replay runs 500 deterministic seeds plus one fresh seed. Set `TECTRUN_MODEL_SEED` to replay the logged seed and `TECTRUN_MODEL_SEQUENCES` to limit a local qualification run. Set `TECTRUN_MODEL_NIGHTLY=1` for the 20,000 fixed seeds, with `TECTRUN_MODEL_SHARDS` and zero-based `TECTRUN_MODEL_SHARD` to partition them. The normal workflow supplies a separately built `TECTRUN_TEST_FAULT_ENGINE` to mix faults into the sequences and to run the exhaustive journal rows. [Model tests](tests/model/test_lifecycle.py)

Model subprocess timeouts report the replay seed and the operations attempted so far.

The test fault engine recognizes `TECTRUN_FAULT=SEQ:before` and `TECTRUN_FAULT=SEQ:after` for exact row boundaries. Native recovery tests abort the actual process, then observe whether it rolls back or finishes cleanup. The process-kill tests also interrupt a blocked version probe before activation. These cases prove the specified process behavior while the filesystem continues running. The release-binary gate rejects the fault string, using the feature build as a negative control. The separate PATH rollback mutant must produce the specific comparison failure, while the normal fault engine must pass the same scenario. [Fault-feature gate](tests/gates/fault-feature.sh) · [Mutation control](tests/model/mutation.py)

### Bounded parser checks

Install the nightly compiler pinned in [the fuzz toolchain](tests/fuzz/rust-toolchain.toml) and the cargo-fuzz version in [the tool inventory](tests/toolchains.json). Run `sh tests/fuzz/run.sh "$(mktemp -d)"` on a supported host. The address-sanitized run seeds the production plan, record, journal and archive parsers and stops at the configured input and time limits. Handle any crash artifact privately. The independent fault oracle also checks journal frames and visible filesystem and PATH effects before recovery.

### LazyFS journal-data check and recovery matrix

The unmodified pinned LazyFS image checks that a frame written by the engine's durable row routine survives a cache clear and that an unsynced frame disappears. That revision rejects `RENAME_NOREPLACE` at a vacant destination and lacks a directory sync handler. The derived test image forwards atomic no-replace and directory sync to its backing filesystem. On that image the model runs every before and after journal cut, clears cached data and compares recovery with the independent oracle. The matrix rejects an occupied destination and checks that synced bytes survive a rename and cache clear. The ext4 matrix below separately tests the loss of unsynced directory updates. [LazyFS harness](tests/lazyfs.sh) · [Test-image patch](.github/qualification/lazyfs-qualification.patch) · [Upstream directory sync proposal](https://github.com/dsrhaslab/lazyfs/pull/23)

When updating the LazyFS pin, run the matrix below with the patch omitted. Remove the patch after unmodified upstream passes the vacant and occupied no-replace controls, the directory-sync control and all journal cuts. The pinned rename callback is the upstream location of the no-replace refusal. [Pinned rename callback](https://github.com/dsrhaslab/lazyfs/blob/3edad01aa936b81fed9bd64e47e725fc5ef6c977/lazyfs/src/lazyfs.cpp#L1680)

On a disposable Linux Docker host with the native Linux test output from above, expose the FUSE character device. Load the `fuse` module if needed on that host and confirm the device before starting. The container runs with networking disabled.

```sh
test -c /dev/fuse
docker build --target lazyfs -t tectrun-qualification-lazyfs -f .github/qualification/Dockerfile .
docker run --rm --network none --cap-add SYS_ADMIN --device /dev/fuse \\
    --security-opt apparmor=unconfined \\
    -v "$PWD/tests/lazyfs.sh:/qualification/lazyfs.sh:ro" \\
    -v "$out:/artifacts:ro" --entrypoint /bin/sh tectrun-qualification-lazyfs \\
    /qualification/lazyfs.sh /artifacts/tectrun-lazyfs-test

docker build --target lazyfs-matrix -t tectrun-qualification-lazyfs-matrix -f .github/qualification/Dockerfile .
docker run --rm --network none --ulimit core=0 --cap-add SYS_ADMIN --device /dev/fuse \\
    --security-opt apparmor=unconfined -v "$PWD:/source:ro" -v "$out:/artifacts:ro" \\
    -e PYTHONDONTWRITEBYTECODE=1 -e TECTRUN_TEST_BIN_DIR=/artifacts \\
    -e TECTRUN_TEST_FAULT_ENGINE=/artifacts/tectrun-engine-fault -w /source \\
    --entrypoint /bin/sh tectrun-qualification-lazyfs-matrix tests/lazyfs.sh --matrix
```

### Ext4 storage-loss matrix

The Linux storage-loss job runs every before and after journal cut from the independent model on ext4 backed by an nbdkit writeback cache. It kills the storage process before dismount, then reattaches the surviving image to the same block device. The directory-sync control verifies that atomic no-replace rename refuses an occupied destination, that an unsynced rename disappears, and that syncing both parent directories preserves the rename. [Storage-loss harness](tests/model/durability.py) · [nbdkit writeback cache](https://manpages.ubuntu.com/manpages/noble/man1/nbdkit-cache-filter.1.html)

For a local run, use a disposable Linux VM with an unused NBD device, ext4 and the pinned Python. The hosted job installs `nbdkit`, `nbd-client` and `e2fsprogs` from the runner's distribution and runs the harness in a private mount namespace. Use that job's command with the native regular and fault engines from the Linux build above. [Linux storage-loss job](.github/workflows/qualify-linux.yml)

The hosted preflight checks that both NBD nodes match the device numbers in sysfs, refer to distinct devices, and are idle before running the storage suites. The mount helper waits for nbdkit's readiness PID file and repeats the identity and idle checks before attaching. The workflow loads NBD only if the module is absent. A VM already initialized with one device fails at preflight. [NBD preflight](.github/workflows/qualify-linux.yml)

This tests ext4 recovery with a stable device identity and a storage cache that honors flushes. Windows file flushes and write-through moves need separate runtime qualification, and ordinary-user Win32 APIs do not offer the same parent-directory fsync contract. [FlushFileBuffers](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers) · [MoveFileExW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-movefileexw)

The same job reattaches ext4 images to a different NBD device after interrupted updates and uninstalls. It checks recovery on both sides of commit, including a cut after the startup PATH edit. Negative controls preserve all observed bytes after refusals of a changed filesystem UUID, replaced installation directory or byte-identical substituted executable. To run it locally with two unused NBD devices, replace `-m tests.model.durability /dev/nbd0` in the workflow command with `-m tests.model.device_identity /dev/nbd0 /dev/nbd1`. [Device-renumbering check](tests/model/device_identity.py)

## Reproduction and release controls

[Reproduction](.github/workflows/reproduce.yml) prepares one source archive from the reviewed commit. The preparation job uses the pinned Cargo version and the committed `Cargo.lock` to vendor crate sources. Every build job identifies the exact same archive by SHA-256, extracts it into a fresh workspace and invokes the reviewed recipe with empty Cargo state, `--frozen` and default features disabled. Linux uses the pinned Rust container without networking. The macOS and Windows jobs use their native compiler and SDK. [Build recipe](tests/release_recipe.py)

The two independent copies of each engine must match byte for byte before the comparison job creates `engines.json`. Both independent publisher jobs for each target build with this exact manifest as `TECTRUN_BUILDER_RELEASE_JSON`. The two publisher copies must match as well. Each build receipt records the archive and recipe digests, the toolchain and environment, compiler-artifact observations and, for publishers, the manifest digest. Comparison checks those observations against the reviewed inputs and rejects missing replicas, different bytes, inconsistent build paths or the test-only markers. [Release build controls](tests/test_release_build.py)

The immutable assets include the exact archive used by the build jobs and `engines.json` as a separate, verified publisher input. The inventory binds them to the executables and their CycloneDX SBOMs. Before attestation, verification checks the source tree against Git, the vendored file inventory against Cargo's checksum records and locked packages, and the engine manifest against the staged engine bytes. Cargo’s checksum verification during vendoring establishes the connection to the registry archives. The later per-file verification checks that those prepared inputs remain intact. The CycloneDX roles describe observed Cargo build components, including build tools and target libraries. They do not enumerate machine-code linkage or host libraries. [Source verification](tests/release_source.py) · [Per-executable inventory](tests/release_sbom.py)

The macOS ARM64 release lane also rebuilds both executables offline from these two delivered inputs with the common recipe. It verifies the Mach-O UUIDs and ARM64 linker ad-hoc signatures and requires both rebuilt executables to match their independently reproduced candidates byte for byte. The comparison reports each pair’s SHA-256 values and sizes. Repeat the check on a matching native environment using the exact reviewed source revision and tools.

```sh
python -m tests.release_source rebuild "$source_archive" "$engine_manifest" "$target_triple" "$output_dir"
python -m tests.release_build compare-rebuild "$version" "$target_triple" "$candidate_assets" "$output_dir"
```

For a Linux replay, supply the matching pinned Rust container image from the build receipt with `--image` on the rebuild command. The exact detached release gate currently runs on macOS ARM64. The native replica comparison covers all six release targets. [Matching source rebuild](tests/release_source.py)

To rehearse protocol incompatibility, use the exact published fixture release identified by `python -m tests.cutover --help`. Put its native publisher and all six engine assets in one directory and run `python -m tests.cutover "$fixture_assets"` with `TECTRUN_TEST_BIN_DIR` pointing to the candidate test binaries. The rehearsal verifies the fixture assets, checks format refusal, and exercises saved installation and offline removal. [Cutover rehearsal](tests/cutover.py)

The macOS recipe uses temporary paths of equivalent length, remaps their prefixes and requests Apple’s reproducible linker behavior. Matching paths are part of the build input because they affect the Mach-O UUID and dependent signature. The release preserves both the build UUID and the ARM64 linker’s ad-hoc signature. [Apple build UUID guidance](https://developer.apple.com/documentation/technotes/tn3178-checking-for-and-resolving-build-uuid-problems)

Record the source commit, target triple, runner and OS or image digest, toolchain, shell or PowerShell edition, test inventory and outcome, candidate digest, and relevant filesystem or console conditions. Record any unavailable or failed required checks with the release evidence. [Qualification workflow](.github/workflows/qualify.yml)

## Qualify and publish a Tectrun source tag

The release workflow binds the tag, checkout and workflow to the same commit on the default branch. `VERSION` and the dated `CHANGELOG.md` section at that commit supply the released version and notes. [Release workflow](.github/workflows/release-qualification.yml)

1. Enable immutable releases in the Tectrun repository’s Settings. The workflow uses the built-in Actions token. The staged tag is publicly accessible before promotion to Latest. [GitHub immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)
2. Set `VERSION`, date the changelog section for that version, and review it as standalone release notes. Tag the reviewed default-branch commit and push the tag. Dispatch the workflow once for publication.

   ```sh
   tag="v$(cat VERSION)"
   gh workflow run release-qualification.yml --repo resoltico/tectrun --ref "$tag" -f publish=true
   ```

3. The run qualifies the tagged source, compares independent builds and verifies the candidate inventory. It exercises the exact candidate on the configured native lanes, compares the detached macOS ARM64 rebuild, and records the Defender scan for the Windows files. The attestation job then binds those assets to their build provenance.
4. The authorized publication job re-verifies build attestations and the exact source tag, verifies draft assets, publishes the exact tag without making it Latest, and checks its immutable inventory. Public exact-tag smoke and Latest verification produce separate run evidence. Keep these records with the qualification and publication links. [Defender command reference](https://learn.microsoft.com/en-us/defender-endpoint/command-line-arguments-microsoft-defender-antivirus#commands) · [GitHub release verification](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/verify-release-integrity)

For a verification-only rehearsal, dispatch on the version tag with `publish=false`. Retry the same tag to resume a uniquely matching draft or public release. The job checks existing assets before uploading missing ones and refuses ambiguous state. The workflow refuses mismatched assets and retries of a tag older than Latest. If verification fails on a public release, keep the prior Latest and investigate the reported release state. Supersede an incorrect immutable release with a qualified new tag. Avoid concurrent manual release edits during the workflow.

Tectrun uses GitHub build provenance and the Apple linker’s free ARM64 ad-hoc signature. Windows assets are unsigned. The Defender record comes from the qualification scan. [GitHub artifact attestations](https://docs.github.com/en/actions/concepts/security/artifact-attestations)

Qualification runs on pull requests, merge groups, pushes to `main` or to tags not starting with `v`, manual dispatch, workflow calls, and the nightly schedule. For a branch other than `main`, open a draft pull request or dispatch manually.

The in-workflow classification compares the exact event commits. A change limited to known prose paths can take the documentation checks. Source, `VERSION`, configuration, unverified comparisons and tagged releases use the full lane. Required qualification reports the selected checks under the same name. [Qualification classifier](tests/qualification_plan.py)

Nightly results record observed queue and execution intervals and hosted allocation failures separately. The Linux fixed seeds still assign even seeds to x86-64 and odd seeds to ARM64, with one job per architecture. Windows and macOS retain the complete seed set per architecture. [Nightly report](tests/nightly_report.py)

A cancelled macOS job with no runner, no steps and a hosted runner acquisition error in its check annotations stopped during runner allocation. GitHub may cancel queued jobs when it cannot supply a runner. The workflow's `timeout-minutes` applies to execution. Check the step logs if a runner started the job. [GitHub runner capacity discussion](https://github.com/actions/runner-images/issues/15291#issuecomment-7035028373) · [Workflow timeouts](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#jobsjob_idtimeout-minutes)

After a runner allocation cancellation, look up the job's `databaseId` and retry it in the same run once the run finishes:

```sh
gh run view RUN_ID --json jobs --jq '.jobs[] | {name, databaseId}'
gh run rerun --job JOB_ID
```

If several jobs failed, use `gh run rerun RUN_ID --failed`. A retry uses the same source revision and runs the dependent jobs again. Successful reproduction copies can carry forward and must still match byte for byte. If runner allocation repeatedly fails, retain the job links and check annotations for GitHub Support. If a needed artifact has expired, rerun the whole workflow to rebuild it. For a nightly run, rerun the original scheduled run or wait for the next one; a manual dispatch selects regular qualification. Linux fixture binaries are retained for two days and reproduction artifacts for seven. [GitHub retry behavior](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)

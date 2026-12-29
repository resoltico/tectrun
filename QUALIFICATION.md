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

Use a trusted downstream release to qualify positive Windows HTTPS installation and update. Rehearse enforced Windows application control, Defender-induced contention and a browser-saved launch on macOS 15 in environments that exercise those exact conditions. The ordinary Windows lanes exercise local mirrors, HTTPS refusals, controlled sharing violations and simulated language modes.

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

The operational Windows PowerShell 5.1 constrained fixture models a host whose policy trusts the inbox Utility module. It imports the module from `$PSHOME` before setting ConstrainedLanguage, then runs the saved or evaluated launcher in that mode. It performs no hash before entering ConstrainedLanguage. PowerShell 7 runs the same cases without that import. Separate cold saved and evaluated cases leave the module unloaded and check provider availability in an independent process. They require a visible hashing refusal with no engine launch when the cold provider is unavailable. The production launcher imports the inbox module in its current language mode. These runs exercise simulated language constraints. Qualification under enforced WDAC or AppLocker remains separate. [PowerShell test driver](tests/bootstrap/driver.py) · [Microsoft App Control behavior](https://learn.microsoft.com/en-us/powershell/scripting/security/app-control/how-app-control-works)

The evaluation fixture uses a script block to model interactive Quick Install paste without inheriting the invocation metadata of its saved test wrapper. It supplies no caller arguments and observes the Quick Install flag and continued host execution. The saved launcher cases cover the full argument vector and the broken forwarding control.

## Installer localization

The catalog compiler checks keys, source fingerprints, declared parameter kinds, plural forms and forbidden control characters. The engine's [locale vectors](tests/language-vectors.json) cover precedence and fallback. Verify native Windows console and redirected UTF-8 output separately. On macOS, test system preferred languages alongside differing formatting preferences. With an opt-in pending catalog, look for the machine-translation label and check right-to-left text with a real Latin path. Review high-consequence output in context and have a fluent reviewer approve translations. [Catalog workflow](catalogs/README.md)

## Model, faults and durability

The [reference model](tests/model/reference.py) computes expected installation outcomes independently in Python. Its driver reads the executable, record files, legal files, saved engine, native PATH state and lock from outside the engine. A regular replay runs 500 deterministic seeds plus one fresh seed. Set `TECTRUN_MODEL_SEED` to replay the logged seed and `TECTRUN_MODEL_SEQUENCES` to limit a local qualification run. Set `TECTRUN_MODEL_NIGHTLY=1` for the 20,000 fixed seeds, with `TECTRUN_MODEL_SHARDS` and zero-based `TECTRUN_MODEL_SHARD` to partition them. The normal workflow supplies a separately built `TECTRUN_TEST_FAULT_ENGINE` to mix faults into the sequences and to run the exhaustive journal rows. [Model tests](tests/model/test_lifecycle.py)

Model subprocess timeouts report the replay seed and the operations attempted so far.

The test fault engine recognizes `TECTRUN_FAULT=SEQ:before` and `TECTRUN_FAULT=SEQ:after` for exact row boundaries. Native recovery tests abort the actual process, then observe whether it rolls back or finishes cleanup. The process-kill tests also interrupt a blocked version probe before activation. These cases prove the specified process behavior while the filesystem continues running. The release-binary gate rejects the fault string, using the feature build as a negative control. The separate PATH rollback mutant must produce the specific comparison failure, while the normal fault engine must pass the same scenario. [Fault-feature gate](tests/gates/fault-feature.sh) · [Mutation control](tests/model/mutation.py)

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

[Reproduction](.github/workflows/reproduce.yml) builds each engine twice from the same commit, in independent jobs on the target platform. It checks matching SHA-256 values and the logical checkout and output paths, then generates the canonical engine digest manifest. Both independent publisher jobs for each target build with this exact manifest as `TECTRUN_BUILDER_RELEASE_JSON`. The comparison checks the full candidate inventory before handing files to release qualification. It rejects a missing replica, changed bytes, different build paths or the fault-injection marker. [Release build controls](tests/test_release_build.py)

The macOS lane keeps the Mach-O build UUID and the native ARM64 linker ad-hoc signature. Its repeat jobs use matching logical paths, remap prefixes, the same source epoch, disabled incremental compilation and Apple's reproducible linker option. The Mach-O UUID and signature depend on the logical build paths, so use the same paths for both replicas. [Apple build UUID guidance](https://developer.apple.com/documentation/technotes/tn3178-checking-for-and-resolving-build-uuid-problems)

Record the source commit, target triple, runner and OS or image digest, toolchain, shell or PowerShell edition, test inventory and outcome, candidate digest, and relevant filesystem or console conditions. Record any unavailable or failed required checks with the release evidence. [Qualification workflow](.github/workflows/qualify.yml)

## Qualify and publish a Tectrun source tag

The release workflow binds the tag, checkout and workflow to the same commit on the default branch. `VERSION` and the dated `CHANGELOG.md` section at that commit supply the released version and notes. [Release workflow](.github/workflows/release-qualification.yml)

1. Enable immutable releases in the Tectrun repository’s Settings. The workflow uses the built-in Actions token. The staged tag is publicly accessible before promotion to Latest. [GitHub immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)
2. Set `VERSION`, date the changelog section for that version, and review it as standalone release notes. Tag the reviewed default-branch commit and push the tag. Dispatch the workflow once for publication.

   ```sh
   tag="v$(cat VERSION)"
   gh workflow run release-qualification.yml --repo resoltico/tectrun --ref "$tag" -f publish=true
   ```

3. The run qualifies the tagged source, compares independent builds and scans the Windows engines and publishers with Defender. Defender updates its signatures before scanning and can use Microsoft's direct update source if the configured update fails. The run attests those exact assets, verifies provenance and the remote tag, then rehearses the candidate locally, uploads a draft and checks its bytes. The workflow publishes the exact tag without making it Latest. It verifies the immutable release and its twelve assets, runs the live publisher and bootstrap smoke, then promotes the tag and checks Latest. [Defender command reference](https://learn.microsoft.com/en-us/defender-endpoint/command-line-arguments-microsoft-defender-antivirus#commands) · [GitHub release verification](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/verify-release-integrity)
4. Submit the exact Windows engine files through Microsoft's free software developer portal. Keep the digests, submission IDs, qualification run and publication verification with the release evidence. [Microsoft software developer submission](https://www.microsoft.com/en-us/wdsi/filesubmission) · [Microsoft Defender scan options](https://learn.microsoft.com/en-us/defender-endpoint/command-line-arguments-microsoft-defender-antivirus)

For a verification-only rehearsal, dispatch on the version tag with `publish=false`. Retry the same tag to resume a matching draft or public release. The workflow refuses mismatched assets and retries of a tag older than Latest. If verification fails on a public release, keep the prior Latest and investigate the reported release state. Supersede an incorrect immutable release with a qualified new tag. Avoid concurrent manual release edits during the workflow.

Tectrun uses GitHub build provenance and the Apple linker's ARM64 ad-hoc signature. The release procedure requires no paid Apple notarization or Microsoft code signing. [GitHub artifact attestations](https://docs.github.com/en/actions/concepts/security/artifact-attestations)

Qualification runs on pull requests, merge groups, pushes to `main` or to tags not starting with `v`, manual dispatch, workflow calls, and the nightly schedule. For a branch other than `main`, open a draft pull request or dispatch manually.

A push to `main` that changes only `VERSION` or `CHANGELOG.md` skips the duplicate post-merge run. The pull request still needs Required qualification. Release qualification still runs the full checks for the exact tag. [GitHub push path filters](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#onpushpull_requestpull_request_targetpathspaths-ignore)

A cancelled macOS job with no runner, no steps and a hosted runner acquisition error in its check annotations stopped during runner allocation. GitHub may cancel queued jobs when it cannot supply a runner. The workflow's `timeout-minutes` applies to execution. Check the step logs if a runner started the job. [GitHub runner capacity discussion](https://github.com/actions/runner-images/issues/15291#issuecomment-7035028373) · [Workflow timeouts](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#jobsjob_idtimeout-minutes)

After a runner allocation cancellation, look up the job's `databaseId` and retry it in the same run once the run finishes:

```sh
gh run view RUN_ID --json jobs --jq '.jobs[] | {name, databaseId}'
gh run rerun --job JOB_ID
```

If several jobs failed, use `gh run rerun RUN_ID --failed`. A retry uses the same source revision and runs the dependent jobs again. Successful reproduction copies can carry forward and must still match byte for byte. If runner allocation repeatedly fails, retain the job links and check annotations for GitHub Support. If a needed artifact has expired, rerun the whole workflow to rebuild it. For a nightly run, rerun the original scheduled run or wait for the next one; a manual dispatch selects regular qualification. Linux fixture binaries are retained for two days and reproduction artifacts for seven. [GitHub retry behavior](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)

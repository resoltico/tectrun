# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

version_probe_seconds=20
version_probe_pid=''
version_watchdog_pid=''

detect_platform() {
    machine=$(uname -m)
    case "${identity_kernel}" in
        Darwin)
            arm_hardware=$(/usr/sbin/sysctl -in hw.optional.arm64) || die 'Could not detect the native macOS processor.'
            [ "${arm_hardware}" != 1 ] || machine=arm64
            kernel=macos
            ;;
        Linux) kernel=linux ;;
        *) die "No POSIX installer target for ${identity_kernel}." ;;
    esac
    case "${machine}" in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) die "Unsupported processor: ${machine}" ;;
    esac
    system="${kernel}:${arch}"
    select_target "${system}" || die "No release target for ${system}."
}
fetch() {
    case "${base}" in
        https://*) public_download --output "$2" "${base}/$1" || die "Could not download $1." ;;
        /*) cp "${base}/$1" "$2" || die "Could not copy $1." ;;
        *) die 'The release mirror must be HTTPS or an absolute local directory.' ;;
    esac
}
candidate_error() {
    for stream in out err; do
        if [ -s "${tmp}/version.${stream}" ]; then
            printf 'Candidate %s (first 4096 bytes):\n' "${stream}" >&2
            head -c 4096 "${tmp}/version.${stream}" >&2
            printf '\n' >&2
        fi
    done
    die "$1"
}

version_watchdog() {
    # This function runs asynchronously. Keep sleep as its owned child.
    sleeper=''
    cancelled=0
    trap 'cancelled=1; if [ -n "${sleeper}" ]; then kill -s TERM "${sleeper}" 2>/dev/null || :; fi' TERM
    sleep "${version_probe_seconds}" &
    sleeper=$!
    if [ "${cancelled}" = 1 ]; then kill -s TERM "${sleeper}" 2>/dev/null || :; fi
    timer_status=0
    wait "${sleeper}" || timer_status=$?
    if [ "${cancelled}" = 1 ]; then
        wait "${sleeper}" 2>/dev/null || :
    else
        sleeper=''
        if [ "${timer_status}" = 0 ]; then
            kill -s USR1 "$1" 2>/dev/null || :
        else
            kill -s USR2 "$1" 2>/dev/null || :
        fi
    fi
}

launch_version_probe() {
    # Each supervisor owns the group it signals. The installer only signals
    # its supervisor, never a group inferred from the installer's own PID.
    case "${identity_kernel}" in
        Darwin) set -- /bin/bash ;;
        Linux) set -- setsid /bin/sh ;;
    esac
    supervisor=$(cat <<'END_VERSION_SUPERVISOR'
platform=$2
child=""
cancelled=0
cancel() {
    cancelled=1
    [ -n "$child" ] || return 0
    trap "" TERM
    if [ "$platform" = Darwin ]; then
        kill -s KILL -- "-$child" 2>/dev/null || :
        wait "$child" 2>/dev/null || :
    else
        kill -s KILL "$child" 2>/dev/null || :
        wait "$child" 2>/dev/null || :
        kill -s KILL -- "-$$"
    fi
    exit 143
}
trap cancel TERM
if [ "$platform" = Darwin ]; then set -m || exit 1; fi
"$1" --version &
child=$!
if [ "$cancelled" = 1 ]; then cancel; fi
wait "$child"
END_VERSION_SUPERVISOR
    )
    exec "$@" -c "${supervisor}" tectrun-version "${candidate}" "${identity_kernel}"
}

cancel_version_probe() {
    if [ -n "${version_probe_pid}" ]; then kill -s TERM "${version_probe_pid}" 2>/dev/null || :; fi
}

stop_version_probe() {
    if [ -n "${version_watchdog_pid}" ]; then
        kill -s TERM "${version_watchdog_pid}" 2>/dev/null || :
        wait "${version_watchdog_pid}" 2>/dev/null || :
        version_watchdog_pid=''
    fi
    if [ -n "${version_probe_pid}" ]; then
        cancel_version_probe
        wait "${version_probe_pid}" 2>/dev/null || :
        version_probe_pid=''
    fi
}

probe_version() {
    probe_signal=0
    probe_failure=''
    probe_status=0
    # Defer exit until the child PIDs have been recorded and both jobs reaped.
    trap 'probe_signal=130; cancel_version_probe' INT
    trap 'probe_signal=143; cancel_version_probe' TERM HUP
    trap 'probe_failure=timeout; cancel_version_probe' USR1
    trap 'probe_failure=watchdog; cancel_version_probe' USR2
    # Keep the Linux launcher from becoming a group leader before setsid.
    set +m
    launch_version_probe </dev/null >"${tmp}/version.out" 2>"${tmp}/version.err" &
    version_probe_pid=$!
    version_watchdog "$$" &
    version_watchdog_pid=$!
    if [ "${probe_signal}" != 0 ]; then cancel_version_probe; fi
    wait "${version_probe_pid}" || probe_status=$?
    # Ignore a late notification while the watchdog is being stopped.
    trap '' USR1 USR2
    if [ "${probe_status}" -le 128 ] || { [ "${probe_signal}" = 0 ] && [ -z "${probe_failure}" ]; }; then
        version_probe_pid=''
    fi
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    [ "${probe_signal}" = 0 ] || exit "${probe_signal}"
    stop_version_probe
    trap - USR1 USR2
    case "${probe_failure}" in
        timeout) candidate_error "The version probe timed out after ${version_probe_seconds} seconds." ;;
        watchdog) die 'The version probe watchdog failed.' ;;
    esac
    [ "${probe_status}" = 0 ] || candidate_error "The verified program could not run (exit ${probe_status})."
}

download_and_verify() {
    base=${download_base:-${repo_url}/releases/download/v${version}}
    base=${base%/}
    require_line_path "${base}"
    case "${base}" in
        https://*)
            authority=${base#https://}
            authority=${authority%%/*}
            case "${authority}" in '' | *@*) die 'Invalid HTTPS release mirror authority.' ;; esac
            backslash=$(printf '\134')
            case "${base}" in *'?'* | *'#'* | *"${backslash}"* | *' '*) die 'Invalid HTTPS release mirror URL.' ;; esac
            ;;
        /*) : ;;
        *) die 'The release mirror must be HTTPS or an absolute local directory.' ;;
    esac
    fetch "${checksum_name}" "${tmp}/checksums"
    fetch "${asset}" "${tmp}/payload.tar.gz"
    verify_download "${asset}" "${tmp}/checksums" "${tmp}/payload.tar.gz"
    step Verified "${asset} matches the release checksums."
    mkdir "${tmp}/extract"
    LC_ALL=C tar -tzf "${tmp}/payload.tar.gz" >"${tmp}/archive-list" || die 'Cannot read tar.gz archive.'
    member_prefix=''
    [ -z "${archive_root}" ] || member_prefix=${archive_root}/
    for name in "${archive_exe}" ${legal_files}; do
        member=${member_prefix}${name}
        count=$(LC_ALL=C awk -v member="${member}" '$0 == member { n++ } END { print n+0 }' "${tmp}/archive-list")
        [ "${count}" = 1 ] || die "Archive must contain exactly one ${member}."
        LC_ALL=C tar -tvzf "${tmp}/payload.tar.gz" "${member}" >"${tmp}/member-type" ||
            die "Could not inspect ${member}."
        LC_ALL=C awk 'NR != 1 || substr($0,1,1) != "-" { exit 1 } END { if (NR != 1) exit 1 }' "${tmp}/member-type" ||
            die "Archive member is not a unique regular file: ${member}."
        # Only stream our reviewed member into a new file under our own basename.
        LC_ALL=C tar -xOzf "${tmp}/payload.tar.gz" "${member}" >"${tmp}/extract/${name}" ||
            die "Could not extract ${member}."
        [ -s "${tmp}/extract/${name}" ] || die "Required archive member is empty: ${member}."
    done
    candidate=${tmp}/extract/${archive_exe}
    chmod 755 "${candidate}"
    probe_version
    # Check exact bytes so an embedded NUL, extra line or wrong version cannot be normalized away.
    printf '%s %s\n' "${command_name}" "${version}" >"${tmp}/version.expected"
    comparison_status=0
    cmp -s "${tmp}/version.expected" "${tmp}/version.out" || comparison_status=$?
    case "${comparison_status}" in
        0) : ;;
        1) candidate_error "Expected the downloaded program to report ${command_name} ${version}." ;;
        *) die 'Could not compare the downloaded program version output; check that cmp supports -s.' ;;
    esac
    new_version=${version}
    step Tested "${command_name} ${new_version} runs on this system."
}

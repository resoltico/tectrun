# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

version_probe_pid=''
version_watchdog_pid=''

detect_platform() {
    machine=$(uname -m)
    case "${identity_kernel}" in
        Darwin)
            arm_hardware=$(/usr/sbin/sysctl -in hw.optional.arm64) || die could-not-detect-the-native-macos
            [ "${arm_hardware}" != 1 ] || machine=arm64
            kernel=macos
            ;;
        Linux) kernel=linux ;;
        *) die no-posix-installer-target-for "${identity_kernel}" ;;
    esac
    case "${machine}" in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) die unsupported-processor "${machine}" ;;
    esac
    system="${kernel}:${arch}"
    select_target "${system}" || die no-release-target-for "${system}"
}
fetch() {
    case "${base}" in
        https://*) public_download --output "$2" "${base}/$1" || die could-not-download "$1" ;;
        /*) cp "${base}/$1" "$2" || die could-not-copy "$1" ;;
        *) die the-release-mirror-must-be-https ;;
    esac
}
# Read bytes without asking awk or the host locale to decode the input.
# Keep complete UTF-8 sequences, replacing malformed chunks. An unfinished
# sequence at the sample boundary is skipped when there is additional output.
render_candidate_sample() {
    LC_ALL=C od -A n -v -t u1 "$1" | LC_ALL=C awk -v limit="$version_diagnostic_limit" '
        function replacement() { printf "%c%c%c", 239, 191, 189 }
        function emit(byte) {
            if (pending) {
                if (byte >= low && byte <= high) {
                    sequence = sequence sprintf("%c", byte)
                    low = 128
                    high = 191
                    if (--pending == 0) printf "%s", sequence
                    return
                }
                replacement()
                pending = 0
            }
            if (byte < 128) {
                printf "%c", byte
                return
            }
            low = 128
            high = 191
            if (byte >= 194 && byte <= 223) {
                pending = 1
            } else if (byte >= 224 && byte <= 239) {
                pending = 2
                if (byte == 224) low = 160
                if (byte == 237) high = 159
            } else if (byte >= 240 && byte <= 244) {
                pending = 3
                if (byte == 240) low = 144
                if (byte == 244) high = 143
            } else {
                replacement()
            }
            sequence = sprintf("%c", byte)
        }
        {
            for (i = 1; i <= NF; i++) {
                if (++seen <= limit) emit($i + 0)
            }
        }
        END {
            if (pending && seen <= limit) replacement()
        }
    '
}

candidate_error() {
    for stream in out err; do
        if [ -s "${tmp}/version.${stream}" ]; then
            warn candidate-output "${stream}" "${version_diagnostic_limit}"
            render_candidate_sample "${tmp}/version.${stream}" >&2
            printf '\n' >&2
        fi
    done
    die "$@"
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
work=$3
limit=$4
child=""
child_done=0
output_reader=""
error_reader=""
cancelled=0
cancel() {
    cancelled=1
    [ -n "$child" ] || return 0
    trap "" TERM
    if [ "$platform" = Darwin ]; then
        kill -s KILL -- "-$child" 2>/dev/null || :
    elif [ "$child_done" = 0 ]; then
        kill -s KILL "$child" 2>/dev/null || :
    fi
    if [ "$child_done" = 0 ]; then wait "$child" 2>/dev/null || :; fi
    for reader in "$output_reader" "$error_reader"; do
        [ -z "$reader" ] || kill -s TERM "$reader" 2>/dev/null || :
    done
    for reader in "$output_reader" "$error_reader"; do
        [ -z "$reader" ] || wait "$reader" 2>/dev/null || :
    done
    if [ "$platform" = Linux ]; then kill -s KILL -- "-$$"; fi
    exit 143
}
collect_prefix() {
    reader=""
    stopped=0
    stop_capture() {
        stopped=1
        [ -n "$reader" ] || return 0
        kill -s TERM "$reader" 2>/dev/null || :
        wait "$reader" 2>/dev/null || :
        exit 143
    }
    trap stop_capture TERM
    exec 3<&0
    head -c "$1" <&3 >"$2" &
    reader=$!
    [ "$stopped" = 0 ] || stop_capture
    wait "$reader" || exit "$?"
    reader=""
    trap 'exit 143' TERM
    [ "$stopped" = 0 ] || exit 143
    exec cat <&3 >/dev/null
}
trap cancel TERM
# Run readers alongside the probe. The supervisor must remain the probe's
# direct parent so it can reap it before signalling the Linux process group.
collect_prefix "$((limit + 1))" "$work/version.out" <"$work/version.stdout" &
output_reader=$!
collect_prefix "$((limit + 1))" "$work/version.err" <"$work/version.stderr" &
error_reader=$!
if [ "$platform" = Darwin ]; then set -m || exit 1; fi
"$1" --version </dev/null >"$work/version.stdout" 2>"$work/version.stderr" &
child=$!
if [ "$cancelled" = 1 ]; then cancel; fi
status=0
wait "$child" || status=$?
child_done=1
wait "$output_reader" || status=1
output_reader=""
wait "$error_reader" || status=1
error_reader=""
exit "$status"
END_VERSION_SUPERVISOR
    )
    exec "$@" -c "${supervisor}" tectrun-version "${candidate}" "${identity_kernel}" "${tmp}" "${version_diagnostic_limit}"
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
    mkfifo "${tmp}/version.stdout" "${tmp}/version.stderr" || die could-not-prepare-program-version-probe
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
    launch_version_probe </dev/null 2>/dev/null &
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
        timeout) candidate_error the-version-probe-timed-out-after "${version_probe_seconds}" ;;
        watchdog) die the-version-probe-watchdog-failed ;;
    esac
    [ "${probe_status}" = 0 ] || candidate_error the-verified-program-could-not-run "${probe_status}"
}

download_and_verify() {
    base=${download_base:-${repo_url}/releases/download/v${version}}
    base=${base%/}
    require_line_path "${base}"
    case "${base}" in
        https://*)
            authority=${base#https://}
            authority=${authority%%/*}
            case "${authority}" in '' | *@*) die invalid-https-release-mirror-authority ;; esac
            backslash=$(printf '\134')
            case "${base}" in *'?'* | *'#'* | *"${backslash}"* | *' '*) die invalid-https-release-mirror-url ;; esac
            ;;
        /*) : ;;
        *) die the-release-mirror-must-be-https ;;
    esac
    fetch "${checksum_name}" "${tmp}/checksums"
    fetch "${asset}" "${tmp}/payload.tar.gz"
    verify_download "${asset}" "${tmp}/checksums" "${tmp}/payload.tar.gz"
    say matches-the-release-checksums "${asset}"
    mkdir "${tmp}/extract"
    LC_ALL=C tar -tzf "${tmp}/payload.tar.gz" >"${tmp}/archive-list" || die cannot-read-tar-gz-archive
    member_prefix=''
    [ -z "${archive_root}" ] || member_prefix=${archive_root}/
    for name in "${archive_exe}" ${legal_files}; do
        member=${member_prefix}${name}
        count=$(LC_ALL=C awk -v member="${member}" '$0 == member { n++ } END { print n+0 }' "${tmp}/archive-list")
        [ "${count}" = 1 ] || die archive-must-contain-exactly-one "${member}"
        LC_ALL=C tar -tvzf "${tmp}/payload.tar.gz" "${member}" >"${tmp}/member-type" ||
            die could-not-inspect "${member}"
        LC_ALL=C awk 'NR != 1 || substr($0,1,1) != "-" { exit 1 } END { if (NR != 1) exit 1 }' "${tmp}/member-type" ||
            die archive-member-is-not-a-unique "${member}"
        # Only stream our reviewed member into a new file under our own basename.
        LC_ALL=C tar -xOzf "${tmp}/payload.tar.gz" "${member}" >"${tmp}/extract/${name}" ||
            die could-not-extract "${member}"
        [ -s "${tmp}/extract/${name}" ] || die required-archive-member-is-empty "${member}"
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
        1) candidate_error expected-the-downloaded-program-to-report "${command_name}" "${version}" ;;
        *) die could-not-compare-the-downloaded-program ;;
    esac
    new_version=${version}
    say runs-on-this-system "${command_name}" "${new_version}"
}

# SPDX-License-Identifier: AGPL-3.0-only

set -eu
umask 077
die() {
    warn "$@"; exit 1
}
# The variable name is generated from the validated environment prefix.
eval "mirror=\${${env_prefix}_DOWNLOAD_BASE-}"
[ -z "${mirror}" ] || die public-install-refuses-an-ambient-download
reject_ambient_uninstall
require_installer_commands install https
work_parent=${TMPDIR:-/tmp}
case "${work_parent}" in
    /*) : ;;
    *)
        read_physical_directory . || die quick-current-directory
        work_parent=${physical_directory%/}/${work_parent}
        ;;
esac
require_line_path "${work_parent}"
requested_dir=$(
    setting INSTALL_DIR
    printf .
)
requested_dir=${requested_dir%.}
if [ -z "${requested_dir}" ] && [ -n "${HOME:-}" ]; then
    requested_dir=$(
        default_install_directory
        printf .
    )
    requested_dir=${requested_dir%.}
fi
require_line_path "${requested_dir}"
requested_path=1
no_modify=$(
    setting NO_MODIFY_PATH
    printf .
)
[ "${no_modify%.}" != 1 ] || requested_path=0
work=$(mktemp -d "${work_parent}/tectrun-quick.XXXXXXXX") || die could-not-create-a-temporary-directory
verified=0 completed=0
quick_cleanup() {
    status=$?
    trap - 0
    trap '' INT TERM HUP PIPE
    if [ "${verified}" = 0 ] || [ "${completed}" = 1 ]; then
        if ! rm -rf "${work}"; then
            if [ "${completed}" = 1 ]; then
                warn quick-active-cleanup-incomplete "${work}"
            else warn quick-cleanup "${work}"; fi
            [ "${status}" != 0 ] || status=1
        fi
    else
        warn quick-install-unconfirmed
        warn quick-retained "${work}" "${tag}"
        print_install_command "${saved}" "${requested_dir}" "${tag}" "${requested_path}" 1 0 >&2 || :
    fi
    if [ "$installer_message_failed" = 1 ] && [ "${status}" = 0 ]; then status=1; fi
    exit "${status}"
}
trap 'quick_cleanup' 0
launching=0 child_pid='' interrupted=0
quick_interrupt() {
    if [ "$interrupted" = 0 ]; then interrupted=$1; fi
    [ "$launching" = 1 ] || exit "$interrupted"
    if [ -n "$child_pid" ]; then
        trap '' INT TERM HUP PIPE
        kill -s TERM "$child_pid" 2>/dev/null || :
    fi
}
trap 'quick_interrupt 130' INT
trap 'quick_interrupt 143' TERM HUP
trap 'quick_interrupt 1' PIPE

# Store curl's output directly so trailing control characters are visible.
public_download --output /dev/null --write-out "%{url_effective}${latest_sentinel}" "${repo_url}/releases/latest" >"${work}/selected" ||
    die could-not-select-the-latest-stable
[ "$(wc -c <"${work}/selected")" -le "$latest_reply_limit" ] ||
    die could-not-select-the-latest-stable
invalid_bytes=$(LC_ALL=C tr -d '\041-\176' <"${work}/selected" | wc -c)
[ "$invalid_bytes" -eq 0 ] || die could-not-select-the-latest-stable
endpoint=$(
    cat "${work}/selected"
    printf .
)
endpoint=${endpoint%.}
case "$endpoint" in
    *"$latest_sentinel") endpoint=${endpoint%"$latest_sentinel"} ;;
    *) die could-not-select-the-latest-stable ;;
esac
case "${endpoint}" in
    "${repo_url}"/releases/tag/v*) tag=${endpoint#"${repo_url}/releases/tag/"} ;;
    *) die unexpected-latest-release-destination ;;
esac
stable_version "${tag#v}" || die latest-release-has-no-stable-vx
base=${repo_url}/releases/download/${tag}
public_download --output "${work}/install.sh" "${base}/install.sh" || die could-not-download-install-sh-for "${tag}"
public_download --output "${work}/checksums" "${base}/${installer_manifest}" || die could-not-download-installer-checksums-for "${tag}"
saved=${work}/install.sh
verify_download install.sh "${work}/checksums" "${saved}"
verified=1
say quick-ready "${tag}"
print_install_command "${saved}" "${requested_dir}" "${tag}" "${requested_path}" 1 0
set -- --public --version "${tag}"
if [ -n "${requested_dir}" ]; then set -- "$@" --install-dir "${requested_dir}"; fi
if [ "${requested_path}" = 0 ]; then set -- "$@" --no-modify-path; fi
launching=1
/bin/sh "${saved}" "$@" &
child_pid=$!
if [ "$interrupted" != 0 ]; then quick_interrupt "$interrupted"; fi
child_status=0
wait "$child_pid" || child_status=$?
if [ "$interrupted" != 0 ]; then
    # wait can return early after a trap. Retain the script and reap the child.
    wait "$child_pid" 2>/dev/null || :
    exit "$interrupted"
fi
launching=0 child_pid=''
[ "$child_status" = 0 ] || exit "$child_status"
[ "$installer_message_failed" = 0 ] || exit 1
completed=1
quick_cleanup

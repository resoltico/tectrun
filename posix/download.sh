# SPDX-License-Identifier: AGPL-3.0-only

require_commands() {
    for required_command; do
        command -v "${required_command}" >/dev/null 2>&1 ||
            die "Required command is missing: ${required_command}."
    done
}
require_installer_commands() {
    # Uninstall still verifies its receipt and can restore startup files.
    require_commands awk cat cmp cp dd find grep head mkdir mktemp mv rm rmdir sed sort stat tail tr uname wc
    identity_kernel=$(uname -s)
    if [ "$1" = install ]; then
        require_commands chmod sleep tar
        case "${identity_kernel}" in
            Darwin) [ -x /bin/bash ] || die 'Required command is missing: /bin/bash.' ;;
            Linux) require_commands setsid ;;
        esac
    fi
    if [ "$2" = https ]; then require_commands curl; fi
    if command -v sha256sum >/dev/null 2>&1; then
        checksum_command=sha256sum
    elif command -v shasum >/dev/null 2>&1; then
        checksum_command=shasum
    else
        die 'Install sha256sum or shasum to verify releases and installer receipts.'
    fi
}
stable_version() {
    case "$1" in '' | *[!0-9.]*) return 1 ;; esac
    LC_ALL=C grep -Eq '^(0|[1-9][0-9]{0,8})(\.(0|[1-9][0-9]{0,8})){2}$' <<END_VERSION
$1
END_VERSION
}
public_download() {
    curl -q --globoff --proto '=https' --proto-redir '=https' --tlsv1.2 --fail \
        --silent --show-error --location --max-redirs 10 --connect-timeout 20 --max-time 180 "$@"
}
sha256_of() {
    if [ "${checksum_command}" = sha256sum ]; then
        digest_output=$(sha256sum <"$1") || return 1
    else
        digest_output=$(shasum -a 256 <"$1") || return 1
    fi
    printf '%s\n' "${digest_output%% *}"
}
verify_download() {
    expected=$(LC_ALL=C awk -v name="$1" '
        { sub(/\r$/, "") }
        $NF==name || $NF=="*"name {
            count++
            if (length($1)!=64 || $1 !~ /^[0-9a-fA-F]+$/ ||
                (substr($0,65)!="  "name && substr($0,65)!=" *"name)) bad=1
            hash=tolower($1)
        }
        END { if (count!=1 || bad) exit 1; print hash }
    ' "$2") || die "No unique valid checksum for $1."
    actual=$(sha256_of "$3") || die "Could not hash $1."
    [ "${actual}" = "${expected}" ] || die "The SHA-256 digest differs for $1."
}

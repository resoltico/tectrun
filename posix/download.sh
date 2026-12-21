# SPDX-License-Identifier: AGPL-3.0-only

require_commands() {
    for required_command; do
        command -v "${required_command}" >/dev/null 2>&1 ||
            die required-command-is-missing "${required_command}"
    done
}
select_exclusive_mkdir() {
    exclusive_mkdir=$(command -v mkdir)
    if mkdir_version=$(LC_ALL=C "${exclusive_mkdir}" --version 2>/dev/null); then
        # uutils reports the upstream version even for distro backports.
        # See uutils/coreutils#13970. Remove this refusal once supported providers
        # include the fix and pass the one-winner lock control.
        case "${mkdir_version}" in
            'mkdir (uutils coreutils) 0.'[1-9].* | 'mkdir (uutils coreutils) 0.10.'*)
                die mkdir-cannot-guarantee-exclusive-locks "${mkdir_version}"
                ;;
            *) : ;;
        esac
    fi
}
require_installer_commands() {
    # Uninstall still verifies its receipt and can restore startup files.
    require_commands awk cat cmp cp dd find grep head mkdir mktemp mv rm rmdir sed sort stat tail tr uname wc
    select_exclusive_mkdir
    identity_kernel=$(uname -s)
    if [ "$1" = install ]; then
        require_commands chmod mkfifo od sleep tar
        case "${identity_kernel}" in
            Darwin) [ -x /bin/bash ] || die required-command-is-missing-bin-bash ;;
            Linux) require_commands setsid ;;
        esac
    fi
    if [ "$2" = https ]; then require_commands curl; fi
    if command -v sha256sum >/dev/null 2>&1; then
        checksum_command=sha256sum
    elif command -v shasum >/dev/null 2>&1; then
        checksum_command=shasum
    else
        die install-sha256sum-or-shasum-to-verify
    fi
}
stable_version() {
    case "$1" in '' | *[!0-9.]*) return 1 ;; esac
    LC_ALL=C grep -Eq "^${stable_version_pattern}\$" <<END_VERSION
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
    # Validate raw bytes before awk normalizes CRLF or interprets a text line.
    invalid_bytes=$(LC_ALL=C tr -d '\011\012\015\040-\176' <"$2" | wc -c)
    [ "$invalid_bytes" -eq 0 ] || die no-unique-valid-checksum-for "$1"
    tail_byte=$(tail -c 1 "$2" && printf .) || die no-unique-valid-checksum-for "$1"
    [ "${tail_byte%.}" != "$(printf '\r')" ] || die no-unique-valid-checksum-for "$1"
    expected=$(LC_ALL=C awk -v name="$1" -v width="$manifest_digest_length" '
        { sub(/\r$/, ""); if (index($0, "\r")) bad=1 }
        $NF==name || $NF=="*"name {
            count++
            if (length($1)!=width || $1 !~ /^[0-9a-fA-F]+$/ ||
                (substr($0,width+1)!="  "name && substr($0,width+1)!=" *"name)) bad=1
            hash=tolower($1)
        }
        END { if (count!=1 || bad) exit 1; print hash }
    ' "$2") || die no-unique-valid-checksum-for "$1"
    actual=$(sha256_of "$3") || die could-not-hash "$1"
    [ "${actual}" = "${expected}" ] || die the-sha-256-digest-differs-for "$1"
}

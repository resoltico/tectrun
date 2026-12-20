# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

set -eu
umask 077
docs_url=${repo_url}/releases
marker="# Tectrun: ${product_id} (${command_name})"
tmp='' stage='' locked=0 transition=0 binary_switched=0 state_moved=0 state_switched=0 path_locked=0 recovery='' path_preparation=''
rewrite_count=0 rewrite_owned=0 rewrite_recovery=0 cleaning=0
uninstall_transition=0 uninstall_binary_moved=0 uninstall_state_moved=0

# Names here come only from this script and its literal settings, never user data.
setting() { eval "printf '%s' \"\${${env_prefix}_$1-}\""; }
shell_quote() {
    printf "'"
    printf '%s' "$1" | sed "s/'/'\\\\''/g"
    printf "'"
}
fish_quote() {
    printf "'"
    printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e "s/'/\\\\'/g"
    printf "'"
}
step() { printf '  + %-11s %s\n' "$1" "$2"; }
note() { printf '  ! %-11s %s\n' "$1" "$2"; }
die() {
    printf '\n  Error: %s\n' "$1" >&2; shift
    for message in "$@"; do printf '    %s\n' "${message}" >&2; done
    printf '    Help: %s\n' "${docs_url}" >&2; exit 1
}
usage() {
    cat <<EOF
Install, update or uninstall ${product_name} for the current user.
Usage: install.sh [--version X.Y.Z] [--install-dir DIR] [--no-modify-path] [--replace-unmanaged] [--uninstall] [--public] [--help]
Defaults: \$XDG_BIN_HOME or ~/.local/bin; no administrator access required.
--replace-unmanaged explicitly backs up and replaces only a receiptless regular executable.
--public requires an explicit --version and uses the tagged public release for installation.
--no-modify-path leaves shell startup files untouched, including on uninstall.
Environment: ${env_prefix}_VERSION, ${env_prefix}_INSTALL_DIR,
${env_prefix}_NO_MODIFY_PATH=1, ${env_prefix}_DOWNLOAD_BASE (HTTPS mirror or local directory).
EOF
}

require_line_path() { case "$1" in *'
'* | *"$(printf '\r')"*) die 'Paths containing newline or carriage return cannot be managed.' ;; *) : ;; esac; }
parse_args() {
    login_shell=${SHELL:-}
    version=''
    install_dir=$(
        setting INSTALL_DIR
        printf .
    )
    install_dir=${install_dir%.}
    version_requested=0
    download_base=$(
        setting DOWNLOAD_BASE
        printf .
    )
    download_base=${download_base%.}
    modify_path=1
    action=install
    replace_unmanaged=0
    public=0
    no_modify=$(
        setting NO_MODIFY_PATH
        printf .
    )
    no_modify=${no_modify%.}
    [ "${no_modify}" != 1 ] || modify_path=0
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --version)
                if [ "$#" -ge 2 ] && [ -n "$2" ]; then :; else die '--version needs a nonempty value.'; fi
                version=$2
                version_requested=1; shift
                ;;
            --version=*)
                version=${1#*=}
                [ -n "${version}" ] || die '--version needs a nonempty value.'
                version_requested=1
                ;;
            --install-dir)
                if [ "$#" -ge 2 ] && [ -n "$2" ]; then :; else die '--install-dir needs a nonempty directory.'; fi
                install_dir=$2; shift
                ;;
            --install-dir=*)
                install_dir=${1#*=}
                [ -n "${install_dir}" ] || die '--install-dir needs a nonempty directory.'
                ;;
            --no-modify-path) modify_path=0 ;;
            --replace-unmanaged) replace_unmanaged=1 ;;
            --public) public=1 ;;
            --uninstall) action=uninstall ;;
            -h | --help)
                usage; exit 0
                ;;
            *) die "Unknown option: $1" 'Run with --help for options.' ;;
        esac
        shift
    done
    if [ "${action}" = uninstall ] && [ "${replace_unmanaged}" = 1 ]; then die '--replace-unmanaged is install-only.'; fi
    if [ "${public}" = 0 ] && [ "${action}" = install ] && [ "${version_requested}" = 0 ]; then
        version=$(
            setting VERSION
            printf .
        )
        version=${version%.}
        [ -z "${version}" ] || version_requested=1
    fi
    version=${version#v}
    if [ "${action}" = install ]; then
        if [ "${version_requested}" = 1 ] && [ "${version}" != "${release_version}" ]; then
            die "This installer is for v${release_version}. Obtain the installer from the requested release."
        fi
        version=${release_version}
    fi
    if [ "${public}" = 1 ]; then
        [ "${action}" = install ] && [ "${version_requested}" = 1 ] && [ -z "${download_base}" ] ||
            die 'Public install requires an explicit version and refuses DOWNLOAD_BASE and uninstall.'
    fi
    [ -n "${HOME:-}" ] || die 'HOME is not set.'
    [ -n "${install_dir}" ] || install_dir=${XDG_BIN_HOME:-${HOME}/.local/bin}
    case "${install_dir}" in /*) ;; *) die 'The install directory must be absolute.' ;; esac
    require_line_path "${HOME}"
    require_line_path "${install_dir}"
    case "${install_dir}" in / | //) die "Choose a user install directory below the filesystem root." ;; esac
    while [ "${install_dir}" != / ] && [ "${install_dir%/}" != "${install_dir}" ]; do install_dir=${install_dir%/}; done
    [ "${install_dir}" != / ] || die "Choose a user install directory below the filesystem root."
    bind_destination
}
bind_destination() {
    binary=${install_dir%/}/${command_name}
    state=${install_dir%/}/.${command_name}-install
    lock=${install_dir%/}/.${command_name}-install.lock
}

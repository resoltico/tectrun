# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

set -eu
umask 077
docs_url=${repo_url}/releases
marker="# Tectrun: ${product_id} (${command_name})"
tmp='' stage='' locked=0 transition=0 binary_switched=0 state_moved=0 state_switched=0 path_locked=0 recovery='' path_preparation=''
rewrite_count=0 rewrite_owned=0 rewrite_recovery=0 cleaning=0
committed_action=''
uninstall_transition=0 uninstall_binary_moved=0 uninstall_state_moved=0

fish_quote() {
    quoted_fish_word=$(printf '%s\n' "$1" | sed -e 's/\\/\\\\/g' -e "s/'/\\\\'/g")
    printf "'%s'" "$quoted_fish_word"
}
die() {
    warn "$@"
    warn error-help "${docs_url}"; exit 1
}
usage() {
    say installer-help-posix "${product_name}" "${env_prefix}_VERSION" "${env_prefix}_INSTALL_DIR" "${env_prefix}_NO_MODIFY_PATH=1" "${env_prefix}_DOWNLOAD_BASE"
}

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
                [ "$#" -ge 2 ] || die version-needs-a-nonempty-value
                case "$2" in '' | -*) die version-needs-a-nonempty-value ;; esac
                version=$2
                version_requested=1; shift
                ;;
            --version=*)
                version=${1#*=}
                [ -n "${version}" ] || die version-needs-a-nonempty-value
                version_requested=1
                ;;
            --install-dir)
                [ "$#" -ge 2 ] || die install-dir-needs-a-nonempty-directory
                case "$2" in '' | -*) die install-dir-needs-a-nonempty-directory ;; esac
                install_dir=$2; shift
                ;;
            --install-dir=*)
                install_dir=${1#*=}
                [ -n "${install_dir}" ] || die install-dir-needs-a-nonempty-directory
                ;;
            --no-modify-path) modify_path=0 ;;
            --replace-unmanaged) replace_unmanaged=1 ;;
            --public) public=1 ;;
            --uninstall) action=uninstall ;;
            -h | --help)
                usage; exit 0
                ;;
            *) {
                warn unknown-option "$1"
                warn run-with-help-for-options; exit 1
            } ;;
        esac
        shift
    done
    reject_ambient_uninstall
    if [ "${action}" = uninstall ] && [ "${replace_unmanaged}" = 1 ]; then die replace-unmanaged-is-install-only; fi
    if [ "${public}" = 0 ] && [ "${action}" = install ] && [ "${version_requested}" = 0 ]; then
        version=$(
            setting VERSION
            printf .
        )
        version=${version%.}
        [ -z "${version}" ] || version_requested=1
    fi
    if [ "${action}" = uninstall ] && [ "${version_requested}" = 1 ]; then die version-is-install-only; fi
    version=${version#v}
    if [ "${action}" = install ]; then
        if [ "${version_requested}" = 1 ] && [ "${version}" != "${release_version}" ]; then
            die this-installer-is-for-v-obtain "${release_version}"
        fi
        version=${release_version}
    fi
    if [ "${public}" = 1 ]; then
        [ "${action}" = install ] && [ "${version_requested}" = 1 ] && [ -z "${download_base}" ] ||
            die public-install-requires-an-explicit-version
    fi
    [ -n "${HOME:-}" ] || die home-is-not-set
    if [ -z "${install_dir}" ]; then
        install_dir=$(
            default_install_directory
            printf .
        )
        install_dir=${install_dir%.}
    fi
    case "${install_dir}" in /*) ;; *) die the-install-directory-must-be-absolute ;; esac
    require_line_path "${HOME}"
    require_line_path "${install_dir}"
    case "${install_dir}" in / | //) die choose-a-user-install-directory-below ;; esac
    while [ "${install_dir}" != / ] && [ "${install_dir%/}" != "${install_dir}" ]; do install_dir=${install_dir%/}; done
    [ "${install_dir}" != / ] || die choose-a-user-install-directory-below
    bind_destination
}
bind_destination() {
    binary=${install_dir%/}/${command_name}
    state=${install_dir%/}/.${command_name}-install
    lock=${install_dir%/}/.${command_name}-install.lock
}

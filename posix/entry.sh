# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

main() {
    parse_args "$@"
    transport=local
    if [ "${action}" = install ]; then
        case "${download_base}" in '' | https://*) transport=https ;; esac
    fi
    require_installer_commands "${action}" "${transport}"
    case "${identity_kernel}" in Darwin) identity_option=-f ;; *) identity_option=-c ;; esac
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/${command_name}-install.XXXXXX") || die 'Could not create a temporary directory.'
    trap cleanup 0
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    if [ "${action}" = uninstall ]; then
        uninstall; return
    fi
    printf '\n%s installer\n\n' "${product_name}"
    detect_platform
    step System "${system}"
    inventory
    preflight=${fingerprint}
    if [ "${unmanaged}" = 1 ]; then note Replacing "Explicit replacement selected for ${binary}; the original will be retained outside the install directory."; fi
    download_and_verify
    install
}
main "$@"

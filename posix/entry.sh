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
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/${command_name}-install.XXXXXX") || die could-not-create-a-temporary-directory
    trap 'cleanup "$?"; exit "$?"' 0
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    trap 'exit 1' PIPE
    if [ "${action}" = install ]; then
        say installer-title "${product_name}"
        detect_platform
        say installer-system "${system}"
        inventory
        if [ "${unmanaged}" = 1 ]; then say explicit-replacement-selected-for-the-original "${binary}"; fi
        download_and_verify
    fi
    # Treat a closed output pipe as a write failure so shells that skip the
    # EXIT trap on SIGPIPE still clean up locks and staging.
    trap '' PIPE
    if [ "${action}" = uninstall ]; then
        uninstall
    else
        install
    fi
}
main "$@"

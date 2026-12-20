# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

require_regular() { if [ -f "$1" ] && [ ! -h "$1" ] && [ -r "$1" ]; then :; else die "Installer-owned file is missing, nonregular or unreadable: $1" 'No program was replaced or removed. Inspect this exact file; do not delete the shared directory.'; fi; }
owned_error() { die "Cannot verify installer receipt: ${state}" 'Receipt contents, manifest or owned artifacts are incomplete or changed. No program was replaced or removed.' 'Preserve this state for inspection, or choose another install directory.'; }
# Inspect each existing ancestor: permission denial must never masquerade as absence.
check_directory() {
    checked=$1
    while [ ! -e "${checked}" ] && [ ! -h "${checked}" ]; do
        [ "${checked}" != / ] || break
        checked=${checked%/*}
        [ -n "${checked}" ] || checked=/
    done
    if [ -d "${checked}" ] && [ -r "${checked}" ] && [ -x "${checked}" ]; then :; else
        die "Install directory or ancestor is nonregular or inaccessible: ${checked}"
    fi
    [ -w "${checked}" ] || die "Install directory or ancestor is not writable: ${checked}" 'Nothing was changed. Check directory permissions before retrying.'
}
refuse_unmanaged() {
    if [ "${action}" = uninstall ]; then
        die "Existing executable has no installer receipt: ${binary}" \
            'This installer has no record that it installed this file, so it cannot remove it.' \
            'No program or PATH entry was changed. Use the method that installed it to remove it; if its origin is unknown, inspect and preserve it before deciding what to remove.'
    fi
    retry_options="--install-dir $(shell_quote "${install_dir}")"
    if [ "${version_requested}" = 1 ]; then retry_options="${retry_options} --version $(shell_quote "${version}")"; fi
    if [ "${modify_path}" = 0 ]; then retry_options="${retry_options} --no-modify-path"; fi
    retry_options="${retry_options} --replace-unmanaged"
    # With stdin execution, $0 names the shell rather than a saved installer.
    retry_script=''
    case "${0##*/}" in sh | dash | bash | ash | ksh | zsh | -*) : ;;
        *) if [ -f "$0" ] && [ -r "$0" ]; then
            case "$0" in /*) retry_script=$0 ;; *) retry_script=$(pwd -P)/$0 ;; esac
        fi ;;
    esac
    if [ -n "${retry_script}" ]; then
        retry_instruction="To replace only this file and keep its original bytes in a recovery backup, run:"
    else
        retry_script=./install-${command_name}.sh
        retry_instruction="This installer cannot locate its saved file. Save this installer as ${retry_script}, then run this example to replace only the named executable and keep its original bytes in a recovery backup:"
    fi
    quoted_script=$(shell_quote "${retry_script}")
    die "Existing executable has no installer receipt: ${binary}" \
        'This installer has no record that it installed this file, so replacement needs your explicit choice.' \
        'No program or PATH entry was changed.' \
        "${retry_instruction}" \
        "sh ${quoted_script} ${retry_options}" \
        'The backup location will be printed. Keep it until you have verified the replacement.'
}

inventory() {
    check_directory "${install_dir}"
    if [ ! -e "${lock}" ] && [ ! -h "${lock}" ]; then :; else
        die "Installation lock exists: ${lock}" 'Nothing was changed. Inspect the owning process before removing a stale lock.'
    fi
    if [ "${modify_path}" = 1 ]; then
        if [ ! -e "${HOME}/.cli-installer-path.lock" ] && [ ! -h "${HOME}/.cli-installer-path.lock" ]; then :; else
            die "PATH lock exists: ${HOME}/.cli-installer-path.lock" 'Nothing was changed. Inspect the owning process before removing a stale lock.'
        fi
    fi
    inspect_state
}
inspect_state() {
    managed=0
    binary_present=0
    old_version=''
    record_count=0
    created_dir=0
    unmanaged=0
    for retained in "${install_dir%/}/.${command_name}-stage."*; do
        [ "${retained}" != "${stage}" ] || continue
        if [ -n "${stage}" ] && [ -d "${stage}" ] && [ -d "${retained}" ]; then
            retained_identity=$(stat -L "${identity_option}" '%d:%i' "${retained}") || die "Could not identify staging path: ${retained}"
            stage_identity=$(stat -L "${identity_option}" '%d:%i' "${stage}") || die "Could not identify active staging: ${stage}"
            [ "${retained_identity}" != "${stage_identity}" ] || continue
        fi
        if [ -e "${retained}" ] || [ -h "${retained}" ]; then
            die "Incomplete prior transaction requires inspection: ${retained}" 'Nothing was changed. Preserve previous-binary/previous-state and inspect the recovery files before retrying.'
        fi
    done
    if [ -e "${state}" ] || [ -h "${state}" ]; then
        validate_state
        managed=1
    elif [ -e "${binary}" ] || [ -h "${binary}" ]; then
        if [ -f "${binary}" ] && [ ! -h "${binary}" ]; then :; else
            die "Target is not an ordinary file: ${binary}" 'Nothing was changed. Inspect the target; replacement does not bypass this protection.'
        fi
        if [ -r "${binary}" ] && [ -x "${binary}" ]; then :; else
            die "Receiptless target is not a readable executable: ${binary}" 'Nothing was changed. Check its permissions or choose another directory.'
        fi
        if [ "${action}" = uninstall ] || [ "${replace_unmanaged}" = 0 ]; then
            refuse_unmanaged
        fi
        unmanaged=1
        binary_present=1
    fi
    fingerprint="${managed}:${unmanaged}:${binary_present}"
    if [ "${binary_present}" = 1 ]; then
        inventory_hash=$(sha256_of "${binary}")
        inventory_identity=$(stat -L "${identity_option}" '%d:%i' "${binary}") || die "Could not identify target: ${binary}"
        fingerprint="${fingerprint}:${inventory_hash}:${inventory_identity}"
    fi
    if [ "${managed}" = 1 ]; then
        inventory_state=$(sha256_of "${state}/state.sha256")
        fingerprint="${fingerprint}:${inventory_state}"
    fi
    if [ -d "${install_dir}" ]; then
        inventory_directory=$(cd "${install_dir}" && pwd -P) || die "Could not resolve install directory: ${install_dir}"
        inventory_identity=$(stat -L "${identity_option}" '%d:%i' "${install_dir}/.") || die "Could not identify install directory: ${install_dir}"
        if [ "${unmanaged}" = 1 ] && [ "${inventory_directory}" = / ]; then die 'Cannot preserve an unmanaged recovery backup outside a filesystem-root install directory.' 'Nothing was changed. Preserve the executable manually and choose a non-root directory.'; fi
        fingerprint="${fingerprint}:${inventory_directory}:${inventory_identity}"
    fi
}

# Receipt files are data, never shell code. Its manifest covers every owned file.
state_files() {
    printf '%s\n' format owner location binary.sha256 version created-dir path-count legal-files
    while IFS= read -r legal; do printf 'legal/%s\n' "${legal}"; done <"$1/legal-files"
    record_index=0
    while [ "${record_index}" -lt "${record_count}" ]; do
        printf 'paths/%s.file\npaths/%s.line\npaths/%s.created\npaths/%s.identity\n' "${record_index}" "${record_index}" "${record_index}" "${record_index}"
        record_index=$((record_index + 1))
    done
}
manifest_for() {
    state_files "$1" >"${tmp}/state-files"
    while IFS= read -r member; do
        digest=$(sha256_of "$1/${member}")
        printf '%s  %s\n' "${digest}" "${member}"
    done <"${tmp}/state-files"
}
seal_state() {
    manifest_for "$1" >"${tmp}/state-manifest"
    cp "${tmp}/state-manifest" "$1/state.sha256"
}
validate_state() {
    if [ -d "${state}" ] && [ ! -h "${state}" ]; then :; else
        die "Installer state is not an ordinary directory: ${state}" 'Nothing was changed. Preserve this state for inspection.'
    fi
    if [ -r "${state}" ] && [ -x "${state}" ]; then :; else
        die "Installer state is inaccessible: ${state}" 'Nothing was changed. Check read/search permissions before retrying.'
    fi
    for member in format owner location binary.sha256 version created-dir path-count legal-files state.sha256; do require_regular "${state}/${member}"; done
    format=$(cat "${state}/format")
    owner=$(cat "${state}/owner")
    location=$(cat "${state}/location")
    if [ "${format}" = tectrun-posix-1 ] && [ "${owner}" = "${product_id}:${command_name}" ]; then :; else owned_error; fi
    case "${location}" in /*) : ;; *) owned_error ;; esac
    require_line_path "${location}"
    requested_physical=$(cd "${install_dir}" && pwd -P) || owned_error
    [ "${requested_physical}" = "${location}" ] ||
        die "Receipt location differs from requested physical directory: ${location}" "Use the recorded directory: --install-dir $(shell_quote "${location}")"
    created_dir=$(cat "${state}/created-dir")
    case "${created_dir}" in 0 | 1) ;; *) owned_error ;; esac
    record_count=$(cat "${state}/path-count")
    printf '%s\n' "${record_count}" | grep -Eq '^(0|[1-9][0-9]*)$' || owned_error
    [ "${record_count}" -le 100 ] || owned_error
    # Receipt-owned legal files may differ from the next product release.
    LC_ALL=C awk 'length($0)>120 || $0 !~ /^[A-Za-z0-9_][A-Za-z0-9_.-]*$/ || seen[$0]++ || NR>16 { exit 1 }' "${state}/legal-files" || owned_error
    state_files "${state}" >"${tmp}/expected-files"
    printf '%s\n' state.sha256 >>"${tmp}/expected-files"
    LC_ALL=C sort "${tmp}/expected-files" >"${tmp}/expected-sorted"
    (cd "${state}" && find . -type f | sed 's|^./||' | LC_ALL=C sort) >"${tmp}/actual-files"
    cmp -s "${tmp}/expected-sorted" "${tmp}/actual-files" || die "Installer receipt file inventory does not match this installer: ${state}" 'Nothing was changed. Use the matching installer to remove that installation, or choose a fresh directory; this installer does not convert receipts.'
    while IFS= read -r legal; do require_regular "${state}/legal/${legal}"; done <"${state}/legal-files"
    # No links, devices or additional (even empty) user directories may be erased.
    (cd "${state}" && find . ! -type f ! -type d) >"${tmp}/nonregular"
    [ ! -s "${tmp}/nonregular" ] || owned_error
    (cd "${state}" && find . -type d | LC_ALL=C sort) >"${tmp}/actual-dirs"
    printf '%s\n' . ./legal ./paths >"${tmp}/expected-dirs"
    cmp -s "${tmp}/expected-dirs" "${tmp}/actual-dirs" || owned_error
    manifest_for "${state}" >"${tmp}/computed-manifest"
    cmp -s "${state}/state.sha256" "${tmp}/computed-manifest" || owned_error
    record_index=0
    while [ "${record_index}" -lt "${record_count}" ]; do
        path_created=$(cat "${state}/paths/${record_index}.created")
        case "${path_created}" in
            0 | 1) ;;
            0:*) printf '%s\n' "${path_created#0:}" | grep -Eq '^[0-9a-f]{64}$' || owned_error ;;
            *) owned_error ;;
        esac
        record_index=$((record_index + 1))
    done
    binary_present=0
    if [ -e "${binary}" ] || [ -h "${binary}" ]; then
        require_regular "${binary}"
        binary_present=1
    fi
    expected_binary=$(cat "${state}/binary.sha256")
    printf '%s\n' "${expected_binary}" | grep -Eq '^[0-9a-f]{64}$' || owned_error
    if [ "${binary_present}" = 1 ]; then
        actual_binary=$(sha256_of "${binary}")
        [ "${actual_binary}" = "${expected_binary}" ] || die "Managed executable was modified: ${binary}" "Receipt: ${state}. Nothing was changed. Preserve your changes or choose another directory; --replace-unmanaged does not apply."
    fi
    old_version=$(cat "${state}/version")
    stable_version "${old_version}" || owned_error
}

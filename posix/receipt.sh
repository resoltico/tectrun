# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

require_regular() { if [ -f "$1" ] && [ ! -h "$1" ] && [ -r "$1" ]; then :; else {
    warn installer-owned-file-is-missing-nonregular "$1"
    warn no-program-was-replaced-or-removed; exit 1
}; fi; }
owned_error() {
    warn cannot-verify-installer-receipt "${state}"
    warn receipt-contents-manifest-or-owned-artifacts
    die preserve-this-state-for-inspection-or
}
# Inspect each existing ancestor: permission denial must never masquerade as absence.
check_directory() {
    checked=$1
    while [ ! -e "${checked}" ] && [ ! -h "${checked}" ]; do
        [ "${checked}" != / ] || break
        checked=${checked%/*}
        [ -n "${checked}" ] || checked=/
    done
    if [ -d "${checked}" ] && [ -r "${checked}" ] && [ -x "${checked}" ]; then :; else
        die install-directory-or-ancestor-is-nonregular "${checked}"
    fi
    [ -w "${checked}" ] || {
        warn install-directory-or-ancestor-is-not "${checked}"
        warn nothing-was-changed-check-directory-permissions; exit 1
    }
}
refuse_unmanaged() {
    warn unmanaged-target "${binary}"
    if [ "${action}" = uninstall ]; then
        warn unmanaged-uninstall
        exit 1
    fi
    warn unmanaged-replace
    retry_script=''
    # With stdin execution, $0 names the shell rather than a saved installer.
    case "${0##*/}" in sh | dash | bash | ash | ksh | zsh | -*) : ;;
        *) if [ -f "$0" ] && [ -r "$0" ]; then
            case "$0" in
                /*) retry_script=$0 ;;
                *) if read_physical_directory .; then retry_script=${physical_directory%/}/$0; fi ;;
            esac
        fi ;;
    esac
    if [ -n "${retry_script}" ] && is_single_line_path "${retry_script}"; then
        warn replacement-command
    else
        retry_script=./install-${command_name}.sh
        warn save-replacement-script "${retry_script}"
    fi
    print_install_command "${retry_script}" "${install_dir}" "${version}" "${modify_path}" "${public}" 1 >&2
    die keep-backup
}

inventory() {
    check_directory "${install_dir}"
    if [ ! -e "${lock}" ] && [ ! -h "${lock}" ]; then :; else
        {
            warn installation-lock-exists "${lock}"
            warn nothing-was-changed-inspect-the-owning; exit 1
        }
    fi
    if [ "${modify_path}" = 1 ]; then
        if [ ! -e "${HOME}/.cli-installer-path.lock" ] && [ ! -h "${HOME}/.cli-installer-path.lock" ]; then :; else
            {
                warn path-lock-exists-cli-installer-path "${HOME}/.cli-installer-path.lock"
                warn nothing-was-changed-inspect-the-owning; exit 1
            }
        fi
    fi
    inspect_state
    preflight=${fingerprint}
    destination_path=${install_dir}
    if [ -d "${install_dir}" ]; then
        destination_present=1
        destination_directory=${inventory_directory}
    else
        destination_present=0
        destination_anchor=${checked}
        resolve_physical_directory "${checked}" || die could-not-resolve-install-directory "${checked}"
        anchor_directory=${physical_directory}
        anchor_identity=$(directory_identity "${anchor_directory}") || die could-not-identify-install-directory "${checked}"
        walk_missing_destination record >"${tmp}/destination-route"
    fi
}
resolve_physical_directory() {
    read_physical_directory "$1" || return 1
    require_line_path "${physical_directory}"
}
directory_identity() {
    stat -L "${identity_option}" '%d:%i' "${1%/}/."
}
inspect_state() {
    inventory_directory=''
    managed=0
    binary_present=0
    old_version=''
    record_count=0
    created_dir=0
    unmanaged=0
    for retained in "${install_dir%/}/.${command_name}-stage."*; do
        [ "${retained}" != "${stage}" ] || continue
        if [ -n "${stage}" ] && [ -d "${stage}" ] && [ -d "${retained}" ]; then
            retained_identity=$(stat -L "${identity_option}" '%d:%i' "${retained}") || die could-not-identify-staging-path "${retained}"
            stage_identity=$(stat -L "${identity_option}" '%d:%i' "${stage}") || die could-not-identify-active-staging "${stage}"
            [ "${retained_identity}" != "${stage_identity}" ] || continue
        fi
        if [ -e "${retained}" ] || [ -h "${retained}" ]; then
            {
                warn incomplete-prior-transaction-requires-inspection "${retained}"
                warn nothing-was-changed-preserve-previous-binary; exit 1
            }
        fi
    done
    if [ -e "${state}" ] || [ -h "${state}" ]; then
        validate_state
        managed=1
    elif [ -e "${binary}" ] || [ -h "${binary}" ]; then
        if [ -f "${binary}" ] && [ ! -h "${binary}" ]; then :; else
            {
                warn target-is-not-an-ordinary-file "${binary}"
                warn nothing-was-changed-inspect-the-target; exit 1
            }
        fi
        if [ -r "${binary}" ] && [ -x "${binary}" ]; then :; else
            {
                warn receiptless-target-is-not-a-readable "${binary}"
                warn nothing-was-changed-check-its-permissions; exit 1
            }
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
        inventory_identity=$(stat -L "${identity_option}" '%d:%i' "${binary}") || die could-not-identify-target "${binary}"
        fingerprint="${fingerprint}:${inventory_hash}:${inventory_identity}"
    fi
    if [ "${managed}" = 1 ]; then
        inventory_state=$(sha256_of "${state}/state.sha256")
        fingerprint="${fingerprint}:${inventory_state}"
    fi
    if [ -d "${install_dir}" ]; then
        resolve_physical_directory "${install_dir}" || die could-not-resolve-install-directory "${install_dir}"
        inventory_directory=${physical_directory}
        inventory_identity=$(directory_identity "${install_dir}") || die could-not-identify-install-directory "${install_dir}"
        if [ "${unmanaged}" = 1 ] && [ "${inventory_directory}" = / ]; then {
            warn cannot-preserve-an-unmanaged-recovery-backup
            warn nothing-was-changed-preserve-the-executable; exit 1
        }; fi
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
receipt_inventory_error() {
    # Use actual directory entries for the diagnostic. A line from find's
    # inventory could instead be part of a name containing a newline.
    for receipt_subdir in . legal paths; do
        receipt_parent=${state}/${receipt_subdir}
        [ ! -h "${receipt_parent}" ] && [ -d "${receipt_parent}" ] || continue
        for receipt_member in "${receipt_parent}"/* "${receipt_parent}"/.[!.]* "${receipt_parent}"/..?*; do
            [ -h "${receipt_member}" ] || [ -e "${receipt_member}" ] || continue
            receipt_name=${receipt_member#"${receipt_parent}"/}
            case "${receipt_subdir}:${receipt_name}" in
                .:legal | .:paths)
                    if [ ! -h "${receipt_member}" ] && [ -d "${receipt_member}" ]; then continue; fi
                    ;;
                *)
                    if [ "${receipt_subdir}" != . ]; then receipt_name=${receipt_subdir}/${receipt_name}; fi
                    if [ ! -h "${receipt_member}" ] && [ -f "${receipt_member}" ] &&
                        is_single_line_path "${receipt_name}" &&
                        grep -Fxq -- "${receipt_name}" "${tmp}/expected-files"; then continue; fi
                    ;;
            esac
            if is_single_line_path "${receipt_name}" &&
                printf '%s\n' "${receipt_name}" | LC_ALL=C grep -Eq '^[ -~]{1,160}$'; then
                warn unexpected-receipt-member "${receipt_name}"
            fi
            owned_error
        done
    done
    owned_error
}
validate_state() {
    if [ -d "${state}" ] && [ ! -h "${state}" ]; then :; else
        {
            warn installer-state-is-not-an-ordinary "${state}"
            warn nothing-was-changed-preserve-this-state; exit 1
        }
    fi
    if [ -r "${state}" ] && [ -x "${state}" ]; then :; else
        {
            warn installer-state-is-inaccessible "${state}"
            warn nothing-was-changed-check-read-search; exit 1
        }
    fi
    for member in format owner location binary.sha256 version created-dir path-count legal-files state.sha256; do require_regular "${state}/${member}"; done
    format=$(cat "${state}/format")
    owner=$(cat "${state}/owner")
    if [ "${format}" = tectrun-posix-1 ] && [ "${owner}" = "${product_id}:${command_name}" ]; then :; else owned_error; fi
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
    cmp -s "${tmp}/expected-sorted" "${tmp}/actual-files" || receipt_inventory_error
    while IFS= read -r legal; do require_regular "${state}/legal/${legal}"; done <"${state}/legal-files"
    # No links, devices or additional (even empty) user directories may be erased.
    (cd "${state}" && find . ! -type f ! -type d) >"${tmp}/nonregular"
    [ ! -s "${tmp}/nonregular" ] || receipt_inventory_error
    (cd "${state}" && find . -type d | LC_ALL=C sort) >"${tmp}/actual-dirs"
    printf '%s\n' . ./legal ./paths >"${tmp}/expected-dirs"
    cmp -s "${tmp}/expected-dirs" "${tmp}/actual-dirs" || receipt_inventory_error
    manifest_for "${state}" >"${tmp}/computed-manifest"
    cmp -s "${state}/state.sha256" "${tmp}/computed-manifest" || owned_error
    IFS= read -r location <"${state}/location" || owned_error
    case "${location}" in /*) : ;; *) owned_error ;; esac
    is_single_line_path "${location}" || owned_error
    # Some shells discard NUL during reads. Check the exact serialized bytes
    # and tie the path used below to the manifest we just verified.
    printf '%s\n' "${location}" >"${tmp}/serialized-location"
    cmp -s "${state}/location" "${tmp}/serialized-location" || owned_error
    location_digest=$(sha256_of "${tmp}/serialized-location") || owned_error
    grep -Fxq -- "${location_digest}  location" "${tmp}/computed-manifest" || owned_error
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
        [ "${actual_binary}" = "${expected_binary}" ] || {
            warn managed-executable-was-modified "${binary}"
            warn receipt-nothing-was-changed-preserve-your "${state}"; exit 1
        }
    fi
    old_version=$(cat "${state}/version")
    stable_version "${old_version}" || owned_error
    resolve_physical_directory "${install_dir}" || owned_error
    if [ "${physical_directory}" != "${location}" ]; then
        warn receipt-location "${location}"
        printf '%s %s\n' '--install-dir' "$(command_quote "${location}")" >&2
        exit 1
    fi
}

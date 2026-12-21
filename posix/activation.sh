# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

report_command_paths() {
    found=$(command -v "${command_name}" 2>/dev/null || true)
    if [ -n "${found}" ] && [ "${found}" != "${binary}" ]; then
        selected_identity=$(stat -L "${identity_option}" '%d:%i' "${found}" 2>/dev/null) || selected_identity=''
        installed_identity=$(stat -L "${identity_option}" '%d:%i' "${binary}" 2>/dev/null) || installed_identity=''
        if [ -z "${selected_identity}" ] || [ "${selected_identity}" != "${installed_identity}" ]; then
            say the-installer-session-finds-another "${command_name}" "${found}"
        fi
    fi
}

install() {
    acquire
    locked_inventory=${fingerprint}
    install_dir=${inventory_directory}
    bind_destination
    acquire_path_lock
    if [ "${unmanaged}" = 1 ]; then
        say plan-replace "${product_name}" "${new_version}" "${binary}"
    elif [ "${managed}" = 1 ]; then
        say plan-update "${product_name}" "${new_version}" "${binary}"
    else
        say plan-install "${product_name}" "${new_version}" "${binary}"
    fi
    stage=$(mktemp -d "${install_dir%/}/.${command_name}-stage.XXXXXX") || die could-not-create-private-staging-beside
    new_state=${stage}/new-state
    mkdir -p "${new_state}/legal" "${new_state}/paths"
    if [ "${managed}" = 1 ]; then
        if [ "${binary_present}" = 1 ]; then cp -p "${binary}" "${stage}/previous-binary"; fi
        record_index=0
        while [ "${record_index}" -lt "${record_count}" ]; do
            cp "${state}/paths/${record_index}.file" "${new_state}/paths/${record_index}.file"
            cp "${state}/paths/${record_index}.line" "${new_state}/paths/${record_index}.line"
            cp "${state}/paths/${record_index}.created" "${new_state}/paths/${record_index}.created"
            cp "${state}/paths/${record_index}.identity" "${new_state}/paths/${record_index}.identity"
            record_index=$((record_index + 1))
        done
    fi
    if [ "${unmanaged}" = 1 ]; then
        say only-will-be-replaced-existing-path "${binary}"
        recovery=$(mktemp -d "${inventory_directory%/*}/.${command_name}-recovery.XXXXXX") || die could-not-exclusively-create-a-recovery
        say keep-the-original-executable-at "${recovery}" "${command_name}"
        cp -p "${binary}" "${recovery}/${command_name}" || die could-not-preserve-the-unmanaged-executable "${binary}"
        say original-executable-retained-at-uninstall-will "${recovery}" "${command_name}"
    fi
    cp "${candidate}" "${stage}/new-binary"
    chmod 755 "${stage}/new-binary"
    for legal in ${legal_files}; do cp "${tmp}/extract/${legal}" "${new_state}/legal/${legal}"; done
    : >"${new_state}/legal-files"
    for legal in ${legal_files}; do printf '%s\n' "${legal}" >>"${new_state}/legal-files"; done
    printf 'tectrun-posix-1\n' >"${new_state}/format"
    printf '%s:%s\n' "${product_id}" "${command_name}" >"${new_state}/owner"
    printf '%s\n' "${install_dir}" >"${new_state}/location"
    printf '%s\n' "${new_version}" >"${new_state}/version"
    sha256_of "${stage}/new-binary" >"${new_state}/binary.sha256"
    printf '%s\n' "${created_dir}" >"${new_state}/created-dir"
    plan_path
    if [ -s "${stage}/path-actions" ]; then
        while IFS= read -r planned_index; do
            planned_file=$(cat "${new_state}/paths/${planned_index}.file")
            say add-a-path-entry-to "${planned_file}"
        done <"${stage}/path-actions"
    else say keep-the-existing-shell-startup-configuration; fi
    printf '%s\n' "${record_count}" >"${new_state}/path-count"
    seal_state "${new_state}"
    (
        inspect_state
        [ "${fingerprint}" = "${locked_inventory}" ] || {
            warn installation-changed-before-activation "${binary}"
            warn nothing-was-replaced-inspect-the-current; exit 1
        }
    )
    new_binary_id=$(stat -L "${identity_option}" '%d:%i' "${stage}/new-binary")
    new_binary_hash=$(cat "${new_state}/binary.sha256")
    new_state_id=$(stat -L "${identity_option}" '%d:%i' "${new_state}")
    transition=1
    append_owned_paths
    if [ "${path_receipt_changed}" = 1 ]; then seal_state "${new_state}"; fi
    if [ "${managed}" = 1 ]; then activation_move previous-state could-not-stage-previous-installer-state "${state}" "${state}" "${stage}/previous-state"; fi
    activation_move binary could-not-activate-the-program "${binary}" -f "${stage}/new-binary" "${binary}"
    activation_move ownership could-not-activate-installer-ownership "${state}" "${new_state}" "${state}"
    transition=0
    remove_created_dir=0
    cleanup 0
    if [ -n "${old_version}" ] && [ "${old_version}" = "${new_version}" ]; then
        say reinstalled "${binary}" "${new_version}"
    elif [ -n "${old_version}" ]; then
        say updated-from "${binary}" "${old_version}"
    else say installed-at "${binary}"; fi
    if [ "${modify_path}" = 0 ]; then
        say persistent-and-current-session-path-left
    elif [ "${path_ready}" = 0 ]; then say no-startup-entry-was-added-use; fi
    report_command_paths
    quoted_install=$(command_quote "${install_dir}")
    if [ "${startup_appended}" = 1 ]; then say open-a-new-terminal-after-path-change; fi
    say save-offline-installer install.sh "v${new_version}" "${docs_url}/tag/v${new_version}"
    printf 'sh install.sh --uninstall --install-dir %s\n' "${quoted_install}"
}

uninstall() {
    inventory
    if [ "${destination_present}" = 0 ]; then
        say no-managed-install "${product_name}" "${install_dir}"; return
    fi
    acquire
    acquire_path_lock
    if [ "${managed}" = 0 ]; then
        say no-managed-install "${product_name}" "${install_dir}"; return
    fi
    install_dir=${location}
    bind_destination
    shared=0
    for entry in "${install_dir}"/* "${install_dir}"/.[!.]* "${install_dir}"/..?*; do
        [ -e "${entry}" ] || [ -h "${entry}" ] || continue
        case "${entry}" in "${binary}" | "${state}" | "${lock}") ;; *) shared=1 ;; esac
    done
    stage=$(mktemp -d "${install_dir%/}/.${command_name}-stage.XXXXXX") || die could-not-create-private-staging-beside
    say uninstall-at "${product_name}" "${old_version}" "${binary}"
    path_left_for_review=0
    if [ "${modify_path}" = 0 ]; then
        say left-unchanged-by-no-modify-path
    elif [ "${shared}" = 1 ]; then
        say left-unchanged-because-other-files-share
    else remove_owned_paths; fi
    uninstall_transition=1
    if [ "${binary_present}" = 1 ]; then activation_move uninstall-binary could-not-stage-the-owned-executable "${binary}" "${binary}" "${stage}/previous-binary"; fi
    activation_move uninstall-state could-not-stage-installer-ownership-for "${state}" "${state}" "${stage}/previous-state"
    # One assignment command is the commit point for files and PATH together.
    uninstall_transition=0 rewrite_owned=0
    if [ "${modify_path}" = 0 ] || [ "${shared}" = 1 ]; then
        report_retained_startup_paths "${stage}/previous-state"
    elif [ "${path_left_for_review}" = 1 ]; then
        say retained-path-after-uninstall
    fi
    # Empty installer-created fish fragments are removed only after PATH commits.
    record_index=0
    while [ "${record_index}" -lt "${rewrite_count}" ]; do
        rw_remove=${stage}/rewrite.${record_index}
        file=$(cat "${rw_remove}/file")
        path_created=$(cat "${rw_remove}/created")
        case "${file}" in
            */fish/conf.d/"${command_name}".fish)
                if [ "${path_created}" = 1 ] && [ -f "${file}" ] && [ ! -h "${file}" ] && [ ! -s "${file}" ]; then
                    current_identity=$(stat -L "${identity_option}" '%d:%i' "${file}")
                    removal_identity=$(cat "${rw_remove}/identity")
                    if [ "${current_identity}" = "${removal_identity}" ]; then rm -f "${file}"; fi
                fi
                ;;
            *) : ;;
        esac
        record_index=$((record_index + 1))
    done
    remove_created_dir=${created_dir}
    cleanup 0
    say has-been-uninstalled "${product_name}"
}

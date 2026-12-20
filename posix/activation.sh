# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

report_command_paths() {
    found=$(command -v "${command_name}" 2>/dev/null || true)
    if [ -n "${found}" ] && [ "${found}" != "${binary}" ]; then
        selected_identity=$(stat -L "${identity_option}" '%d:%i' "${found}" 2>/dev/null) || selected_identity=''
        installed_identity=$(stat -L "${identity_option}" '%d:%i' "${binary}" 2>/dev/null) || installed_identity=''
        if [ -z "${selected_identity}" ] || [ "${selected_identity}" != "${installed_identity}" ]; then
            note PATH "The installer session finds another ${command_name}: ${found}"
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
        install_action=Replace
    elif [ "${managed}" = 1 ]; then
        install_action=Update
    else install_action=Install; fi
    step Plan "${install_action} ${product_name} ${new_version} at ${binary}."
    stage=$(mktemp -d "${install_dir%/}/.${command_name}-stage.XXXXXX") || die 'Could not create private staging beside the destination.'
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
        note Replacing "Only ${binary} will be replaced; existing PATH entries remain unowned."
        recovery=$(mktemp -d "${inventory_directory%/*}/.${command_name}-recovery.XXXXXX") || die 'Could not exclusively create a recovery directory outside the install directory.'
        step Plan "Keep the original executable at ${recovery}/${command_name}."
        cp -p "${binary}" "${recovery}/${command_name}" || die "Could not preserve the unmanaged executable: ${binary}"
        note Recovery "Original executable retained at ${recovery}/${command_name}; uninstall will not delete it."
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
            step Plan "Add a PATH entry to ${planned_file}."
        done <"${stage}/path-actions"
    else step Plan 'Keep the existing shell startup configuration.'; fi
    printf '%s\n' "${record_count}" >"${new_state}/path-count"
    seal_state "${new_state}"
    (
        inspect_state
        [ "${fingerprint}" = "${locked_inventory}" ] || die "Installation changed before activation: ${binary}" 'Nothing was replaced. Inspect the current target and retry.'
    )
    new_binary_id=$(stat -L "${identity_option}" '%d:%i' "${stage}/new-binary")
    new_binary_hash=$(cat "${new_state}/binary.sha256")
    new_state_id=$(stat -L "${identity_option}" '%d:%i' "${new_state}")
    transition=1
    append_owned_paths
    if [ "${path_receipt_changed}" = 1 ]; then seal_state "${new_state}"; fi
    if [ "${managed}" = 1 ]; then activation_move previous-state "Could not stage previous installer state: ${state}" "${state}" "${stage}/previous-state"; fi
    activation_move binary "Could not activate the program: ${binary}" -f "${stage}/new-binary" "${binary}"
    activation_move ownership "Could not activate installer ownership: ${state}" "${new_state}" "${state}"
    transition=0
    remove_created_dir=0
    if [ -n "${old_version}" ] && [ "${old_version}" = "${new_version}" ]; then
        step Installed "${binary} (reinstalled ${new_version})"
    elif [ -n "${old_version}" ]; then
        step Installed "${binary} (updated from ${old_version})"
    else step Installed "${binary}"; fi
    if [ "${modify_path}" = 0 ]; then
        note PATH 'persistent and current-session PATH left unchanged'
    elif [ "${path_ready}" = 0 ]; then note PATH 'No startup entry was added; use the full path or configure PATH manually.'; fi
    printf '\n%s %s is installed.\n' "${product_name}" "${new_version}"
    report_command_paths
    case "${login_shell}" in
        */fish)
            quoted_binary=$(fish_quote "${binary}")
            quoted_install=$(fish_quote "${install_dir}")
            ;;
        *)
            quoted_binary=$(shell_quote "${binary}")
            quoted_install=$(shell_quote "${install_dir}")
            ;;
    esac
    printf 'Open a new terminal after a PATH change. Run: %s --help\n' "${quoted_binary}"
    printf 'To uninstall, save/reuse this reviewed installer as install.sh, then run:\n'
    printf 'sh install.sh --uninstall --install-dir %s\n' "${quoted_install}"
    printf 'Guide: %s\n' "${docs_url}"
}

uninstall() {
    inventory
    preflight=${fingerprint}
    if [ ! -d "${install_dir}" ]; then
        printf '%s is not installed in %s. Nothing was changed.\n' "${product_name}" "${install_dir}"; return
    fi
    acquire
    acquire_path_lock
    if [ "${managed}" = 0 ]; then
        printf '%s is not installed in %s. Nothing was changed.\n' "${product_name}" "${install_dir}"; return
    fi
    install_dir=${location}
    bind_destination
    shared=0
    for entry in "${install_dir}"/* "${install_dir}"/.[!.]* "${install_dir}"/..?*; do
        [ -e "${entry}" ] || [ -h "${entry}" ] || continue
        case "${entry}" in "${binary}" | "${state}" | "${lock}") ;; *) shared=1 ;; esac
    done
    stage=$(mktemp -d "${install_dir%/}/.${command_name}-stage.XXXXXX") || die 'Could not create private staging beside the destination.'
    step Plan "Uninstall ${product_name} ${old_version} at ${binary}."
    if [ "${modify_path}" = 0 ]; then
        note PATH 'left unchanged by --no-modify-path; remove owned startup entries manually if needed'
    elif [ "${shared}" = 1 ]; then
        note PATH 'left unchanged because other files share this directory'
    else remove_owned_paths; fi
    uninstall_transition=1
    if [ "${binary_present}" = 1 ]; then activation_move uninstall-binary "Could not stage the owned executable for removal: ${binary}" "${binary}" "${stage}/previous-binary"; fi
    activation_move uninstall-state "Could not stage installer ownership for removal: ${state}" "${state}" "${stage}/previous-state"
    # One assignment command is the commit point for files and PATH together.
    uninstall_transition=0 rewrite_owned=0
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
    printf '%s has been uninstalled.\n' "${product_name}"
}

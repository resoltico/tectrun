# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

# A signal must not arrive between a successful rename and its rollback flag.
# The child ignores group signals only for this move; the parent remembers
# interruption, records the completed move, then honors the original exit code.
activation_move() {
    activation_phase=$1
    activation_error=$2
    activation_path=$3
    shift 3
    case "${activation_phase}" in previous-state | binary | ownership | uninstall-binary | uninstall-state) : ;; *) die invalid-activation-move ;; esac
    activation_signal=0
    activation_status=0
    trap 'activation_signal=130' INT
    trap 'activation_signal=143' TERM HUP
    (
        trap '' INT TERM HUP
        exec mv "$@"
    ) || activation_status=$?
    if [ "${activation_status}" = 0 ]; then
        case "${activation_phase}" in
            previous-state) state_moved=1 ;;
            binary) binary_switched=1 ;;
            ownership) state_switched=1 ;;
            uninstall-binary) uninstall_binary_moved=1 ;;
            uninstall-state) uninstall_state_moved=1 ;;
            *) die invalid-activation-move ;;
        esac
    fi
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    [ "${activation_signal}" = 0 ] || exit "${activation_signal}"
    if [ "${activation_status}" != 0 ]; then
        warn "${activation_error}" "${activation_path}"
        die move-exit "${activation_status}"
    fi
}

# In-place writes preserve symlink/hardlink identity. Immutable private images
# survive any failed write; ownership is recorded before opening the live file.
# Explicit result variables let callers handle failures without conditional
# function calls disabling errexit inside these recovery operations.
profile_rewrite() {
    profile_rewrite_status=1
    rw_file=$1
    rw_before=$2
    rw_after=$3
    rw_expected_identity=$4
    rw_dir=${stage}/rewrite.${rewrite_count}
    "${exclusive_mkdir}" "${rw_dir}" || return 0
    printf '%s\n' "${rw_file}" >"${rw_dir}/file" || return 0
    printf '%s\n' "${rw_expected_identity}" >"${rw_dir}/identity" || return 0
    cp "${rw_before}" "${rw_dir}/preimage" || return 0
    cp "${rw_after}" "${rw_dir}/postimage" || return 0
    rw_identity=$(stat -L "${identity_option}" '%d:%i' "${rw_file}") || return 0
    rw_expected_identity=$(cat "${rw_dir}/identity") || return 0
    [ "${rw_identity}" = "${rw_expected_identity}" ] && cmp -s "${rw_file}" "${rw_dir}/preimage" || return 0
    rewrite_count=$((rewrite_count + 1))
    rewrite_owned=1
    rw_signal=0
    rw_status=0
    trap 'rw_signal=130' INT || return 0
    trap 'rw_signal=143' TERM HUP || return 0
    (
        trap '' INT TERM HUP
        exec cat "${rw_after}"
    ) >"${rw_file}" || rw_status=$?
    if [ "${rw_status}" = 0 ]; then
        rw_identity=$(stat -L "${identity_option}" '%d:%i' "${rw_file}") || rw_status=1
        rw_expected_identity=$(cat "${rw_dir}/identity") || rw_status=1
        if [ "${rw_identity}" != "${rw_expected_identity}" ] || ! cmp -s "${rw_file}" "${rw_dir}/postimage"; then rw_status=1; fi
    fi
    if [ "${cleaning}" = 1 ]; then
        trap '' INT TERM HUP || return 0
    else
        trap 'exit 130' INT || return 0
        trap 'exit 143' TERM HUP || return 0
    fi
    if [ "${rw_status}" != 0 ]; then
        profile_restore "${rw_dir}"
        [ "${profile_restore_status}" = 0 ] || rewrite_recovery=1
        if [ "${rw_signal}" != 0 ] && [ "${cleaning}" = 0 ]; then exit "${rw_signal}"; fi
        # Even a successful immediate restore leaves this operation uncommitted.
        return 0
    fi
    if [ "${rw_signal}" != 0 ] && [ "${cleaning}" = 0 ]; then exit "${rw_signal}"; fi
    profile_rewrite_status=0
    return 0
}

profile_restore() {
    profile_restore_status=1
    rr_dir=$1
    if [ -f "${rr_dir}/restored" ]; then
        profile_restore_status=0; return 0
    fi
    # A failed restoration keeps its complete target and observed bytes intact;
    # cleanup must never reconstruct them from the now-partial live file.
    [ ! -f "${rr_dir}/restore-start" ] || return 0
    : >"${rr_dir}/restore-start" || return 0
    rr_file=$(cat "${rr_dir}/file") || return 0
    rr_identity=$(stat -L "${identity_option}" '%d:%i' "${rr_file}") || return 0
    printf '%s\n' "${rr_identity}" >"${rr_dir}/observed-identity" || return 0
    [ -f "${rr_file}" ] && [ -r "${rr_file}" ] || return 0
    cat "${rr_file}" >"${rr_dir}/observed" || return 0
    rr_expected_identity=$(cat "${rr_dir}/identity") || return 0
    [ "${rr_identity}" = "${rr_expected_identity}" ] && [ -w "${rr_file}" ] || return 0
    rr_size=$(wc -c <"${rr_dir}/observed") || return 0
    rr_size=${rr_size##* }
    rr_pre_size=$(wc -c <"${rr_dir}/preimage") || return 0
    rr_pre_size=${rr_pre_size##* }
    # A preimage already restored by another writer may have a later suffix.
    # Inverting the shorter postimage in that case would duplicate original bytes.
    if [ "${rr_size}" -ge "${rr_pre_size}" ]; then
        dd if="${rr_dir}/observed" of="${rr_dir}/check" bs=1 count="${rr_pre_size}" 2>/dev/null || return 0
        if cmp -s "${rr_dir}/check" "${rr_dir}/preimage"; then
            : >"${rr_dir}/restored" || return 0
            profile_restore_status=0; return 0
        fi
    fi
    rr_post_size=$(wc -c <"${rr_dir}/postimage") || return 0
    rr_post_size=${rr_post_size##* }
    # A completed write may have a later append: preserve that exact suffix.
    # A short write is attributable only when it is an exact postimage prefix.
    if [ "${rr_post_size}" = 0 ] && [ "${rr_size}" != 0 ]; then return 0; fi
    if [ "${rr_size}" -ge "${rr_post_size}" ]; then
        dd if="${rr_dir}/observed" of="${rr_dir}/check" bs=1 count="${rr_post_size}" 2>/dev/null || return 0
        cmp -s "${rr_dir}/check" "${rr_dir}/postimage" || return 0
        cp "${rr_dir}/preimage" "${rr_dir}/restore-image" || return 0
        dd if="${rr_dir}/observed" bs=1 skip="${rr_post_size}" conv=notrunc 2>/dev/null >>"${rr_dir}/restore-image" || return 0
    else
        dd if="${rr_dir}/postimage" of="${rr_dir}/check" bs=1 count="${rr_size}" 2>/dev/null || return 0
        cmp -s "${rr_dir}/check" "${rr_dir}/observed" || return 0
        cp "${rr_dir}/preimage" "${rr_dir}/restore-image" || return 0
    fi
    rr_identity=$(stat -L "${identity_option}" '%d:%i' "${rr_file}") || return 0
    rr_expected_identity=$(cat "${rr_dir}/identity") || return 0
    [ "${rr_identity}" = "${rr_expected_identity}" ] && cmp -s "${rr_file}" "${rr_dir}/observed" || return 0
    : >"${rr_dir}/restore-attempt" || return 0
    (
        trap '' INT TERM HUP
        exec cat "${rr_dir}/restore-image"
    ) >"${rr_file}" || return 0
    cmp -s "${rr_file}" "${rr_dir}/restore-image" || return 0
    : >"${rr_dir}/restored" || return 0
    profile_restore_status=0
    return 0
}
restore_profile_rewrites() {
    rr_index=${rewrite_count}
    : >"${stage}/rewrite-conflicts"
    while [ "${rr_index}" -gt 0 ]; do
        rr_index=$((rr_index - 1))
        rr_restore_dir=${stage}/rewrite.${rr_index}
        rr_restore_identity=$(cat "${rr_restore_dir}/identity") || {
            rewrite_recovery=1; continue
        }
        # Earlier entries may alias an unresolved later write. Do not make
        # another destructive recovery attempt against that same physical file.
        if grep -Fxq -- "${rr_restore_identity}" "${stage}/rewrite-conflicts"; then
            rewrite_recovery=1; continue
        fi
        profile_restore "${rr_restore_dir}"
        if [ "${profile_restore_status}" != 0 ]; then
            rewrite_recovery=1
            printf '%s\n' "${rr_restore_identity}" >>"${stage}/rewrite-conflicts"
        fi
    done
    rewrite_owned=0
}

rollback() {
    rollback_failed=0
    if [ "${state_switched}" = 1 ]; then
        rollback_state_id=$(stat -L "${identity_option}" '%d:%i' "${state}" 2>/dev/null) || rollback_state_id=''
        if [ -d "${state}" ] && [ ! -h "${state}" ] && [ "${rollback_state_id}" = "${new_state_id}" ] &&
            mv "${state}" "${stage}/failed-state"; then
            new_state=${stage}/failed-state
        else
            rollback_failed=1
            new_state=${state}
        fi
    fi
    rollback_paths
    if [ "${binary_switched}" = 1 ]; then
        rollback_binary_id=$(stat -L "${identity_option}" '%d:%i' "${binary}" 2>/dev/null) || rollback_binary_id=''
        if [ ! -f "${binary}" ] || [ -h "${binary}" ] || [ "${rollback_binary_id}" != "${new_binary_id}" ] ||
            [ "$(sha256_of "${binary}")" != "${new_binary_hash}" ]; then
            rollback_failed=1
        elif [ "${binary_present}" = 1 ]; then
            if [ "${unmanaged}" = 1 ]; then
                cp -p "${recovery}/${command_name}" "${stage}/previous-binary" || rollback_failed=1
            fi
            mv -f "${stage}/previous-binary" "${binary}" || rollback_failed=1
        else
            rm -f "${binary}" || rollback_failed=1
        fi
    fi
    if [ "${state_moved}" = 1 ]; then
        if [ ! -e "${state}" ] && [ ! -h "${state}" ]; then
            mv "${stage}/previous-state" "${state}" || rollback_failed=1
        else
            rollback_failed=1
        fi
    fi
    transition=0
    if [ -n "${path_preparation}" ]; then
        warn startup-preparation-could-not-be-completed "${path_preparation}"
        rollback_failed=1
    fi
    if [ "${rollback_failed}" = 1 ]; then
        warn recovery-files-remain-at-restoration-was "${stage}"
        stage=''
    fi
}
destination_removal_resolved() {
    # The pathname can go away or be replaced while cleanup is running.
    # A failed identity lookup alone does not establish either outcome.
    if remaining_identity=$(stat "${identity_option}" '%d:%i' "${install_dir}" 2>/dev/null); then
        [ "${remaining_identity}" = "${locked_directory_identity}" ] || return 0
        for remaining_entry in "${install_dir}"/* "${install_dir}"/.[!.]* "${install_dir}"/..?*; do
            if [ -e "${remaining_entry}" ] || [ -h "${remaining_entry}" ]; then return 0; fi
        done
        # A failed rmdir on a still-owned directory needs inspection unless
        # we positively observed an entry to retain.
        return 1
    fi
    remaining_parent=${install_dir%/*}
    remaining_parent=${remaining_parent:-/}
    [ -x "${remaining_parent}" ] &&
        find "${remaining_parent%/}/." ! -name . -prune >/dev/null 2>&1 &&
        [ ! -e "${install_dir}" ] && [ ! -h "${install_dir}" ]
}
cleanup() {
    cleanup_status=$1
    cleanup_failed=0
    cleaning=1
    trap '' INT TERM HUP PIPE USR1 USR2
    trap - 0
    stop_version_probe
    if [ "${uninstall_transition}" = 1 ]; then
        if [ "${uninstall_state_moved}" = 1 ]; then
            if [ ! -e "${state}" ] && [ ! -h "${state}" ]; then
                mv "${stage}/previous-state" "${state}" || rewrite_recovery=1
            else rewrite_recovery=1; fi
        fi
        if [ "${uninstall_binary_moved}" = 1 ]; then
            if [ ! -e "${binary}" ] && [ ! -h "${binary}" ]; then
                mv "${stage}/previous-binary" "${binary}" || rewrite_recovery=1
            else rewrite_recovery=1; fi
        fi
    fi
    if [ "${rewrite_owned}" = 1 ]; then restore_profile_rewrites; fi
    [ "${transition}" = 0 ] || rollback
    if [ "${rewrite_recovery}" = 1 ] && [ -n "${stage}" ]; then
        warn transaction-recovery-evidence-remains-at-inspect "${stage}"
        stage=''
    fi
    if [ -n "${stage}" ] && ! rm -rf "${stage}"; then
        cleanup_failed=1
        warn could-not-remove-transaction-cleanup-files "${stage}"
    fi
    if [ "${path_locked}" = 1 ]; then rmdir "${path_lock}" || {
        cleanup_failed=1
        warn could-not-remove-path-lock "${path_lock}"
    }; fi
    if [ "${locked}" = 1 ] && [ "$(directory_identity "${install_dir}" 2>/dev/null)" = "${locked_directory_identity}" ]; then rmdir "${lock}" || {
        cleanup_failed=1
        warn could-not-remove-installer-lock "${lock}"
    }; fi
    if [ -n "${tmp}" ] && ! rm -rf "${tmp}"; then
        cleanup_failed=1
        warn temporary-files-retained "${tmp}"
    fi
    if [ "${remove_created_dir:-0}" = 1 ]; then
        if [ ! -h "${install_dir}" ] &&
            [ "$(directory_identity "${install_dir}" 2>/dev/null)" = "${locked_directory_identity}" ] &&
            rmdir "${install_dir}" 2>/dev/null; then
            :
        elif ! destination_removal_resolved; then
            cleanup_failed=1
            warn could-not-remove-owned-directory "${install_dir}"
        fi
    fi
    if [ "${cleanup_failed}" = 1 ]; then
        [ "${cleanup_status}" != 0 ] || cleanup_status=1
        case "${committed_action}" in
            install) warn install-active-cleanup-incomplete "${binary}" ;;
            uninstall) warn uninstall-committed-cleanup-incomplete "${binary}" ;;
            *) : ;;
        esac
    fi
    if [ "$installer_message_failed" = 1 ] && [ "${cleanup_status}" = 0 ]; then cleanup_status=1; fi
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    return "${cleanup_status}"
}
destination_changed() {
    warn installation-changed-since-preflight "${binary}"
    warn nothing-was-replaced-inspect-the-current; exit 1
}

check_destination_anchor() {
    resolve_physical_directory "${destination_anchor}" &&
        [ "${physical_directory}" = "${anchor_directory}" ] &&
        [ "$(directory_identity "${anchor_directory}" 2>/dev/null)" = "${anchor_identity}" ] || destination_changed
}

walk_missing_destination() {
    check_destination_anchor
    destination_directory=${anchor_directory}
    remaining=${destination_path#"$destination_anchor"}
    while [ -n "${remaining}" ]; do
        component=${remaining%%/*}
        case "${remaining}" in */*) remaining=${remaining#*/} ;; *) remaining='' ;; esac
        case "${component}" in
            '' | .) continue ;;
            ..)
                destination_directory=${destination_directory%/*}
                destination_directory=${destination_directory:-/}
                created_identity=''
                continue
                ;;
            *) destination_directory=${destination_directory%/}/${component} ;;
        esac
        created_identity=''
        route_identity=''
        if [ -h "${destination_directory}" ]; then
            # A preceding missing component can be followed by '..', making
            # an already existing alias reachable without creating anything.
            alias_identity=$(stat "${identity_option}" '%d:%i' "${destination_directory}") || destination_changed
            resolve_physical_directory "${destination_directory}" || destination_changed
            destination_directory=${physical_directory}
            target_identity=$(directory_identity "${destination_directory}") || destination_changed
            route_identity=${alias_identity}:${target_identity}
        elif [ -e "${destination_directory}" ] && [ ! -d "${destination_directory}" ]; then
            die could-not-create-the-install-directory
        fi
        if [ "$1" = record ]; then
            printf '%s\n%s\n' "${destination_directory}" "${route_identity}"
        else
            IFS= read -r expected_directory <&3 && IFS= read -r expected_identity <&3 &&
                [ "${expected_directory}" = "${destination_directory}" ] &&
                [ "${expected_identity}" = "${route_identity}" ] || destination_changed
        fi
        if [ "$1" = create ]; then
            if [ ! -d "${destination_directory}" ] && "${exclusive_mkdir}" "${destination_directory}" 2>/dev/null; then
                created_identity=$(directory_identity "${destination_directory}") || destination_changed
            fi
            [ -d "${destination_directory}" ] && [ ! -h "${destination_directory}" ] || destination_changed
        fi
    done
    check_destination_anchor
}

acquire() {
    created_identity=''
    if [ "${destination_present}" = 0 ]; then
        # Reject changes already visible before creating any missing parents.
        walk_missing_destination verify 3<"${tmp}/destination-route"
        walk_missing_destination create 3<"${tmp}/destination-route"
    fi
    install_dir=${destination_directory}
    resolve_physical_directory "${destination_path}" &&
        [ "${physical_directory}" = "${install_dir}" ] || destination_changed
    if [ "${install_dir}" = / ]; then die choose-a-user-install-directory-below; fi
    locked_directory_identity=$(directory_identity "${install_dir}") || destination_changed
    if [ "${created_identity}" != "${locked_directory_identity}" ]; then created_identity=''; fi
    bind_destination
    "${exclusive_mkdir}" "${lock}" 2>/dev/null || {
        warn installation-is-already-locked-or-the "${lock}"
        warn no-retries-are-performed-inspect-any; exit 1
    }
    locked=1
    if [ "${destination_present}" = 0 ]; then check_destination_anchor; fi
    resolve_physical_directory "${destination_path}" &&
        [ "${physical_directory}" = "${install_dir}" ] || destination_changed
    if [ -n "${created_identity}" ]; then remove_created_dir=1; fi
    inspect_state
    [ "${inventory_directory}" = "${install_dir}" ] &&
        [ "${inventory_identity:-}" = "${locked_directory_identity}" ] || destination_changed
    if [ "${destination_present}" = 1 ]; then
        [ "${fingerprint}" = "${preflight}" ] || destination_changed
    else
        [ "${managed}:${unmanaged}:${binary_present}" = '0:0:0' ] || {
            warn installation-appeared-since-preflight "${binary}"
            warn nothing-was-replaced-inspect-and-retry; exit 1
        }
        created_dir=${remove_created_dir:-0}
    fi
}

acquire_path_lock() {
    [ "${modify_path}" = 1 ] || return 0
    path_lock=${HOME}/.cli-installer-path.lock
    "${exclusive_mkdir}" "${path_lock}" 2>/dev/null || {
        warn another-installer-is-editing-path-or "${path_lock}"
        warn no-retries-are-performed-inspect-stale; exit 1
    }
    path_locked=1
}

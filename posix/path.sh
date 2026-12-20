# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

posix_line() {
    quoted=$(shell_quote "${install_dir}")
    dollar='$'
    printf 'case ":%s{PATH}:" in *:%s:*) ;; *) export PATH=%s:"%sPATH" ;; esac %s' "${dollar}" "${quoted}" "${quoted}" "${dollar}" "${marker}"
}
fish_line() {
    quoted=$(fish_quote "${install_dir}")
    dollar='$'
    printf 'if not contains -- %s %sPATH; set -gx PATH %s %sPATH; end %s' "${quoted}" "${dollar}" "${quoted}" "${dollar}" "${marker}"
}
startup_files() {
    require_line_path "${ZDOTDIR:-${HOME}}"
    require_line_path "${XDG_CONFIG_HOME:-${HOME}/.config}"
    case "${login_shell}" in
        */zsh) printf '%s\n' "${ZDOTDIR:-${HOME}}/.zshrc" ;;
        */bash)
            printf '%s\n' "${HOME}/.bashrc"
            for login in "${HOME}/.bash_profile" "${HOME}/.bash_login" "${HOME}/.profile"; do if [ -e "${login}" ]; then
                printf '%s\n' "${login}"; return
            fi; done
            printf '%s\n' "${HOME}/.profile"
            ;;
        */fish) ;;
        *) printf '%s\n' "${HOME}/.profile" ;;
    esac
}
plan_path() {
    path_ready=0
    : >"${stage}/path-actions"
    case "${install_dir}" in *:*)
        note PATH 'A colon cannot be represented in PATH; startup files left unchanged.'
        modify_path=0
        ;;
    *) : ;; esac
    case ":${PATH}:" in *":${install_dir}:"*) path_ready=1 ;; *) : ;; esac
    if [ "${modify_path}" = 0 ]; then return; fi
    if [ "${path_ready}" = 1 ]; then
        step PATH "already includes ${install_dir}"; return
    fi
    startup_files >"${tmp}/startup-files"
    fish=${XDG_CONFIG_HOME:-${HOME}/.config}/fish/conf.d/${command_name}.fish
    if [ "${login_shell}" != "${login_shell%/fish}" ] || [ -d "${fish%/conf.d/*}" ]; then
        printf '%s\n' "${fish}" >>"${tmp}/startup-files"
    fi
    while IFS= read -r file; do
        require_line_path "${file}"
        case "${file}" in /*) ;; *) die 'Startup paths must be absolute; use --no-modify-path.' ;; esac
        path_created=1
        match_status=1
        if [ -e "${file}" ] || [ -h "${file}" ]; then
            [ -f "${file}" ] || die "Startup path is not a regular file: ${file}"
            if [ -r "${file}" ] && [ -w "${file}" ]; then :; else die "Startup file is not readable and writable: ${file}"; fi
            path_created=0
        else
            if [ "${file}" != "${fish}" ] || [ -d "${file%/*}" ]; then
                [ -w "${file%/*}" ] || die "Startup directory is not writable: ${file%/*}"
            fi
        fi
        case "${file}" in "${fish}") line=$(fish_line) ;; *) line=$(posix_line) ;; esac
        if [ "${path_created}" = 0 ]; then
            match_status=0
            grep -Fxq -- "${line}" "${file}" || match_status=$?
            case "${match_status}" in 0 | 1) : ;; *) die "Could not read startup file: ${file}" ;; esac
        fi
        known=0
        record_index=0
        while [ "${record_index}" -lt "${record_count}" ]; do
            previous_file=$(cat "${new_state}/paths/${record_index}.file")
            previous_line=$(cat "${new_state}/paths/${record_index}.line")
            if [ "${previous_line}" = "${line}" ]; then
                if [ "${previous_file}" = "${file}" ]; then
                    known=1
                elif [ -f "${previous_file}" ] && [ -f "${file}" ]; then
                    previous_identity=$(stat -L "${identity_option}" '%d:%i' "${previous_file}")
                    planned_identity=$(stat -L "${identity_option}" '%d:%i' "${file}")
                    if [ "${previous_identity}" = "${planned_identity}" ]; then known=1; fi
                fi
            fi
            record_index=$((record_index + 1))
        done
        if [ "${known}" = 1 ]; then
            if [ "${match_status}" = 0 ]; then
                path_ready=1
            else note PATH "Recorded startup entry was edited or removed; left alone: ${file}"; fi
        elif [ "${match_status}" = 0 ]; then
            path_ready=1
        else
            [ "${record_count}" -lt 100 ] || die 'Too many recorded startup paths; use --no-modify-path.'
            printf '%s\n' "${file}" >"${new_state}/paths/${record_count}.file"
            printf '%s\n' "${line}" >"${new_state}/paths/${record_count}.line"
            printf '%s\n' "${path_created}" >"${new_state}/paths/${record_count}.created"
            if [ "${path_created}" = 0 ]; then
                stat -L "${identity_option}" '%d:%i' "${file}" >"${new_state}/paths/${record_count}.identity"
            else
                : >"${new_state}/paths/${record_count}.identity"
            fi
            printf '%s\n' "${record_count}" >>"${stage}/path-actions"
            record_count=$((record_count + 1))
        fi
    done <"${tmp}/startup-files"
}
rollback_paths() {
    [ -f "${stage}/applied-paths" ] || return 0
    while IFS= read -r record_index; do
        file=$(cat "${new_state}/paths/${record_index}.file")
        path_created=$(cat "${new_state}/paths/${record_index}.created")
        if [ ! -e "${file}" ] && [ ! -h "${file}" ]; then continue; fi
        if [ ! -f "${file}" ] || [ ! -r "${file}" ] || [ ! -w "${file}" ]; then
            rollback_failed=1; continue
        fi
        current_identity=$(stat -L "${identity_option}" '%d:%i' "${file}") || {
            rollback_failed=1; continue
        }
        expected_identity=$(cat "${stage}/path-identity.${record_index}") || {
            rollback_failed=1; continue
        }
        if [ "${current_identity}" != "${expected_identity}" ]; then
            rollback_failed=1; continue
        fi
        before=${stage}/path-before.${record_index}
        added=${stage}/path-added.${record_index}
        before_size=$(wc -c <"${before}" | tr -d ' ')
        added_size=$(wc -c <"${added}" | tr -d ' ')
        end=$((before_size + added_size))
        cat "${file}" >"${stage}/rollback-current.${record_index}" || {
            rollback_failed=1; continue
        }
        cat "${before}" "${added}" >"${stage}/rollback-prefix.${record_index}"
        dd if="${stage}/rollback-current.${record_index}" of="${stage}/rollback-check.${record_index}" bs=1 count="${end}" 2>/dev/null || {
            rollback_failed=1; continue
        }
        # Only this exact byte range can be attributed to our append. Changed
        # prefixes and partial writes require inspection, never whole-file restore.
        if ! cmp -s "${stage}/rollback-prefix.${record_index}" "${stage}/rollback-check.${record_index}"; then
            rollback_failed=1; continue
        fi
        cat "${before}" >"${stage}/rollback-updated.${record_index}"
        dd if="${stage}/rollback-current.${record_index}" bs=1 skip="${end}" conv=notrunc 2>/dev/null >>"${stage}/rollback-updated.${record_index}" || {
            rollback_failed=1; continue
        }
        profile_rewrite "${file}" "${stage}/rollback-current.${record_index}" "${stage}/rollback-updated.${record_index}"
        if [ "${profile_rewrite_status}" != 0 ]; then
            rollback_failed=1; continue
        fi
        # A completed rollback rewrite is the desired final state, not an effect
        # to undo if another profile requires manual recovery.
        : >"${rw_dir}/restored"
        rewrite_owned=0
        if [ "${path_created}" = 1 ] && [ ! -s "${file}" ]; then rm -f "${file}" || rollback_failed=1; fi
    done <"${stage}/applied-paths"
}
append_owned_paths() {
    : >"${stage}/applied-paths"
    path_receipt_changed=0
    while IFS= read -r record_index; do
        file=$(cat "${new_state}/paths/${record_index}.file")
        line=$(cat "${new_state}/paths/${record_index}.line")
        path_created=$(cat "${new_state}/paths/${record_index}.created")
        if [ "${path_created}" = 1 ]; then
            if [ "${file}" = "${fish}" ]; then mkdir -p "${file%/*}" || die "Could not create Fish configuration directory: ${file%/*}"; fi
            # A failed exclusive create never claims a concurrent user's file.
            (
                set -C
                : >"${file}"
            ) || die "Startup file appeared or could not be created: ${file}" 'Installation activation was cancelled; concurrent content was preserved.'
            path_preparation=${file}
        else
            if [ -f "${file}" ] && [ -r "${file}" ] && [ -w "${file}" ]; then :; else
                die "Startup file became nonregular or inaccessible: ${file}"
            fi
            match_status=0
            grep -Fxq -- "${line}" "${file}" || match_status=$?
            case "${match_status}" in
                0) die "Startup entry appeared since planning: ${file}" 'Installation activation was cancelled; concurrent content was preserved.' ;;
                1) : ;;
                *) die "Could not recheck startup file before PATH append: ${file}" 'Installation activation was cancelled; existing content was preserved.' ;;
            esac
        fi
        stat -L "${identity_option}" '%d:%i' "${file}" >"${stage}/path-identity.${record_index}"
        if [ "${path_created}" = 0 ]; then
            cmp -s "${stage}/path-identity.${record_index}" "${new_state}/paths/${record_index}.identity" ||
                die "Startup file was replaced since planning: ${file}"
        else
            cp "${stage}/path-identity.${record_index}" "${new_state}/paths/${record_index}.identity"
            path_receipt_changed=1
        fi
        cat "${file}" >"${stage}/path-before.${record_index}" || die "Could not snapshot startup entry boundary: ${file}"
        last_byte_lines=1
        if [ -s "${file}" ]; then last_byte_lines=$(tail -c 1 "${file}" | wc -l | tr -d ' '); fi
        : >"${stage}/path-added.${record_index}"
        if [ "${last_byte_lines}" = 0 ]; then
            printf '\n' >>"${stage}/path-added.${record_index}"
            # Keep the original bytes identifiable when the separator is ours.
            preimage_digest=$(sha256_of "${stage}/path-before.${record_index}")
            printf '0:%s\n' "${preimage_digest}" >"${new_state}/paths/${record_index}.created"
            path_receipt_changed=1
        fi
        printf '%s\n' "${line}" >>"${stage}/path-added.${record_index}"
        printf '%s\n' "${record_index}" >>"${stage}/applied-paths"
        path_preparation=''
        cmp -s "${file}" "${stage}/path-before.${record_index}" || die "Startup file changed before PATH append: ${file}"
        cat "${stage}/path-added.${record_index}" >>"${file}" || die "Could not update PATH in ${file}; inspect retained transaction evidence."
        path_ready=1
        step PATH "added an owned startup entry in ${file}"
    done <"${stage}/path-actions"
}

remove_owned_paths() {
    : >"${tmp}/path-removals"
    record_index=0
    # Prepare all reads first. An unreadable later startup file must not turn
    # into partial PATH cleanup followed by a falsely successful uninstall.
    while [ "${record_index}" -lt "${record_count}" ]; do
        file=$(cat "${state}/paths/${record_index}.file")
        line=$(cat "${state}/paths/${record_index}.line")
        if [ -e "${file}" ] || [ -h "${file}" ]; then
            if [ -f "${file}" ] && [ -r "${file}" ]; then :; else die "Could not read startup file: ${file}"; fi
            current_identity=$(stat -L "${identity_option}" '%d:%i' "${file}")
            expected_identity=$(cat "${state}/paths/${record_index}.identity")
            if [ "${current_identity}" != "${expected_identity}" ]; then
                note PATH "Startup file identity changed; left alone: ${file}"
                record_index=$((record_index + 1))
                continue
            fi
            cat "${file}" >"${tmp}/path-original.${record_index}" || die "Could not read startup file: ${file}"
            match_status=0
            grep -Fxq -- "${line}" "${tmp}/path-original.${record_index}" || match_status=$?
            case "${match_status}" in
                0)
                    printf '%s\n' "${record_index}" >>"${tmp}/path-removals"
                    ;;
                1) : ;;
                *) die "Could not read startup file: ${file}" ;;
            esac
        fi
        record_index=$((record_index + 1))
    done
    while IFS= read -r record_index; do
        file=$(cat "${state}/paths/${record_index}.file")
        line=$(cat "${state}/paths/${record_index}.line")
        path_created=$(cat "${state}/paths/${record_index}.created")
        # Earlier entries can alias this same physical file. Read current bytes
        # rather than restoring a stale prepared image or reintroducing lines.
        if [ ! -e "${file}" ] && [ ! -h "${file}" ]; then continue; fi
        if [ -f "${file}" ] && [ -r "${file}" ]; then :; else die "Could not read startup file: ${file}"; fi
        current_identity=$(stat -L "${identity_option}" '%d:%i' "${file}")
        [ "${current_identity}" = "$(cat "${state}/paths/${record_index}.identity")" ] || die "Startup file was replaced before removal: ${file}"
        cat "${file}" >"${stage}/path-current.${record_index}" || die "Could not read startup file: ${file}"
        before="${stage}/path-current.${record_index}"
        after="${stage}/path-updated.${record_index}"
        match_status=0
        matches=$(LC_ALL=C grep -anFx -- "${line}" "${before}") || match_status=$?
        case "${match_status}" in 0) : ;; 1) continue ;; *) die "Could not read startup file: ${file}" ;; esac
        case "${matches}" in
            *'
'*)
                note PATH "Multiple identical startup entries were left in ${file}; inspect them before removing any."; continue
                ;;
            *) ;;
        esac
        line_number=${matches%%:*}
        : >"${after}"
        if [ "${line_number}" -gt 1 ]; then
            head -n "$((line_number - 1))" "${before}" >"${after}" || die "Could not prepare startup file: ${file}"
        fi
        tail -n "+$((line_number + 1))" "${before}" >"${stage}/path-suffix" || die "Could not prepare startup file: ${file}"
        case "${path_created}" in
            0:*)
                if [ -s "${after}" ] && [ ! -s "${stage}/path-suffix" ]; then
                    prefix_bytes=$(wc -c <"${after}")
                    head -c "$((prefix_bytes - 1))" "${after}" >"${stage}/path-without-separator" || die "Could not prepare startup file: ${file}"
                    preimage_digest=$(sha256_of "${stage}/path-without-separator")
                    if [ "${preimage_digest}" = "${path_created#0:}" ]; then
                        cat "${stage}/path-without-separator" >"${after}" || die "Could not prepare startup file: ${file}"
                    fi
                fi
                ;;
            0 | 1) ;;
            *) owned_error ;;
        esac
        cat "${stage}/path-suffix" >>"${after}" || die "Could not prepare startup file: ${file}"
        cmp -s "${file}" "${before}" || die "Startup file changed or became unreadable: ${file}"
        step Plan "Remove the owned PATH entry from ${file}."
        profile_rewrite "${file}" "${before}" "${after}"
        [ "${profile_rewrite_status}" = 0 ] || die "Could not remove owned PATH entry: ${file}"
        printf '%s\n' "${path_created}" >"${rw_dir}/created"
        step PATH "removed this installation's exact entry from ${file}"
    done <"${tmp}/path-removals"
}

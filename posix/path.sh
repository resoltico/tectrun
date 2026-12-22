# SPDX-License-Identifier: AGPL-3.0-only
# Portions from PDFConcat, Copyright 2026 Ervins Strauhmanis.

shell_quote() {
    quoted_shell_word=$(printf '%s\n' "$1" | sed "s/'/'\\\\''/g")
    printf "'%s'" "$quoted_shell_word"
}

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
        say a-colon-cannot-be-represented-in
        modify_path=0
        ;;
    *) : ;; esac
    case ":${PATH}:" in *":${install_dir}:"*) path_ready=1 ;; *) : ;; esac
    if [ "${modify_path}" = 0 ]; then return; fi
    if [ "${path_ready}" = 1 ]; then
        say already-includes "${install_dir}"; return
    fi
    startup_files >"${tmp}/startup-files"
    fish=${XDG_CONFIG_HOME:-${HOME}/.config}/fish/conf.d/${command_name}.fish
    if [ "${login_shell}" != "${login_shell%/fish}" ] || [ -d "${fish%/conf.d/*}" ]; then
        printf '%s\n' "${fish}" >>"${tmp}/startup-files"
    fi
    while IFS= read -r file; do
        require_line_path "${file}"
        case "${file}" in /*) ;; *) die startup-paths-must-be-absolute-use ;; esac
        path_created=1
        match_status=1
        if [ -e "${file}" ] || [ -h "${file}" ]; then
            [ -f "${file}" ] || die startup-path-is-not-a-regular "${file}"
            if [ -r "${file}" ] && [ -w "${file}" ]; then :; else die startup-file-is-not-readable-and "${file}"; fi
            path_created=0
        else
            if [ "${file}" != "${fish}" ] || [ -d "${file%/*}" ]; then
                [ -w "${file%/*}" ] || die startup-directory-is-not-writable "${file%/*}"
            fi
        fi
        case "${file}" in "${fish}") line=$(fish_line) ;; *) line=$(posix_line) ;; esac
        if [ "${path_created}" = 0 ]; then
            match_status=0
            grep -Fxq -- "${line}" "${file}" || match_status=$?
            case "${match_status}" in 0 | 1) : ;; *) die could-not-read-startup-file "${file}" ;; esac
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
            else say recorded-startup-entry-was-edited-or "${file}"; fi
        elif [ "${match_status}" = 0 ]; then
            path_ready=1
        else
            [ "${record_count}" -lt 100 ] || die too-many-recorded-startup-paths-use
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
        profile_rewrite "${file}" "${stage}/rollback-current.${record_index}" "${stage}/rollback-updated.${record_index}" "${expected_identity}"
        if [ "${profile_rewrite_status}" != 0 ]; then
            rollback_failed=1; continue
        fi
        # A completed rollback rewrite is the desired final state, not an effect
        # to undo if another profile requires manual recovery.
        : >"${rw_dir}/restored"
        rewrite_owned=0
        if [ "${path_created}" = 1 ] && [ ! -s "${rw_dir}/postimage" ]; then
            warn startup-file-preserved-after-removal "${file}"
        fi
    done <"${stage}/applied-paths"
}
append_owned_paths() {
    : >"${stage}/applied-paths"
    path_receipt_changed=0
    startup_appended=0
    while IFS= read -r record_index; do
        file=$(cat "${new_state}/paths/${record_index}.file")
        line=$(cat "${new_state}/paths/${record_index}.line")
        path_created=$(cat "${new_state}/paths/${record_index}.created")
        if [ "${path_created}" = 1 ]; then
            if [ "${file}" = "${fish}" ]; then mkdir -p "${file%/*}" || die could-not-create-fish-configuration-directory "${file%/*}"; fi
            # A failed exclusive create never claims a concurrent user's file.
            (
                set -C
                : >"${file}"
            ) || {
                warn startup-file-appeared-or-could-not "${file}"
                warn installation-activation-was-cancelled-concurrent-content; exit 1
            }
            path_preparation=${file}
        else
            if [ -f "${file}" ] && [ -r "${file}" ] && [ -w "${file}" ]; then :; else
                die startup-file-became-nonregular-or-inaccessible "${file}"
            fi
            match_status=0
            grep -Fxq -- "${line}" "${file}" || match_status=$?
            case "${match_status}" in
                0) {
                    warn startup-entry-appeared-since-planning "${file}"
                    warn installation-activation-was-cancelled-concurrent-content; exit 1
                } ;;
                1) : ;;
                *) {
                    warn could-not-recheck-startup-file-before "${file}"
                    warn installation-activation-was-cancelled-existing-content; exit 1
                } ;;
            esac
        fi
        stat -L "${identity_option}" '%d:%i' "${file}" >"${stage}/path-identity.${record_index}"
        if [ "${path_created}" = 0 ]; then
            cmp -s "${stage}/path-identity.${record_index}" "${new_state}/paths/${record_index}.identity" ||
                die startup-file-was-replaced-since-planning "${file}"
        else
            cp "${stage}/path-identity.${record_index}" "${new_state}/paths/${record_index}.identity"
            path_receipt_changed=1
        fi
        cat "${file}" >"${stage}/path-before.${record_index}" || die could-not-snapshot-startup-entry-boundary "${file}"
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
        cmp -s "${file}" "${stage}/path-before.${record_index}" || die startup-file-changed-before-path-append "${file}"
        cat "${stage}/path-added.${record_index}" >>"${file}" || die could-not-update-path-in-inspect "${file}"
        path_ready=1
        startup_appended=1
        say added-an-owned-startup-entry-in "${file}"
    done <"${stage}/path-actions"
}

report_retained_startup_paths() {
    if [ "${record_count}" = 0 ]; then
        say no-recorded-path-edit
        return
    fi
    record_index=0
    while [ "${record_index}" -lt "${record_count}" ]; do
        file=$(cat "$1/paths/${record_index}.file")
        if is_single_line_path "${file}"; then
            say recorded-startup-path "$(command_quote "${file}")" "${marker}"
        fi
        record_index=$((record_index + 1))
    done
    path_left_for_review=1
}

report_startup_removals() {
    record_index=0
    while [ "${record_index}" -lt "${record_count}" ]; do
        file=$(cat "${stage}/previous-state/paths/${record_index}.file")
        disposition=$(cat "${stage}/path-disposition.${record_index}")
        case "${disposition}" in
            removed) say removed-this-installation-s-exact-entry "${file}" ;;
            removed-created)
                say removed-this-installation-s-exact-entry "${file}"
                say startup-file-preserved-after-removal "${file}"
                ;;
            replaced | unmatched | duplicate)
                path_left_for_review=1
                case "${disposition}" in
                    replaced) say startup-file-identity-changed-left-alone "${file}" ;;
                    unmatched) say startup-entry-no-longer-matches "${file}" "${install_dir}" "${marker}" ;;
                    duplicate) say multiple-identical-startup-entries-were-left "${file}" ;;
                esac
                say recorded-startup-path "$(command_quote "${file}")" "${marker}"
                ;;
            absent | already-removed) : ;;
        esac
        record_index=$((record_index + 1))
    done
}

remove_owned_paths() {
    mkdir "${stage}/removed-paths"
    record_index=0
    # Preflight reads before changing any files. Recheck under the transaction
    # lock and use fresh bytes when two records name the same file.
    while [ "${record_index}" -lt "${record_count}" ]; do
        file=$(cat "${state}/paths/${record_index}.file")
        line=$(cat "${state}/paths/${record_index}.line")
        disposition=absent
        if [ -e "${file}" ] || [ -h "${file}" ]; then
            if [ -f "${file}" ] && [ -r "${file}" ]; then :; else die could-not-read-startup-file "${file}"; fi
            current_identity=$(stat -L "${identity_option}" '%d:%i' "${file}")
            expected_identity=$(cat "${state}/paths/${record_index}.identity")
            if [ "${current_identity}" != "${expected_identity}" ]; then
                disposition=replaced
            else
                match_status=0
                count=$(LC_ALL=C grep -acFx -- "${line}" "${file}") || match_status=$?
                case "${match_status}:${count}" in
                    0:1) disposition=eligible ;;
                    0:*) disposition=duplicate ;;
                    1:0) disposition=unmatched ;;
                    *) die could-not-read-startup-file "${file}" ;;
                esac
            fi
        fi
        printf '%s\n' "${disposition}" >"${stage}/path-disposition.${record_index}"
        record_index=$((record_index + 1))
    done
    record_index=0
    while [ "${record_index}" -lt "${record_count}" ]; do
        remove_owned_path "${record_index}"
        record_index=$((record_index + 1))
    done
}

remove_owned_path() {
    disposition_file=${stage}/path-disposition.$1
    file=$(cat "${state}/paths/$1.file")
    if [ ! -e "${file}" ] && [ ! -h "${file}" ]; then
        printf 'absent\n' >"${disposition_file}"; return
    fi
    if [ -f "${file}" ] && [ -r "${file}" ]; then :; else die could-not-read-startup-file "${file}"; fi
    current_identity=$(stat -L "${identity_option}" '%d:%i' "${file}")
    if [ "${current_identity}" != "$(cat "${state}/paths/$1.identity")" ]; then
        printf 'replaced\n' >"${disposition_file}"; return
    fi
    line=$(cat "${state}/paths/$1.line")
    before="${stage}/path-current.$1"
    after="${stage}/path-updated.$1"
    cat "${file}" >"${before}" || die could-not-read-startup-file "${file}"
    line_key=$(sha256_of "${state}/paths/$1.line")
    removed="${stage}/removed-paths/${current_identity}.${line_key}"
    match_status=0
    matches=$(LC_ALL=C grep -anFx -- "${line}" "${before}") || match_status=$?
    case "${match_status}" in
        0) : ;;
        1)
            if [ -f "${removed}" ]; then printf 'already-removed\n'; else printf 'unmatched\n'; fi >"${disposition_file}"
            return
            ;;
        *) die could-not-read-startup-file "${file}" ;;
    esac
    case "${matches}" in
        *'
'*)
            printf 'duplicate\n' >"${disposition_file}"; return
            ;;
        *) : ;;
    esac
    if [ "$(cat "${disposition_file}")" != eligible ]; then
        printf 'unmatched\n' >"${disposition_file}"; return
    fi
    path_created=$(cat "${state}/paths/$1.created")
    line_number=${matches%%:*}
    : >"${after}"
    if [ "${line_number}" -gt 1 ]; then
        head -n "$((line_number - 1))" "${before}" >"${after}" || die could-not-prepare-startup-file "${file}"
    fi
    tail -n "+$((line_number + 1))" "${before}" >"${stage}/path-suffix" || die could-not-prepare-startup-file "${file}"
    case "${path_created}" in
        0:*)
            if [ -s "${after}" ] && [ ! -s "${stage}/path-suffix" ]; then
                prefix_bytes=$(wc -c <"${after}")
                head -c "$((prefix_bytes - 1))" "${after}" >"${stage}/path-without-separator" || die could-not-prepare-startup-file "${file}"
                preimage_digest=$(sha256_of "${stage}/path-without-separator")
                if [ "${preimage_digest}" = "${path_created#0:}" ]; then
                    cat "${stage}/path-without-separator" >"${after}" || die could-not-prepare-startup-file "${file}"
                fi
            fi
            ;;
        0 | 1) ;;
        *) owned_error ;;
    esac
    cat "${stage}/path-suffix" >>"${after}" || die could-not-prepare-startup-file "${file}"
    cmp -s "${file}" "${before}" || die startup-file-changed-or-became-unreadable "${file}"
    say remove-the-owned-path-entry-from "${file}"
    profile_rewrite "${file}" "${before}" "${after}" "${current_identity}"
    [ "${profile_rewrite_status}" = 0 ] || die could-not-remove-owned-path-entry "${file}"
    : >"${removed}"
    # A user can replace or edit the file between a pathname check and unlink.
    # This transaction never has exclusive ownership of the startup pathname.
    if [ "${path_created}" = 1 ] && [ ! -s "${after}" ]; then
        printf 'removed-created\n'
    else printf 'removed\n'; fi >"${disposition_file}"
}

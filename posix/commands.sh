# SPDX-License-Identifier: AGPL-3.0-only

# Names here come only from this script and its literal settings, never user data.
setting() { eval "printf '%s' \"\${${env_prefix}_$1-}\""; }
reject_ambient_uninstall() {
    ambient_uninstall=$(
        setting UNINSTALL
        printf .
    )
    [ "$ambient_uninstall" != 1. ] || die use-explicit-uninstall "${env_prefix}_UNINSTALL=1" --uninstall
}
default_install_directory() { printf '%s' "${XDG_BIN_HOME:-${HOME}/.local/bin}"; }
shell_quote() {
    printf "'"
    printf '%s' "$1" | sed "s/'/'\\\\''/g"
    printf "'"
}

require_line_path() { case "$1" in *'
'* | *"$(printf '\r')"*) die paths-containing-newline-or-carriage-return ;; *) : ;; esac; }

# Print a re-runnable invocation as its own line. No presentation controls are added.
print_install_command() {
    printf 'sh %s' "$(shell_quote "$1")"
    if [ -n "$2" ]; then printf ' --install-dir %s' "$(shell_quote "$2")"; fi
    if [ -n "$3" ]; then printf ' --version %s' "$(shell_quote "$3")"; fi
    if [ "$4" = 0 ]; then printf ' --no-modify-path'; fi
    if [ "$5" = 1 ]; then printf ' --public'; fi
    if [ "$6" = 1 ]; then printf ' --replace-unmanaged'; fi
    printf '\n'
}

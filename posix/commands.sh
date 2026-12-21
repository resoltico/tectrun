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
command_quote() {
    # Escape quotes and backslashes outside quoted runs so sh and Fish
    # interpret the same bytes, regardless of the user's login shell.
    quoted_command_word=$(printf '%s\n' "$1" | LC_ALL=C sed "s/['\\\\]/'\\\\&'/g")
    printf "'%s'" "$quoted_command_word"
}

is_single_line_path() { case "$1" in *'
'* | *"$(printf '\r')"*) return 1 ;; *) return 0 ;; esac; }
require_line_path() { is_single_line_path "$1" || die paths-containing-newline-or-carriage-return; }

read_physical_directory() {
    # Keep trailing line breaks until the caller can validate the path.
    physical_directory=$(cd -P "$1" 2>/dev/null && printf '%s.' "${PWD}") || return 1
    physical_directory=${physical_directory%.}
}

# Print a re-runnable invocation as its own line. No presentation controls are added.
print_install_command() {
    printf 'sh %s' "$(command_quote "$1")"
    if [ -n "$2" ]; then printf ' --install-dir %s' "$(command_quote "$2")"; fi
    if [ -n "$3" ]; then printf ' --version %s' "$(command_quote "$3")"; fi
    if [ "$4" = 0 ]; then printf ' --no-modify-path'; fi
    if [ "$5" = 1 ]; then printf ' --public'; fi
    if [ "$6" = 1 ]; then printf ' --replace-unmanaged'; fi
    printf '\n'
}

#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Tectrun POSIX Quick Install

# A saved file replaces its launcher, so the PID invoked by the caller owns
# the child and its traps. Pasting executes the same body in a separate shell.
if (
    case $- in *i*) exit 1 ;; esac
    [ -f "$0" ] && [ -r "$0" ] &&
        { IFS= read -r first && IFS= read -r second && IFS= read -r third &&
            [ "$first" = '#!/bin/sh' ] && [ "$second" = '# SPDX-License-Identifier: AGPL-3.0-only' ] &&
            [ "$third" = '# Tectrun POSIX Quick Install' ]; } <"$0"
); then
    exec /bin/sh -s
else
    /bin/sh -s
fi

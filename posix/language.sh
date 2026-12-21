# SPDX-License-Identifier: AGPL-3.0-only

resolve_language_candidate() (
    export LC_ALL=C
    # Ignore well-formed POSIX modifiers after checking the base language.
    [ -n "$1" ] && [ "${#1}" -le 96 ] || return 1
    candidate=${1%%@*}
    if [ "$candidate" != "$1" ]; then
        case "${1#*@}" in '' | *[!A-Za-z0-9_-]*) return 1 ;; esac
    fi
    base=${candidate%%.*}
    if [ "$base" != "$candidate" ]; then
        case "${candidate#*.}" in '' | *[!A-Za-z0-9_-]*) return 1 ;; esac
    fi
    case "$base" in '' | *[!A-Za-z0-9_-]* | [-_]* | *[-_]) return 1 ;; esac
    # Fold ASCII without needing an external command, including for --help.
    folded=''
    while [ -n "$base" ]; do
        token=${base%"${base#?}"}
        base=${base#?}
        case "$token" in
            A) token=a ;;
            B) token=b ;;
            C) token=c ;;
            D) token=d ;;
            E) token=e ;;
            F) token=f ;;
            G) token=g ;;
            H) token=h ;;
            I) token=i ;;
            J) token=j ;;
            K) token=k ;;
            L) token=l ;;
            M) token=m ;;
            N) token=n ;;
            O) token=o ;;
            P) token=p ;;
            Q) token=q ;;
            R) token=r ;;
            S) token=s ;;
            T) token=t ;;
            U) token=u ;;
            V) token=v ;;
            W) token=w ;;
            X) token=x ;;
            Y) token=y ;;
            Z) token=z ;;
        esac
        folded=$folded$token
    done
    primary=${folded%%[-_]*}
    case "$primary" in
        c)
            [ "$folded" = c ] && find_language_tag c; return
            ;;
        ? | *[!a-z]*) return 1 ;;
    esac
    [ "${#primary}" -le 8 ] || return 1
    normalized=$primary
    rest=${folded#"$primary"}
    extlangs=0
    if [ "${#primary}" -le 3 ]; then extlangs=3; fi
    script='' region='' variants='' extensions='' needs_value=0 private=0
    while [ -n "$rest" ]; do
        rest=${rest#?}
        token=${rest%%[-_]*}
        rest=${rest#"$token"}
        [ -n "$token" ] && [ "${#token}" -le 8 ] || return 1
        if [ "$private" = 1 ]; then continue; fi
        case "$token" in
            ?)
                [ "$needs_value" = 0 ] && [ -n "$rest" ] || return 1
                case "$extensions" in *-"$token"-*) return 1 ;; esac
                extensions=$extensions-$token-
                needs_value=1
                if [ "$token" = x ]; then private=1; fi
                continue
                ;;
        esac
        if [ -n "$extensions" ]; then
            needs_value=0
            continue
        fi
        normalized=$normalized-$token
        case "$token" in
            [a-z][a-z][a-z])
                [ "$extlangs" -gt 0 ] || return 1
                extlangs=$((extlangs - 1))
                continue
                ;;
            [a-z][a-z][a-z][a-z])
                [ -z "$script$region$variants" ] || return 1
                script=$token
                ;;
            [a-z][a-z] | [0-9][0-9][0-9])
                [ -z "$region$variants" ] || return 1
                region=$token
                ;;
            [0-9]??? | ?????*)
                case "$variants" in *-"$token"-*) return 1 ;; esac
                variants=$variants-$token-
                ;;
            *) return 1 ;;
        esac
        extlangs=0
    done
    case "$primary:$script" in
        zh:hans) normalized=zh-Hans ;;
        zh:hant) normalized=zh-Hant ;;
        zh:?*) return 1 ;;
    esac
    while :; do
        if find_language_tag "$normalized"; then return 0; fi
        case "$normalized" in *-*) normalized=${normalized%-*} ;; *) return 1 ;; esac
    done
)

choose_preferred_language() {
    [ "${#1}" -le 16384 ] || return 1
    # Inspect the canonical root from plutil. Numeric dictionary keys are also
    # accepted by -extract, so a successful index lookup cannot prove the type.
    preference_xml=$(printf '%s' "$1" | /usr/bin/plutil -convert xml1 -o - - 2>/dev/null) || return 1
    case "${preference_xml#*'<plist version="1.0">'}" in
        '
<array>'* | '
<array/>'*) ;;
        *) return 1 ;;
    esac
    index=0
    while [ "$index" -lt 32 ]; do
        if preferred=$(printf '%s' "$preference_xml" | /usr/bin/plutil -extract "$index" raw -expect string -o - - 2>/dev/null); then
            if resolve_language_candidate "$preferred"; then return 0; fi
        else
            # A non-string entry is malformed. A missing entry ends the list.
            printf '%s' "$preference_xml" | /usr/bin/plutil -extract "$index" xml1 -o - - >/dev/null 2>&1 || break
        fi
        index=$((index + 1))
    done
    printf en
}

select_installer_language() (
    if [ -n "${TECTRUN_LANG:-}" ]; then
        resolve_language_candidate "$TECTRUN_LANG" || printf en
        exit
    fi
    category=${LC_ALL:-${LC_MESSAGES:-}}
    kernel=$(uname -s 2>/dev/null) || kernel=''
    case "$kernel" in
        Darwin)
            if [ -n "$category" ] && resolve_language_candidate "$category"; then exit; fi
            if preferences=$(/usr/bin/defaults read -g AppleLanguages 2>/dev/null) &&
                choose_preferred_language "$preferences"; then exit; fi
            base=${LANG:-}
            ;;
        *) base=${category:-${LANG:-}} ;;
    esac
    base_name=${base%%@*}
    case "$kernel:${base_name%%.*}" in
        Linux:[Cc] | Linux:[Pp][Oo][Ss][Ii][Xx])
            printf en; exit
            ;;
        Linux:?*)
            list=${LANGUAGE:-}
            if [ "${#list}" -le 4096 ]; then
                count=0
                while [ -n "$list" ] && [ "$count" -lt 32 ]; do
                    count=$((count + 1))
                    if resolve_language_candidate "${list%%:*}"; then exit; fi
                    case "$list" in *:*) list=${list#*:} ;; *) break ;; esac
                done
            fi
            ;;
    esac
    resolve_language_candidate "$base" || printf en
)

installer_language=$(select_installer_language)
installer_message_failed=0

invalid_message_call() {
    installer_message_failed=1
    printf "Tectrun: invalid message call '%s' (%s words including the ID).\n" "${1-}" "$#" >&2 || :
}
say() { message "$@" && printf '\n'; }
warn() { say "$@" >&2 || :; }

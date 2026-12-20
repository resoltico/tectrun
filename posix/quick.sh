# SPDX-License-Identifier: AGPL-3.0-only

# Subshell makes the complete file pasteable without changing the caller's shell.
set -eu
umask 077
die() {
    printf 'Quick Install: %s\n' "$1" >&2; exit 1
}
# The variable name is generated from the validated environment prefix.
eval "mirror=\${${env_prefix}_DOWNLOAD_BASE-}"
[ -z "${mirror}" ] || die 'Public install refuses an ambient DOWNLOAD_BASE.'
require_installer_commands install https
work=$(mktemp -d "${TMPDIR:-/tmp}/tectrun-quick.XXXXXXXX") || die 'Could not create a temporary directory.'
trap 'rm -rf "${work}"' 0
trap 'exit 130' INT
trap 'exit 143' TERM HUP

# Store curl's output directly so trailing control characters are visible.
public_download --output /dev/null --write-out '%{url_effective}' "${repo_url}/releases/latest" >"${work}/selected" ||
    die 'Could not select the latest stable release.'
endpoint=$(
    cat "${work}/selected"
    printf .
)
endpoint=${endpoint%.}
case "${endpoint}" in
    "${repo_url}"/releases/tag/v*) tag=${endpoint#"${repo_url}/releases/tag/"} ;;
    *) die 'Unexpected latest-release destination.' ;;
esac
stable_version "${tag#v}" || die 'Latest release has no stable vX.Y.Z tag.'
base=${repo_url}/releases/download/${tag}
public_download --output "${work}/install.sh" "${base}/install.sh" || die "Could not download install.sh for ${tag}."
public_download --output "${work}/checksums" "${base}/${installer_manifest}" || die "Could not download installer checksums for ${tag}."
verify_download install.sh "${work}/checksums" "${work}/install.sh"
/bin/sh "${work}/install.sh" --public --version "${tag}"

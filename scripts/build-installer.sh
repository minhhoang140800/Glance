#!/usr/bin/env bash
# Prepare the GNU toolchain and Inno Setup first (locally, source scripts/env.sh).
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

version=$(awk '
  /^\[workspace\.package\][[:space:]]*$/ { workspace_package = 1; next }
  /^\[/ { workspace_package = 0 }
  workspace_package && /^[[:space:]]*version[[:space:]]*=/ {
    split($0, fields, "\"")
    print fields[2]
    exit
  }
' Cargo.toml)
if [[ ! $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    echo 'Expected a stable MAJOR.MINOR.PATCH version in [workspace.package].' >&2
    exit 1
fi

case "${1-}" in
    --version)
        printf '%s\n' "$version"
        exit
        ;;
    --package-only)
        # Package an existing target/release/glance.exe.
        ;;
    '')
        CARGO_TARGET_DIR=target cargo build --locked --release -p glance
        ;;
    *)
        echo 'Usage: bash scripts/build-installer.sh [--version | --package-only]' >&2
        exit 2
        ;;
esac

if [[ ! -f target/release/glance.exe ]]; then
    echo 'Expected target/release/glance.exe before packaging.' >&2
    exit 1
fi
iscc=${ISCC:-ISCC.exe}
if ! command -v "$iscc" >/dev/null; then
    echo 'ISCC.exe was not found. Add Inno Setup 6 to PATH or set ISCC.' >&2
    exit 1
fi
mkdir -p dist
exe=target/release/glance.exe
pack=dist/glance.exe.lzms
"$exe" --base-id installer/redist installer/glance.iss target/base.id
base_id=$(<target/base.id)
if [[ ! $base_id =~ ^[0-9a-f]{64}$ ]]; then
    echo 'Invalid base id.' >&2
    exit 1
fi
"$exe" --pack "$exe" "$pack"
pack_sha=$(sha256sum "$pack")
exe_sha=$(sha256sum "$exe")
exe_size=$(wc -c < "$exe")
printf '{"version":"%s","base":"%s","pack":"glance.exe.lzms","pack_sha256":"%s","exe_sha256":"%s","exe_size":%s}\n' \
    "$version" "$base_id" "${pack_sha%% *}" "${exe_sha%% *}" "$exe_size" > dist/Glance-Update.json
MSYS2_ARG_CONV_EXCL=/D "$iscc" "/DAppVersion=$version" "/DBaseId=$base_id" 'installer\glance.iss'
(
    cd dist
    name="Glance-Setup.exe"
    digest=$(sha256sum "$name")
    printf '%s\n' "$digest" > "$name.sha256"
    printf '%s\n' "$digest"
)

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
        # Package an existing target/release/glance.exe, including a smoke-test stub.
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
MSYS2_ARG_CONV_EXCL=/D "$iscc" "/DAppVersion=$version" 'installer\glance.iss'
(
    cd dist
    name="Glance-Setup.exe"
    digest=$(sha256sum "$name")
    printf '%s\n' "$digest" > "$name.sha256"
    printf '%s\n' "$digest"
)

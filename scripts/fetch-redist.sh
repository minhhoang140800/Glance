#!/usr/bin/env bash
# Downloads the PawnIO redistributables into installer/redist/pawnio and checks the upstream SHA-256.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
dir=installer/redist/pawnio
tmp=installer/redist/.download
mkdir -p "$dir" "$tmp"
fetch() { # url sha256 file
    curl -fsSL --retry 3 -o "$tmp/$3" "$1"
    echo "$2  $tmp/$3" | sha256sum -c - >/dev/null || { echo "SHA-256 mismatch for $1" >&2; exit 1; }
}
fetch https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe \
      1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032 PawnIO_setup.exe
fetch https://github.com/namazso/PawnIO.Modules/releases/download/0.2.11/release_0_2_11.zip \
      43608cb89bc84247fef1368a139013f7d043e17db6d6c8dfc9b46bf0905a81f4 modules.zip
cp "$tmp/PawnIO_setup.exe" "$dir/"
unzip -o -q "$tmp/modules.zip" IntelMSR.bin AMDFamily17.bin COPYING -d "$dir"
cp "$dir/COPYING" "$dir/PawnIO.Modules-COPYING.txt"
echo "PawnIO redistributables ready in $dir"

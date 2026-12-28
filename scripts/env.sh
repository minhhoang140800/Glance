# source scripts/env.sh  - puts Rust GNU, WinLibs gcc and Inno Setup on PATH (Git Bash)
# gcc breaks when its own install path contains spaces, so WinLibs is reached through a junction:
#   mklink /J D:\GlanceTools\mingw64 "<WinLibs>\mingw64"
WINLIBS="${GLANCE_MINGW:-/d/GlanceTools/mingw64/bin}"
RUSTBIN="${GLANCE_RUST:-$(ls -d "/c/Program Files/Rust stable GNU "*/bin 2>/dev/null | sort -V | tail -1)}"
INNO="$LOCALAPPDATA/Programs/Inno Setup 6"
export PATH="$WINLIBS:$RUSTBIN:$INNO:$PATH"
export CC=x86_64-w64-mingw32-gcc
export CXX=x86_64-w64-mingw32-g++
export AR=ar
# Static CRT + libstdc++ (one self-contained exe). nomanifest.specs drops gcc's default-manifest.o, whose
# path breaks under folders with spaces; Glance embeds its own manifest. RUSTFLAGS cannot hold paths with
# spaces, so the specs file is copied next to the toolchain junction.
GLANCE_TOOLS="${GLANCE_TOOLS:-D:/GlanceTools}"
cp -u "$(dirname "${BASH_SOURCE[0]}")/nomanifest.specs" "$GLANCE_TOOLS/nomanifest.specs"
export RUSTFLAGS="-C link-self-contained=no -C link-arg=-static -C target-feature=+crt-static -C link-arg=-specs=$GLANCE_TOOLS/nomanifest.specs"
export ISCC="$INNO/ISCC.exe"

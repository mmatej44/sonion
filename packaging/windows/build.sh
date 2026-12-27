#!/usr/bin/env bash
# Builds the setup for Windows on Linux. In target/windows it leaves
#
#   sonion-Setup.exe   the setup
#   libmpv-sources.tar     the sources of the video library, which belong next to it wherever it is
#                          offered, because the LGPL asks for that
#
# On Ubuntu 24.04 it takes Rust 1.97 with the target x86_64-pc-windows-gnu, the packages
# gcc-mingw-w64-x86-64 and nsis, and those that libmpv.sh asks for.

set -euo pipefail
cd "$(dirname "$0")/../.."

target=x86_64-pc-windows-gnu
out=$PWD/target/windows

# With the name of the interpreter, because Git on Windows does not keep which files are programs.
bash packaging/windows/libmpv.sh "$out/libmpv"
# The compilers note where the sources were. Without this, the folders of this computer and the name
# of its user would be in the program.
export RUSTFLAGS="--remap-path-prefix=$HOME=. --remap-path-prefix=$PWD=."
export CFLAGS_x86_64_pc_windows_gnu="-ffile-prefix-map=$HOME=."
cargo build --release --locked --target "$target"

# Windows loads every program at another address and corrects the addresses in it. Since version 1.101
# Rust needs the linker of Binutils 2.44 for that. Older ones have 32-bit numbers corrected that are
# no addresses, and then the program crashes as soon as it starts. Wine never moves it, so it runs there.
program=target/$target/release/sonion.exe
wrong=$(x86_64-w64-mingw32-objdump -p "$program" | grep -c HIGHLOW || true)
if [ "$wrong" != 0 ]; then
    echo "This program would crash on Windows: $(rustc --version) needs GNU Binutils 2.44 or newer." >&2
    echo "Here is $(x86_64-w64-mingw32-ld --version | head -n 1). Rust 1.97 gets along with it." >&2
    exit 1
fi

# The programs that get installed must not tell on whose computer they were built.
for file in "$program" "$out/libmpv/libmpv-2.dll"; do
    if tr -d '\0' <"$file" | grep -caF -e "$HOME/" -e "$PWD/" >/dev/null; then
        echo "$file names folders of this computer" >&2
        exit 1
    fi
done

files=$out/files
rm -rf "$files"
mkdir -p "$files/licenses"
cp "$program" "$out/libmpv/libmpv-2.dll" "$files"
cp "$out/libmpv/licenses.txt" "$files/licenses/libmpv.txt"
cp packaging/windows/libmpv.sh packaging/windows/libmpv.sources "$files/licenses"
python3 packaging/licenses.py "$target" >"$files/licenses/sonion.txt"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
makensis -V2 -WX "-DVERSION=$version" "-DFILES=$files" "-DOUT=$out/sonion-Setup.exe" \
    packaging/windows/setup.nsi
tar -cf "$out/libmpv-sources.tar" --transform 's,^,libmpv-sources/,' \
    -C "$PWD/packaging/windows" libmpv.sh libmpv.sources -C "$out" libmpv/sources
(cd "$out" && sha256sum sonion-Setup.exe libmpv-sources.tar)

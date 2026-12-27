#!/usr/bin/env bash
# Builds libmpv for 64-bit Windows, on Linux: one file that needs nothing but Windows itself.
#
#   packaging/windows/libmpv.sh <folder>
#
# leaves in <folder>:
#   libmpv-2.dll   what sonion plays videos with
#   sources/       the archives it was built from, listed in libmpv.sources
#   licenses.txt   the terms of everything inside
#
# Nothing in it is under the GPL. That makes it an LGPL library, which may go along with a program
# under any terms. It only plays: mpv's own controls and scripts and all encoders are left out.
#
# On Ubuntu 24.04 it takes these packages: cmake g++-mingw-w64-x86-64-posix make meson nasm
# ninja-build pkg-config python3-jinja2 xz-utils

set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1/sources"
folder=$(cd "$1" && pwd)
sources=$folder/sources
build=$folder/build
prefix=$folder/prefix
jobs=$(nproc)

# What was built stays, unless the recipes or the archives have changed since.
key=$(cat "$here/libmpv.sh" "$here/libmpv.sources" | sha256sum)
[[ $(cat "$folder/key" 2>/dev/null) == "$key" ]] && exit
if [[ $(cat "$build/key" 2>/dev/null) != "$key" ]]; then
    rm -rf "${build:?}" "${prefix:?}" "$folder/key"
    mkdir -p "$build" "$prefix/lib/pkgconfig"
    echo "$key" >"$build/key"
fi

host=x86_64-w64-mingw32
export CC=$host-gcc-posix CXX=$host-g++-posix AR=$host-ar RANLIB=$host-ranlib
export CFLAGS="-O2 -pipe -fstack-protector-strong -ffunction-sections -fdata-sections"
# Where a part checks itself, it names its files. The folders of this computer are nobody's business.
CFLAGS+=" -ffile-prefix-map=$folder=."
export CXXFLAGS=$CFLAGS
# Only what was built here, never a library of this computer.
export PKG_CONFIG_LIBDIR=$prefix/lib/pkgconfig
# libass asks git for its version, and would get the one of the repository around it.
export GIT_CEILING_DIRECTORIES=$build

fetch() {
    local sum archive address file
    while read -r sum archive address; do
        [[ $sum == "#"* ]] && continue
        [[ $address == fedora:* ]] &&
            address=https://src.fedoraproject.org/repo/pkgs/rpms/${address#*:}/$archive/sha512/$sum
        file=$sources/$archive
        if ! sha512sum --check --status <<<"$sum  $file" 2>/dev/null; then
            curl --fail --location --silent --show-error --retry 3 -o "$file" "$address/$archive"
            sha512sum --check --quiet <<<"$sum  $file"
        fi
    done <"$here/libmpv.sources"
}

# Runs a recipe in the fresh sources of its part, unless that has worked before.
part() {
    local name=$1 archive
    [[ -e $build/$name.done ]] && return
    echo "==> $name"
    archive=$(cd "$sources" && ls "$name"-*.tar.*)
    rm -rf "${build:?}/$name"
    mkdir "$build/$name"
    tar -xf "$sources/$archive" -C "$build/$name" --strip-components=1
    (cd "$build/$name" && "make_${name//-/_}")
    touch "$build/$name.done"
}

with_meson() {
    meson setup output --cross-file "$build/cross.ini" --prefix "$prefix" --libdir lib \
        --buildtype release -Doptimization=2 --default-library static \
        --auto-features disabled --wrap-mode nodownload "$@"
    ninja -C output install
}

make_zlib() {
    CHOST=$host ./configure --static --prefix="$prefix"
    make -j"$jobs" install
}

make_libiconv() {
    ./configure --host "$host" --prefix "$prefix" --disable-shared --enable-static --disable-nls
    make lib/localcharset.h
    make -C lib -j"$jobs" install
    install -Dm644 -t "$prefix/include" include/iconv.h
}

make_uchardet() {
    cmake -S . -B output -G Ninja -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=x86_64 \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DBUILD_SHARED_LIBS=OFF -DBUILD_BINARY=OFF
    ninja -C output install
}

make_libxml2() {
    with_meson -Dminimum=true
}

make_dav1d() {
    with_meson -Denable_tools=false -Denable_tests=false
}

make_nv_codec_headers() {
    make PREFIX="$prefix" install
}

make_ffmpeg() {
    # mpv does without any of the hundreds of filters. These few may come in handy.
    local filters=aformat,anull,aresample,atempo,dynaudnorm,loudnorm,pan,volume
    filters+=,bwdif,crop,format,hflip,null,rotate,scale,transpose,vflip,yadif
    ./configure --prefix="$prefix" --enable-static --disable-shared \
        --enable-cross-compile --target-os=mingw32 --arch=x86_64 --cross-prefix="$host-" \
        --cc="$CC" --cxx="$CXX" --pkg-config=pkg-config --pkg-config-flags=--static \
        --extra-cflags="-I$prefix/include -DLIBXML_STATIC $CFLAGS" \
        --extra-ldflags="-L$prefix/lib -static" \
        --disable-programs --disable-doc --disable-debug --disable-avdevice \
        --disable-encoders --disable-muxers --enable-muxer=spdif \
        --disable-filters --enable-filter="$filters" \
        --disable-autodetect --enable-schannel --enable-zlib --enable-iconv --enable-libxml2 \
        --enable-libdav1d --enable-d3d11va --enable-dxva2 \
        --enable-ffnvcodec --enable-cuvid --enable-nvdec
    # The library repeats all of these options, and with them the folders.
    sed -i "s|$folder|.|g" config.h
    make -j"$jobs" install
}

make_freetype() {
    with_meson -Dzlib=system
}

make_fribidi() {
    with_meson -Ddocs=false -Dbin=false -Dtests=false
}

make_harfbuzz() {
    with_meson -Draster=disabled -Dvector=disabled -Dgpu=disabled -Dsubset=disabled \
        -Dtests=disabled -Dutilities=disabled
}

make_libass() {
    with_meson -Dasm=enabled -Ddirectwrite=enabled
}

make_Vulkan_Headers() {
    # Vulkan stays off, but libplacebo cannot be compiled without them.
    :
}

make_libplacebo() {
    cp -r ../Vulkan-Headers/include 3rdparty/Vulkan-Headers/
    with_meson -Ddovi=enabled -Ddemos=false
}

make_mpv() {
    # A filter needs these helpers even without the output they were written for.
    sed -i "/^if features\['d3d11'\] or features\['egl-angle-win32'\]/s/.*/if win32/" meson.build
    grep -A1 "^if win32$" meson.build | grep -q d3d11_helpers.c
    # As in FFmpeg, the options without the folders.
    sed -i "s|meson.build_options()|&.replace('$folder', '.')|" meson.build
    grep -q "build_options().replace" meson.build
    # libiconv has no file for pkg-config, so it is looked for where the compiler looks.
    export CFLAGS="$CFLAGS -I$prefix/include -B$prefix/lib"
    export CXXFLAGS=$CFLAGS
    local link="-static -Wl,--gc-sections"
    with_meson --default-library shared --prefer-static \
        -Dc_link_args="$link" -Dcpp_link_args="$link" \
        -Dgpl=false -Dcplayer=false -Dlibmpv=true -Dbuild-date=false \
        -Dgl=enabled -Dplain-gl=enabled -Dwasapi=enabled -Dwin32-threads=enabled \
        -Dd3d-hwaccel=enabled -Dd3d9-hwaccel=enabled -Dcuda-hwaccel=enabled -Dcuda-interop=enabled \
        -Diconv=enabled -Duchardet=enabled -Dzlib=enabled -Dvector=enabled
}

# Prints the terms of every part, with what the authors want to be said.
licenses() {
    cat <<END
libmpv-2.dll plays the videos. It is the library of the player mpv, with the parts named below
built into it. As a whole it falls under the GNU Lesser General Public License, version 2.1 or any
later version. You may replace the file with one that you changed or built yourself.

It was built from the unchanged source archives in the list libmpv.sources, by the script
libmpv.sh. Both are next to this file.

Portions of this software are copyright (C) 2026 The FreeType Project (www.freetype.org). All
rights reserved. This software is based in part on the work of the Independent JPEG Group.
END
    terms "mpv, FFmpeg, libplacebo, FriBidi and libiconv" mpv/LICENSE.LGPL
    terms "mpv, who wrote it" mpv/Copyright
    terms "FFmpeg, exceptions for single files" ffmpeg/LICENSE.md
    terms "libass" libass/COPYING
    terms "HarfBuzz" harfbuzz/COPYING
    terms "FreeType" freetype/docs/FTL.TXT
    terms "dav1d" dav1d/COPYING
    terms "uchardet" uchardet/COPYING
    terms "libxml2" libxml2/Copyright
    terms "zlib" zlib/LICENSE
    terms "NVIDIA's codec headers" <(sed '/\*\//q' "$build/nv-codec-headers/include/ffnvcodec/nvEncodeAPI.h")
    terms "GCC, whose own libraries are inside" /usr/share/doc/gcc-mingw-w64-base/copyright
    terms "MinGW-w64, the bridge to Windows" /usr/share/doc/mingw-w64-common/copyright
}

terms() {
    local line=================================================================================
    printf '\n%s\n%s\n%s\n\n' "$line" "$1" "$line"
    (cd "$build" && cat "$2")
}

cat >"$build/cross.ini" <<END
[binaries]
c = '$CC'
cpp = '$CXX'
ar = '$AR'
ranlib = '$RANLIB'
strip = '$host-strip'
windres = '$host-windres'
dlltool = '$host-dlltool'
pkg-config = 'pkg-config'
nasm = 'nasm'

[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
END

fetch
for name in zlib libiconv uchardet libxml2 dav1d nv-codec-headers ffmpeg \
    freetype fribidi harfbuzz libass Vulkan-Headers libplacebo mpv; do
    part "$name"
done
"$host-strip" --strip-unneeded -o "$folder/libmpv-2.dll" "$prefix/bin/libmpv-2.dll"
licenses >"$folder/licenses.txt"
echo "$key" >"$folder/key"
ls -l "$folder/libmpv-2.dll"

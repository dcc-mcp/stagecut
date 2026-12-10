#!/usr/bin/env bash
# Build minimal LGPL 2.1 FFmpeg 8.1.3 with libvpx, Opus and OpenH264
# directly from pinned upstream source tarballs in sources.lock.json.
# Supports Linux (x86_64/arm64), macOS (arm64/x86_64), and Windows (MSYS2 CLANG64/MINGW64).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PREFIX="${1:-$REPO_ROOT/build/ffmpeg-lgpl}"
WORK="${WORK_DIR:-$REPO_ROOT/build/work}"
JOBS="$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)"

mkdir -p "$WORK" "$PREFIX"

FFMPEG_URL="https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/refs/tags/n8.1.3"
FFMPEG_SHA="09f990289327d3ebfedf4fc15cae3f884a65dab7a5aac7bbb5b01ff83900efd9"

LIBVPX_URL="https://codeload.github.com/webmproject/libvpx/tar.gz/5e680f30801d03c21078f8c4b772464752516211"
LIBVPX_SHA="6fef3305b6759a6271e03a6c9441c47a194faee8b0ff279cdd0474dc006dfe10"

OPUS_URL="https://downloads.xiph.org/releases/opus/opus-1.5.2.tar.gz"
OPUS_SHA="65c1d2f78b9f2fb20082c38cbe47c951ad5839345876e46941612ee87f9a7ce1"

OPENH264_URL="https://codeload.github.com/cisco/openh264/tar.gz/refs/tags/v2.6.0"
OPENH264_SHA="558544ad358283a7ab2930d69a9ceddf913f4a51ee9bf1bfb9e377322af81a69"

fetch_and_verify() {
  local url="$1" sha="$2" out="$3"
  if [ ! -f "$out" ]; then
    curl -fsSL "$url" -o "$out"
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    echo "$sha  $out" | sha256sum -c -
  else
    echo "$sha  $out" | shasum -a 256 -c -
  fi
}

fetch_and_verify "$OPUS_URL" "$OPUS_SHA" "$WORK/opus.tar.gz"
fetch_and_verify "$LIBVPX_URL" "$LIBVPX_SHA" "$WORK/libvpx.tar.gz"
fetch_and_verify "$FFMPEG_URL" "$FFMPEG_SHA" "$WORK/ffmpeg.tar.gz"

fetch_and_verify "$OPENH264_URL" "$OPENH264_SHA" "$WORK/openh264.tar.gz"

UNAME_S="$(uname -s)"
EXTRA_FFMPEG_FLAGS=()
LIBVPX_EXTRA_FLAGS=()
OPENH264_FLAGS=()

case "$UNAME_S" in
  MINGW*|MSYS*|CYGWIN*)
    # Windows MSYS2 CLANG64 / MINGW64 shared DLL build
    EXTRA_FFMPEG_FLAGS+=(
      --target-os=mingw32
      --enable-avdevice
      --disable-indevs
      --disable-outdevs
      --enable-indev=gdigrab
      --pkg-config-flags=--static
    )
    if command -v clang >/dev/null 2>&1; then
      export CC=clang
      export CXX=clang++
      export AR=llvm-ar
      export NM=llvm-nm
      export RANLIB=llvm-ranlib
      export STRIP=llvm-strip
      export LD=clang
      EXTRA_FFMPEG_FLAGS+=(--cc=clang --cxx=clang++ --ar=llvm-ar --nm=llvm-nm --ranlib=llvm-ranlib --strip=llvm-strip --windres=llvm-windres)
    fi
    LIBVPX_EXTRA_FLAGS+=(--target=x86_64-win64-gcc --as=nasm)
    OPENH264_FLAGS+=(OS=mingw_nt)
    if [ "${CXX:-}" = clang++ ]; then
      # CLANG64 ships libc++ and the compiler's own static C++ runtime.
      OPENH264_FLAGS+=(STATIC_LDFLAGS=-l:libc++.a)
    fi
    ;;
  Darwin)
    OPENH264_FLAGS+=(STATIC_LDFLAGS=-lc++)
    EXTRA_FFMPEG_FLAGS+=(
      --enable-avdevice
      --disable-indevs
      --disable-outdevs
      --enable-indev=avfoundation
      --pkg-config-flags=--static
    )
    ;;
  Linux)
    EXTRA_FFMPEG_FLAGS+=(
      --enable-avdevice
      --disable-indevs
      --disable-outdevs
      --pkg-config-flags=--static
      --extra-ldflags=-Wl,-rpath,\$\$ORIGIN
    )
    ;;
esac

# 1. Build Opus (BSD-3-Clause)
rm -rf "$WORK/opus-src" && mkdir -p "$WORK/opus-src"
tar -xzf "$WORK/opus.tar.gz" -C "$WORK/opus-src" --strip-components=1
(
  cd "$WORK/opus-src"
  ./configure --prefix="$PREFIX" --disable-doc --disable-extra-programs --disable-dependency-tracking --enable-shared=no --enable-static=yes --with-pic
  make -j"$JOBS"
  make install
)
if [ -f "$PREFIX/lib/libopus.lib" ] && [ ! -f "$PREFIX/lib/libopus.a" ]; then
  cp "$PREFIX/lib/libopus.lib" "$PREFIX/lib/libopus.a"
fi

# 2. Build libvpx (BSD-3-Clause)
rm -rf "$WORK/libvpx-src" && mkdir -p "$WORK/libvpx-src"
tar -xzf "$WORK/libvpx.tar.gz" -C "$WORK/libvpx-src" --strip-components=1
(
  cd "$WORK/libvpx-src"
  ./configure --prefix="$PREFIX" --disable-examples --disable-tools --disable-docs --disable-unit-tests --enable-pic --disable-vp9-highbitdepth --enable-static --disable-shared ${LIBVPX_EXTRA_FLAGS[@]+"${LIBVPX_EXTRA_FLAGS[@]}"}
  make -j"$JOBS"
  make install
)

# 3. Build OpenH264 (BSD-2-Clause).
rm -rf "$WORK/openh264-src" && mkdir -p "$WORK/openh264-src"
tar -xzf "$WORK/openh264.tar.gz" -C "$WORK/openh264-src" --strip-components=1
(
  cd "$WORK/openh264-src"
  make -j"$JOBS" PREFIX="$PREFIX" ${OPENH264_FLAGS[@]+"${OPENH264_FLAGS[@]}"} install-static
)
cp "$WORK/openh264-src/LICENSE" "$PREFIX/LICENSE.OpenH264"

# 4. Build minimal LGPL 2.1 FFmpeg 8.1.3 shared libraries
rm -rf "$WORK/ffmpeg-src" && mkdir -p "$WORK/ffmpeg-src"
tar -xzf "$WORK/ffmpeg.tar.gz" -C "$WORK/ffmpeg-src" --strip-components=1
(
  cd "$WORK/ffmpeg-src"
  export PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
  ./configure \
    --prefix="$PREFIX" \
    --disable-everything \
    --enable-small \
    --enable-shared \
    --disable-static \
    --enable-pic \
    --disable-gpl \
    --disable-nonfree \
    --disable-version3 \
    --disable-autodetect \
    --disable-network \
    --disable-programs \
    --disable-doc \
    --disable-debug \
    --enable-protocol=file \
    --enable-bsf=vp9_superframe \
    --enable-muxer=webm,mp4 \
    --enable-demuxer=image2,matroska,mov,ogg,wav,mp3,flac,aac \
    --enable-encoder=libvpx_vp9,libopus,libopenh264,aac \
    --enable-decoder=vp8,vp9,h264,hevc,prores,rawvideo,bmp,opus,vorbis,aac,flac,mp3float,alac,pcm_* \
    --enable-parser=bmp,vp8,vp9,h264,hevc,opus,vorbis,aac,flac,mpegaudio \
    --enable-avfilter \
    --disable-filters \
    --enable-filter=abuffer,abuffersink,atrim,aresample,aformat,apad \
    --enable-libvpx \
    --enable-libopus \
    --enable-libopenh264 \
    --disable-libx264 \
    --disable-libx265 \
    ${EXTRA_FFMPEG_FLAGS[@]+"${EXTRA_FFMPEG_FLAGS[@]}"} || {
      tail -n 60 ffbuild/config.log || true
      exit 1
    }
  make -j"$JOBS"
  make install
)

# 5. Make macOS dylibs fully relocatable via @loader_path
if [ "$UNAME_S" = "Darwin" ]; then
  for dylib in "$PREFIX"/lib/*.dylib; do
    [ -L "$dylib" ] && continue
    base="$(basename "$dylib")"
    install_name_tool -id "@loader_path/$base" "$dylib"
    while IFS= read -r dep; do
      dep_base="$(basename "$dep")"
      install_name_tool -change "$dep" "@loader_path/$dep_base" "$dylib"
    done < <(otool -L "$dylib" | awk -v p="$PREFIX/lib/" 'index($1, p) == 1 { print $1 }')
  done
fi

# 6. Copy upstream LGPL 2.1 license text alongside built libraries for LGPL compliance
if [ -f "$WORK/ffmpeg-src/COPYING.LGPLv2.1" ]; then
  cp "$WORK/ffmpeg-src/COPYING.LGPLv2.1" "$PREFIX/COPYING.LGPLv2.1"
fi

echo "Built replaceable LGPL 2.1 FFmpeg 8.1.3 shared libraries in $PREFIX"

#!/bin/bash
set -eo pipefail
mkdir -p /st /out
cp -R /source /Luge
cd /Luge/plyn
export PAGES=/Luge FEAT=tv CARGO_BUILD_JOBS=4 LUGE_STORAGE_ONLY=1
how="FLAVOR=spool RELEASE=1 PLAYBACK_BACKENDS=feed"
if [ -d /vendor ]; then
  ln -s /vendor vendor
  export CARGO_NET_OFFLINE=true
else
  make $how vendor/nanosvg/.staged libass sentry-native
  PLX_ZLIB_PREFIX="$PWD/vendor/libass-prefix" RELEASE=1 ./ci/build-ffmpeg.sh
fi
  B=$WEBOS_SDK/bin/arm-webos-linux-gnueabi; T=armv7_unknown_linux_gnueabi; L=/st/armv7-unknown-linux-gnueabi/release/libnative_home.a
  printf "#!/bin/sh\nexec $B-gcc --sysroot=$WEBOS_SDK/arm-webos-linux-gnueabi/sysroot -march=armv7-a -mfpu=vfpv3 -mfloat-abi=softfp \"\$@\"\n" > /st/cc; chmod +x /st/cc
  export TV_CC=/st/cc CC_$T=/st/cc AR_$T=$B-ar
  how="FLAVOR=spool RELEASE=1 PLAYBACK_BACKENDS=feed RUST_LIB=$L"
  rm -f pkg/plxnative
  # Build the installer-registered helper from this same source and install manifest.
  cp rust-modules/Cargo.lock /tmp/luge-storage.lock
  make $how pkg/plxnative-storage
  cmp /tmp/luge-storage.lock rust-modules/Cargo.lock
  mkdir -p /out/pkg
  $B-strip --strip-unneeded -o /out/pkg/plxnative-storage pkg/plxnative-storage
  make $how --eval="spool-pages: ; cd \"$PAGES\" && \$(RUST_ENV) PLX_RELEASE=1 cargo +\$(RUST_TOOLCHAIN) rustc --locked --release --target \$(RUST_TARGET) --lib --crate-type staticlib --target-dir /st --no-default-features --features $FEAT" spool-pages || exit
  ls -l $L; make $how -o vendor/nanosvg/.staged -o vendor/sentry-native-prefix/.built -o $L -o pkg/libass-plx.so.0 -o pkg/.ffabi-ok -o vendor/ffmpeg-prefix/include/libavformat/avformat.h pkg/plxnative || exit

$B-strip --strip-unneeded -o /out/luge.small pkg/plxnative
bash ci/check-elf.sh pkg/plxnative feed
cp -L vendor/libass-prefix/lib/libass-plx.so.0 pkg/libavformat-plx.so.63 pkg/libavutil-plx.so.61 pkg/libavcodec-plx.so.63 /out/
$B-strip --strip-unneeded /out/libass-plx.so.0
for lib in /out/libass-plx.so.0 /out/libav*-plx.so.*; do
  needed=$("$B-readelf" -d "$lib")
  if grep -q 'Shared library: \[libz\.so' <<< "$needed"; then
    echo "Unexpected dependency on the TV zlib in $lib" >&2
    exit 1
  fi
done
# Check the actual shipped ELF, including builds using a cached vendor tree.
# avcodec_configuration retains the vetted configure flags after stripping.
LC_ALL=C grep -aEq -- "--enable-encoder='?ac3([, ']|$)" /out/libavcodec-plx.so.63 || {
  echo "Packaged FFmpeg lacks the AC-3 encoder" >&2
  exit 1
}
sha256sum /out/luge.small /out/pkg/plxnative-storage
date -u

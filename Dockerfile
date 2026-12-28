# Builds the test player: Rust, LG's pinned toolchain (checked against Plyn's own hash) and host tools.
FROM debian:bookworm
SHELL ["/bin/bash", "-euo", "pipefail", "-c"]
RUN apt-get update -qq && apt-get install -y -qq curl ca-certificates openssl make python3 bzip2 xz-utils file git rsync binutils cmake ninja-build meson gperf nasm pkg-config patch autoconf automake libtool gcc g++ libc6-dev libcurl4 clang >/dev/null
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain 1.100.1 -c clippy -c rustfmt -t armv7-unknown-linux-gnueabi
ENV PATH=/root/.cargo/bin:$PATH
RUN mkdir -p /opt/ndk && cd /opt/ndk \
 && curl -sSfL -o n.tar.bz2 https://github.com/webosbrew/native-toolchain/releases/download/webos-d7ed7ee.6/arm-webos-linux-gnueabi_sdk-buildroot_linux-aarch64.tar.bz2 \
 && echo "45a2d12ff557457d92cde4fddaa77a6f1090fca03adc43bb74397e5e0c379501  n.tar.bz2" | sha256sum -c - \
 && tar xjf n.tar.bz2 && rm n.tar.bz2 && cd arm-webos-linux-gnueabi_sdk-buildroot && ./relocate-sdk.sh && ./bin/arm-webos-linux-gnueabi-gcc --version
ENV WEBOS_SDK=/opt/ndk/arm-webos-linux-gnueabi_sdk-buildroot

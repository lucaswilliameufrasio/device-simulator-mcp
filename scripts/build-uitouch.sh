#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
bin="${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/${NDK_HOST_TAG:-linux-x86_64}/bin"
for abi in arm64-v8a x86_64; do
    arch="${abi/arm64-v8a/aarch64}"
    "$bin/${arch}-linux-android30-clang" -O2 -Wall -Wextra -Werror -s \
        -Wl,-z,max-page-size=16384 native/uitouch.c -o "native/uitouch-$abi"
done

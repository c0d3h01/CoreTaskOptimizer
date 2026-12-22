#!/usr/bin/env bash
# Builds task_optimizer for Android and packages the flashable module zip.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"

ABIS=(arm64-v8a armeabi-v7a x86 x86_64)
BUILD_TYPE=${BUILD_TYPE:-Release}
ANDROID_PLATFORM=${ANDROID_PLATFORM:-android-21}
ZIP=out/CoreTaskOptimizer.zip

usage() {
    cat <<USAGE
Usage: ./build.sh [command]

  all        Build every ABI (default)
  <abi>      Build one of: ${ABIS[*]}
  package    Build every ABI and create $ZIP
  lint       Run shellcheck on the scripts
  clean      Remove build/, bin/ and out/

Environment: ANDROID_NDK, BUILD_TYPE ($BUILD_TYPE), ANDROID_PLATFORM ($ANDROID_PLATFORM)
USAGE
}

die() {
    echo "error: $*" >&2
    exit 1
}

# Uses ANDROID_NDK or ANDROID_NDK_HOME, else the newest NDK in the Android SDK.
find_ndk() {
    local ndk=${ANDROID_NDK:-${ANDROID_NDK_HOME:-}} sdk
    if [[ -z $ndk ]]; then
        for sdk in "${ANDROID_HOME:-}" "$HOME/Library/Android/sdk" "$HOME/Android/Sdk"; do
            [[ -n $sdk && -d $sdk/ndk ]] || continue
            ndk=$(find "$sdk/ndk" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1)
            [[ -n $ndk ]] && break
        done
    fi
    [[ -n $ndk ]] || die "Android NDK not found. Install it with Android Studio or set ANDROID_NDK."
    TOOLCHAIN=$ndk/build/cmake/android.toolchain.cmake
    [[ -f $TOOLCHAIN ]] || die "no CMake toolchain in $ndk"
    echo "NDK: $ndk"
}

build_abi() {
    local abi=$1 generator=()
    if command -v ninja >/dev/null; then generator=(-G Ninja); fi

    echo "Building $abi ($BUILD_TYPE)"
    rm -rf "build/${abi:?}"
    cmake -S . -B "build/$abi" ${generator[@]+"${generator[@]}"} \
        -DCMAKE_TOOLCHAIN_FILE="$TOOLCHAIN" \
        -DANDROID_ABI="$abi" \
        -DANDROID_PLATFORM="$ANDROID_PLATFORM" \
        -DCMAKE_BUILD_TYPE="$BUILD_TYPE"
    cmake --build "build/$abi" --parallel
    mkdir -p "bin/$abi"
    cp "build/$abi/task_optimizer" "bin/$abi/"
}

build_all() {
    find_ndk
    local abi
    for abi in "${ABIS[@]}"; do build_abi "$abi"; done
}

package() {
    build_all
    mkdir -p out
    rm -f "$ZIP"
    # An explicit list keeps development files out of the module.
    zip -qr9 -X "$ZIP" META-INF module.prop customize.sh service.sh LICENSE \
        "${ABIS[@]/#/bin/}"
    echo "Created $ZIP"
}

lint() {
    shellcheck build.sh
    shellcheck -s sh customize.sh service.sh
}

case ${1:-all} in
    all) build_all ;;
    package) package ;;
    lint) lint ;;
    clean) rm -rf build bin out ;;
    -h | --help | help) usage ;;
    *)
        [[ " ${ABIS[*]} " == *" $1 "* ]] || { usage >&2; die "unknown command or ABI: $1"; }
        find_ndk
        build_abi "$1"
        ;;
esac

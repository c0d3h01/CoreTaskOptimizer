#!/usr/bin/env bash
# Builds task_optimizer for Android and packages the flashable module zip.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"

ABIS=(arm64-v8a armeabi-v7a x86 x86_64)
API=21
ZIP=out/CoreTaskOptimizer.zip

usage() {
    cat <<USAGE
Usage: ./build.sh [command]

  all          Build every ABI (default)
  <abi>        Build one of: ${ABIS[*]}
  package      Build every ABI and create $ZIP
  lint         Check formatting, Rust code and shell scripts
  test-module  Run the module's scripts with stand-ins for Android
  test         Run the unit tests on a connected device or emulator
  clean        Remove target/ and out/

Set ANDROID_NDK to use a specific NDK.
USAGE
}

die() {
    echo "error: $*" >&2
    exit 1
}

# Prefers rustup, because other Rust installs usually lack the Android targets.
cargo() {
    if command -v rustup >/dev/null; then
        rustup run stable cargo "$@"
    else
        command cargo "$@"
    fi
}

target_of() {
    case $1 in
        arm64-v8a) echo aarch64-linux-android ;;
        armeabi-v7a) echo armv7-linux-androideabi ;;
        x86) echo i686-linux-android ;;
        x86_64) echo x86_64-linux-android ;;
        *) return 1 ;;
    esac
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
    NDK_BIN=$(find "$ndk/toolchains/llvm/prebuilt" -mindepth 2 -maxdepth 2 -name bin 2>/dev/null | head -n 1)
    [[ -n $NDK_BIN ]] || die "no toolchain in $ndk"
    echo "NDK: $ndk"
}

# Tells Cargo to link with the NDK's compiler for this target.
use_linker() {
    local target=$1 name
    name=$(tr 'a-z-' 'A-Z_' <<<"$target")
    export "CARGO_TARGET_${name}_LINKER=$NDK_BIN/${target/armv7-/armv7a-}$API-clang"
    # Needed on devices with 16 KB memory pages.
    export "CARGO_TARGET_${name}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384"
    # Cargo passes the test program to this command.
    export "CARGO_TARGET_${name}_RUNNER=bash $PWD/build.sh run-on-device"
}

build_abi() {
    local abi=$1 target
    target=$(target_of "$abi")
    use_linker "$target"
    echo "Building $abi"
    cargo build --release --locked --target "$target"
    mkdir -p "out/bin/$abi"
    cp "target/$target/release/task_optimizer" "out/bin/$abi/"
}

build_all() {
    find_ndk
    local abi
    for abi in "${ABIS[@]}"; do build_abi "$abi"; done
}

package() {
    build_all
    rm -f "$ZIP"
    # An explicit list keeps development files out of the module.
    (cd module && zip -qr9 -X "../$ZIP" META-INF module.prop skip_mount config.conf \
        customize.sh service.sh action.sh uninstall.sh)
    zip -qr9 -X "$ZIP" README.md LICENSE
    (cd out && zip -qr9 -X "${ZIP#out/}" bin)
    echo "Created $ZIP"
}

lint() {
    cargo fmt --check
    cargo clippy --locked --target aarch64-linux-android --all-targets -- -D warnings
    shellcheck build.sh tests/module.sh
    shellcheck -s sh module/{customize,service,action,uninstall}.sh
    local version
    version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
    grep -qx "version=$version" module/module.prop || die "versions in Cargo.toml and module.prop differ"
    # update.json names the latest release. Root managers offer a newer one only if
    # its versionCode is higher.
    local code released_code released
    code=$(sed -n 's/^versionCode=//p' module/module.prop)
    released_code=$(sed -n 's/.*"versionCode": \([0-9]*\).*/\1/p' update.json)
    released=$(sed -n 's/.*"version": "\(.*\)".*/\1/p' update.json)
    if [[ $version == "$released" ]]; then
        [[ $code == "$released_code" ]] || die "versionCode in module.prop and update.json differ"
    else
        ((code > released_code)) || die "versionCode in module.prop must be above $released_code"
    fi
}

# The code uses Android's kernel interfaces, so the tests run there too.
run_tests() {
    find_ndk
    local abi target
    abi=$(adb shell getprop ro.product.cpu.abi | tr -d '\r')
    target=$(target_of "$abi") || die "no supported device connected"
    use_linker "$target"
    cargo test --locked --target "$target"
}

run_on_device() {
    local remote=/data/local/tmp/task_optimizer_test code=0
    adb push "$1" "$remote" >/dev/null
    adb shell "chmod 755 $remote && TMPDIR=/data/local/tmp $remote" || code=$?
    adb shell rm -f "$remote"
    return "$code"
}

case ${1:-all} in
    all) build_all ;;
    package) package ;;
    lint) lint ;;
    test) run_tests ;;
    test-module) shift && tests/module.sh "$@" ;;
    run-on-device) run_on_device "$2" ;; # Used by run_tests
    clean) rm -rf target out ;;
    -h | --help | help) usage ;;
    *)
        target_of "$1" >/dev/null || { usage >&2; die "unknown command or ABI: $1"; }
        find_ndk
        build_abi "$1"
        ;;
esac

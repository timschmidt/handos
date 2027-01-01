#!/bin/bash
# For the workflow gate.yml: `espflash`, and the compiler for the ESP32-S3.
#
# It puts the compiler in place as `espup install -a esp-1.100 -v 1.100.0.0 -t
# esp32s3` does, but names the files and compares them, which espup does not.
# They come from the releases of esp-rs and Espressif. The sums of the compiler
# and of espflash are those that GitHub tells; those of the other two are of the
# files of 1 January 2027, when linker and libclang in them were the same as on
# the PC that builds HandOS.
set -euo pipefail
NAME=esp-1.100
TO=$(rustup show home)/toolchains/$NAME
RUST=https://github.com/esp-rs/rust-build/releases/download/v1.100.0.0
GCC=esp-14.2.0_20240906
CLANG=esp-19.1.2_20250225

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# It makes the image, and tools/test_install.py tries it.
curl -sSfL --retry 3 -o "$work/espflash.zip" \
    https://github.com/esp-rs/espflash/releases/download/v4.3.0/espflash-x86_64-unknown-linux-gnu.zip
echo "c2b8597568e3aa85208a1fc699ddde92a04e7ab730642253aeb7466023790fe1  $work/espflash.zip" | sha256sum -c --quiet
python3 -m zipfile -e "$work/espflash.zip" "$work"
install "$work/espflash" "$HOME/.cargo/bin/espflash"
[ ! -e "$TO" ] || { echo "$TO is there already"; exit 0; }

get() { # address, SHA-256, folder
    curl -sSfL --retry 3 -o "$work/file" "$1"
    echo "$2  $work/file" | sha256sum -c --quiet
    mkdir -p "$3"
    tar -xJf "$work/file" -C "$3"
    rm "$work/file"
}

get $RUST/rust-1.100.0.0-x86_64-unknown-linux-gnu.tar.xz \
    5a9fad3e2f842dd72719e47e38d58d76dfb8e26074c641083e02d7f66a340a0c "$work/rust"
get $RUST/rust-src-1.100.0.0.tar.xz \
    bec4a2e7d914c237391f9dda1f530975d92fda6fb15b3c7ccc3053cb116f9d4e "$work/rust"
for installer in "$work"/rust/*/install.sh; do
    bash "$installer" --prefix="$TO" --without=rust-docs,rust-docs-json-preview --disable-ldconfig > /dev/null
done
get https://github.com/espressif/crosstool-NG/releases/download/$GCC/xtensa-esp-elf-${GCC#esp-}-x86_64-linux-gnu.tar.xz \
    e7c01501d5e32d317c3fadb9d97d1988b586c6e051c6d75a3bbcef3357ce1a51 "$TO/xtensa-esp-elf/$GCC"
get https://github.com/espressif/llvm-project/releases/download/$CLANG/libs-clang-$CLANG-x86_64-linux-gnu.tar.xz \
    d89c4b83d728f5ff3f2e9eff38623e5c6e6623bd2f1ee3a13d6ae110bfbee10b "$TO/xtensa-esp32-elf-clang/$CLANG"
"$TO/bin/rustc" --version

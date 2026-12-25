#!/usr/bin/env bash
# Installs what `run.sh` needs on a Linux build machine, checking the download first.
set -euo pipefail
cd "$(dirname "$0")"

version=0.13.2
sum=b5b704018b63e0f151c17a057ac53b5111e1db545d1b9f72fee79f08a545931c
name=cargo-fuzz-$version-x86_64-unknown-linux-musl.tar.gz

folder=$(mktemp -d)
curl -sSfL -o "$folder/$name" "https://github.com/rust-fuzz/cargo-fuzz/releases/download/$version/$name"
echo "$sum  $folder/$name" | sha256sum --check
tar -xzf "$folder/$name" -C "$folder"
install "$(find "$folder" -name cargo-fuzz -type f)" "$HOME/.cargo/bin/"
rm -r "$folder"
rustup toolchain install "$(cat nightly-version)" --profile minimal

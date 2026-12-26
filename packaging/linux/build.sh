#!/bin/bash
# 在容器内执行：build.sh <支持的系统> <允许的最高 glibc 版本>
# 生成 dist/WebClient-<版本>-<支持的系统>-x64.tar.gz，只含程序本身，使用系统的 WebKitGTK。
set -euo pipefail

systems=$1
glibc=$2
cd /src
version=$(sed -n 's/^version = "\(.*\)"/\1/p' src-tauri/Cargo.toml | head -1)
export CARGO_TARGET_DIR=/src/src-tauri/target/linux-$systems
(cd src-tauri && cargo build --release --locked --features tauri/custom-protocol)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
install -D "$CARGO_TARGET_DIR/release/webclient" "$work/WebClient/WebClient"

max=$(objdump -T "$work/WebClient/WebClient" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
echo "需要的最高 glibc 版本：$max"
[ "$(printf 'GLIBC_%s\n%s\n' "$glibc" "$max" | sort -V | tail -1)" = "GLIBC_$glibc" ]

mkdir -p dist
package=dist/WebClient-$version-$systems-x64.tar.gz
tar -C "$work" --owner=0 --group=0 -czf "$package" WebClient
ls -l "$package"

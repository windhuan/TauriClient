#!/bin/bash
# 在容器内执行：编译并收集运行库，生成 dist/WebClient-<版本>-linux-x64.tar.gz。
set -euo pipefail

cd /src
version=$(sed -n 's/^version = "\(.*\)"/\1/p' src-tauri/Cargo.toml | head -1)
export CARGO_TARGET_DIR=/src/src-tauri/target/linux
(cd src-tauri && cargo build --release --locked --features tauri/custom-protocol)

system=/usr/lib/x86_64-linux-gnu
work=$(mktemp -d)
app=$work/WebClient
runtime=$app/runtime
lib=$runtime/lib/x86_64-linux-gnu
mkdir -p "$lib" "$runtime/bin" "$runtime/schemas"

cp packaging/linux/launcher.sh "$app/WebClient"
chmod +x "$app/WebClient"
cp "$CARGO_TARGET_DIR/release/webclient" "$runtime/bin/WebClient"
cp -r "$system/webkit2gtk-4.0" "$lib/"
rm -f "$lib/webkit2gtk-4.0/MiniBrowser"
mkdir -p "$lib/gio/modules" "$lib/gstreamer-1.0"
cp "$system/gio/modules/libgiognutls.so" "$lib/gio/modules/"
for plugin in app audioconvert audioresample audioparsers autodetect coreelements id3demux \
  isomp4 mpg123 ogg opus playback pulseaudio typefindfunctions volume vorbis wavparse; do
  cp "$system/gstreamer-1.0/libgst$plugin.so" "$lib/gstreamer-1.0/" 2>/dev/null || echo "skip gst $plugin"
done
cp "$system/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner" "$runtime/bin/"
cp /usr/share/glib-2.0/schemas/org.gtk.*.xml "$runtime/schemas/"
glib-compile-schemas "$runtime/schemas"
rm "$runtime"/schemas/*.xml

# 必须使用目标机自带的库：C 运行库、显卡驱动、X11、字体、声音和设备管理。
exclude='^(ld-linux.*|lib(c|m|dl|rt|pthread|resolv|util|nsl|anl|stdc\+\+|gcc_s|GL|EGL|GLX|GLdispatch|GLESv2|OpenGL|drm|gbm|glapi|X11|X11-xcb|xcb|xcb-dri[23]|xcb-glx|fontconfig|freetype|expat|z|asound|udev|systemd|dbus-1|wayland-client|com_err|gpg-error|uuid)\.so.*)$'
find "$runtime" -type f \( -name '*.so*' -o -perm -u+x \) -exec ldd {} + 2>/dev/null |
  awk '$2 == "=>" && $3 ~ /^\// { print $3 }' | sort -u |
  while read -r file; do
    name=$(basename "$file")
    [[ $name =~ $exclude ]] || cp -L "$file" "$lib/$name"
  done

# WebKit 用写死的绝对路径查找子进程，改为相对路径；启动脚本会先切换到 runtime 目录。
sed -i 's|/usr/lib/x86_64-linux-gnu/webkit2gtk-4.0|././/lib/x86_64-linux-gnu/webkit2gtk-4.0|g' "$lib"/libwebkit2gtk-4.0.so.37
sed -i 's|/usr/share/locale|././/share/locale|g' "$lib"/libwebkit2gtk-4.0.so.37
for language in zh_CN ru; do
  install -D "/usr/share/locale/$language/LC_MESSAGES/WebKitGTK-4.0.mo" -t "$runtime/share/locale/$language/LC_MESSAGES"
done
grep -q '\././/lib/x86_64-linux-gnu/webkit2gtk-4.0' "$lib/libwebkit2gtk-4.0.so.37"
if compgen -G "$lib/libsoup-3*" >/dev/null; then echo "libsoup 2 与 3 不能共存" >&2; exit 1; fi

max=$(find "$runtime" -type f -exec sh -c 'objdump -T "$1" 2>/dev/null' _ {} \; |
  grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
echo "需要的最高 glibc 版本：$max"
[ "$(printf 'GLIBC_2.31\n%s\n' "$max" | sort -V | tail -1)" = GLIBC_2.31 ]

mkdir -p dist
tar -C "$work" --owner=0 --group=0 -czf "dist/WebClient-$version-linux-x64.tar.gz" WebClient
rm -rf "$work"
ls -l dist/WebClient-"$version"-linux-x64.tar.gz

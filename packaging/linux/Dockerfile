# 旧系统包的构建环境：glibc 2.31，WebKitGTK 4.0 接口，用于 Debian 11 / 12 和 Ubuntu 22.04。
#
# Tauri 2 要求 WebKitGTK 的 4.1 接口，Debian 11 只有 4.0（版本为较新的 2.50）。
# 两者的 WebKit 接口相同，区别仅在于依赖 libsoup 3 还是 libsoup 2，
# 因此用同名的库和 pkg-config 别名指向 4.0，并由 soup-shim.c 补上缺少的两个函数。
FROM debian:bullseye

# Debian 11 已停止维护，软件包只在归档站完整保留。
RUN rm -f /etc/apt/sources.list.d/* \
    && printf 'deb http://archive.debian.org/debian bullseye main\ndeb http://archive.debian.org/debian-security bullseye-security main\n' \
       > /etc/apt/sources.list

RUN apt-get -o Acquire::Check-Valid-Until=false update && apt-get install -y --no-install-recommends \
    build-essential ca-certificates curl file git patchelf pkg-config \
    libgtk-3-dev libsoup2.4-dev libudev-dev libwebkit2gtk-4.0-dev \
    glib-networking gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
    dbus-x11 fonts-noto-cjk imagemagick nodejs xauth xdotool xvfb \
    && rm -rf /var/lib/apt/lists/*

COPY soup-shim.c /opt/compat/
RUN cd /opt/compat \
    && L=/usr/lib/x86_64-linux-gnu P=/usr/lib/x86_64-linux-gnu/pkgconfig \
    && gcc -O2 -c soup-shim.c $(pkg-config --cflags libsoup-2.4) \
    && ar rcs libsoupshim.a soup-shim.o \
    && cp $P/webkit2gtk-4.0.pc webkit2gtk-4.1.pc \
    && cp $P/javascriptcoregtk-4.0.pc javascriptcoregtk-4.1.pc \
    && sed 's|^Version:.*|Version: 3.0.0|' $P/libsoup-2.4.pc > libsoup-3.0.pc \
    && ln -s $L/libwebkit2gtk-4.0.so libwebkit2gtk-4.1.so \
    && ln -s $L/libjavascriptcoregtk-4.0.so libjavascriptcoregtk-4.1.so \
    && echo "INPUT(/opt/compat/libsoupshim.a $L/libsoup-2.4.so)" > libsoup-3.0.so \
    # gtk-rs 声明需要 GLib 2.70，实际没有用到 2.66 之后的函数；若用到，链接阶段会报错。
    && for lib in glib gobject gio gmodule; do \
         sed 's|^Version:.*|Version: 2.70.0|' $P/$lib-2.0.pc > $lib-2.0.pc; \
       done

ENV PKG_CONFIG_PATH=/opt/compat LIBRARY_PATH=/opt/compat \
    RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH \
    RUSTUP_TOOLCHAIN=1.77.2
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.77.2

WORKDIR /src

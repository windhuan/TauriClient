#!/bin/sh
# WebClient 启动脚本：使用自带的运行库启动客户端。
WEBCLIENT_LAUNCHER=$(readlink -f "$0")
WEBCLIENT_RUNTIME=$(dirname "$WEBCLIENT_LAUNCHER")/runtime
export WEBCLIENT_LAUNCHER WEBCLIENT_RUNTIME

lib=$WEBCLIENT_RUNTIME/lib/x86_64-linux-gnu
export LD_LIBRARY_PATH="$lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export GIO_MODULE_DIR="$lib/gio/modules"
export GSETTINGS_SCHEMA_DIR="$WEBCLIENT_RUNTIME/schemas"
export GST_PLUGIN_SYSTEM_PATH="$lib/gstreamer-1.0"
export GST_PLUGIN_SCANNER="$WEBCLIENT_RUNTIME/bin/gst-plugin-scanner"

cd "$WEBCLIENT_RUNTIME" || exit 1
exec ./bin/WebClient "$@"

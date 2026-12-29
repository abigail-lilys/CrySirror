#!/bin/sh
# SPDX-License-Identifier: MPL-2.0
# Inputs are unmodified source directories, not installed native libraries.
# QuickJS-NG 3c051980ab7e783dfbfb1c70c014ce5e05ecf24c
# PocketJS bbe698f60199d70a8b1b238f945507a4f695029c
# WASI SDK 25.0. The player uses only the interpreter and this sealed guest.
set -eu
cd "$(dirname "$0")"
q=${1:?QuickJS-NG source}
p=${2:?PocketJS source}
w=${3:?WASI SDK}
# This bridge interprets only bytecode format 25. Refuse accidental upgrades.
grep -qx '#define QJS_VERSION_MAJOR 0' "$q/quickjs.h"
grep -qx '#define QJS_VERSION_MINOR 14' "$q/quickjs.h"
grep -qx '#define QJS_VERSION_PATCH 0' "$q/quickjs.h"
grep -qx '#define BC_VERSION 25' "$q/quickjs.c"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
set -- -std=gnu11 -O2 -DQUICKJS_NG_BUILD -D_GNU_SOURCE -fno-strict-aliasing -I"$q" "$q"/quickjs.c "$q"/libunicode.c "$q"/libregexp.c "$q"/dtoa.c
"$w/bin/clang" "$@" -DNDEBUG -mexec-model=reactor -Wl,--strip-all,--stack-first,-z,stack-size=1048576,--max-memory=67108864 \
    -I"$p"/contracts/generated -I"$p"/engine/worker/include \
    bridge.c "$p"/engine/worker/src/worker.c "$p"/engine/worker/src/quickjs.c "$p"/engine/worker/src/quickjs_ui.c -o "$tmp/guest.wasm"
gzip -n -9 -c "$tmp/guest.wasm" > "$tmp/quickjs.wasm.gz"
"${CC:-cc}" "$@" "$p"/tools/quickjs-bytecode-compiler.c -lm -o "$tmp/qjsc"
for name in ui worker; do
    "$tmp/qjsc" "$name.js" "$tmp/$name.bc" sloppy strip-source
done
cp "$q/LICENSE" LICENSE.quickjs
cp "$p/LICENSE" LICENSE.pocketjs
cp "$tmp/quickjs.wasm.gz" "$tmp/ui.bc" "$tmp/worker.bc" .

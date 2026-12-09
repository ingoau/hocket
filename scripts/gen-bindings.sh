#!/usr/bin/env bash
# Regenerates every platform type/binding from crates/hocket-core/src/api.rs.
#
#   typeshare      -> desktop/src/core/api.ts                                   (TypeScript, then
#                     desktop/scripts/postprocess-api.mjs: unit enums -> string-literal unions)
#   typeshare      -> android/core/src/main/java/app/hocket/core/api/Generated.kt (Kotlin, kotlinx.serialization)
#   uniffi-bindgen -> android/core/src/main/java/app/hocket/core/ffi/hocket_android.kt (Kotlin FFI glue)
#
# Respects CARGO_TARGET_DIR (defaults to <repo>/target). Generated files are gitignored.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
API="$ROOT/crates/hocket-core/src/api.rs"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

# Never installs anything implicitly: a missing tool fails with the command to run.
command -v typeshare >/dev/null || { echo "error: typeshare is not installed; run 'cargo install typeshare-cli'" >&2; exit 1; }

mkdir -p "$ROOT/desktop/src/core" "$ROOT/android/core/src/main/java/app/hocket/core/api"
typeshare "$API" --lang=typescript --output-file="$ROOT/desktop/src/core/api.ts"
# The desktop turns typeshare's unit enums into string-literal unions (what the JSON carries); apply
# the same normalisation so this script leaves the desktop typecheck green.
command -v node >/dev/null || { echo "error: node is not installed (needed to post-process desktop/src/core/api.ts)" >&2; exit 1; }
node "$ROOT/desktop/scripts/postprocess-api.mjs" "$ROOT/desktop/src/core/api.ts"
typeshare "$API" --lang=kotlin --java-package=app.hocket.core.api --module-name=core \
  --output-file="$ROOT/android/core/src/main/java/app/hocket/core/api/Generated.kt"
# typeshare names the `FilterValue::List` variant `List`, which shadows kotlin.collections.List inside
# the sealed class; qualify the payload type.
sed -i 's/data class List(val data: List</data class List(val data: kotlin.collections.List</' \
  "$ROOT/android/core/src/main/java/app/hocket/core/api/Generated.kt"
# Likewise `QueryResult::ExternalInfo` carries the top-level `ExternalInfo` struct, which the
# variant's own name shadows inside the sealed class; qualify it.
sed -i 's/data class ExternalInfo(val data: ExternalInfo?): QueryResult()/data class ExternalInfo(val data: app.hocket.core.api.ExternalInfo?): QueryResult()/' \
  "$ROOT/android/core/src/main/java/app/hocket/core/api/Generated.kt"
# And `QueryResult::SignOutPreview` the `SignOutPreview` struct.
sed -i 's/data class SignOutPreview(val data: SignOutPreview): QueryResult()/data class SignOutPreview(val data: app.hocket.core.api.SignOutPreview): QueryResult()/' \
  "$ROOT/android/core/src/main/java/app/hocket/core/api/Generated.kt"

# UniFFI Kotlin glue (from the compiled host cdylib; proc-macro metadata lives in the binary).
# Library mode reads crates/hocket-android/uniffi.toml from the crate root by itself.
cargo build -p hocket-android --features bindgen --quiet
LIB="$TARGET_DIR/debug/libhocket_android.so"
[ -f "$LIB" ] || LIB="$TARGET_DIR/debug/libhocket_android.dylib"
[ -f "$LIB" ] || { echo "host cdylib not found under $TARGET_DIR/debug" >&2; exit 1; }
cargo run -p hocket-android --features bindgen --bin uniffi-bindgen --quiet -- \
  generate --library "$LIB" --language kotlin --out-dir "$ROOT/android/core/src/main/java" --no-format
echo "bindings generated"

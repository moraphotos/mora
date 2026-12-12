#!/usr/bin/env bash
# Cross-compile mora-cli for Synology x86_64 Linux (static musl binary) via Zig.
# Usage:
#   ./scripts/build-nas.sh          # build target/x86_64-unknown-linux-musl/release/mora
#   ./scripts/build-nas.sh --deploy # build and deploy to lulucat:/volume1/docker/mora/
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ZIG="${ZIG:-$(command -v zig || echo /opt/homebrew/bin/zig)}"
if [[ ! -x "$ZIG" ]]; then
  echo "error: zig not found (install via 'brew install zig' or set ZIG=/path/to/zig)" >&2
  exit 1
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/mora-nas-build.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

cat >"$WORK/zcc" <<EOF
#!/usr/bin/env bash
args=()
for a in "\$@"; do
  case "\$a" in
    --target=*) continue ;;
  esac
  args+=("\$a")
done
exec "$ZIG" cc -target x86_64-linux-musl "\${args[@]}"
EOF

cat >"$WORK/zar" <<EOF
#!/usr/bin/env bash
exec "$ZIG" ar "\$@"
EOF

cat >"$WORK/zld" <<EOF
#!/usr/bin/env bash
args=()
for a in "\$@"; do
  case "\$a" in
    --target=*) continue ;;
  esac
  args+=("\$a")
done
exec "$ZIG" cc -target x86_64-linux-musl "\${args[@]}"
EOF

chmod +x "$WORK/zcc" "$WORK/zar" "$WORK/zld"

cd "$ROOT"
AR_x86_64_unknown_linux_musl="$WORK/zar" \
CC_x86_64_unknown_linux_musl="$WORK/zcc" \
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$WORK/zld" \
RUSTFLAGS="-C link-self-contained=no" \
  cargo build --release --target x86_64-unknown-linux-musl -p mora-cli

BIN="$ROOT/target/x86_64-unknown-linux-musl/release/mora"
echo "Built: $BIN ($(du -h "$BIN" | awk '{print $1}'))"

if [[ "${1:-}" == "--deploy" ]]; then
  echo "Deploying binary to lulucat..."
  ssh lulucat 'cat > /volume1/docker/mora/mora.new' < "$BIN"
  ssh lulucat 'cd /volume1/docker/mora && chmod +x mora.new && cp -f mora mora.prev 2>/dev/null || true && mv mora.new mora && pid=$(ps aux | grep "[m]ora serve" | awk "{print \$2}"); [ -n "$pid" ] && kill $pid || true; sleep 2; ./ensure.sh'
  echo "Deployed and restarted mora on lulucat."
fi

#!/bin/sh
# 隔离环境自测公开仓 install.sh 与 Homebrew Formula 模板：
# 1. 校验 shell 语法；
# 2. 合法 SHA-256 安装 yundu 及兼容别名 yundu-daemon 成功；
# 3. 篡改 SHA-256 强制中止且不回落；
# 4. 主地址 404 时切换备用源并校验 SHA-256；
# 5. Formula 模板渲染与 Ruby 语法校验。
set -eu
LC_ALL=C
export LC_ALL

repo_root=$(cd "$(dirname "$0")/.." && pwd)
tmp_root=$(mktemp -d)
server_pid=""
cleanup() {
  if [ -n "$server_pid" ]; then
    kill "$server_pid" 2>/dev/null || true
  fi
  rm -rf "$tmp_root"
}
trap cleanup EXIT INT TERM

sh -n "$repo_root/scripts/install.sh"

os=$(uname -s)
arch=$(uname -m)
case "$os:$arch" in
  Darwin:arm64|Darwin:aarch64) target="aarch64-apple-darwin" ;;
  Darwin:x86_64) target="x86_64-apple-darwin" ;;
  Linux:x86_64|Linux:amd64) target="x86_64-unknown-linux-musl" ;;
  Linux:aarch64|Linux:arm64) target="aarch64-unknown-linux-musl" ;;
  *) echo "unsupported platform: $os/$arch" >&2; exit 1 ;;
esac

archive="yundu-daemon-${target}.tar.gz"
mkdir -p "$tmp_root/serve/latest" "$tmp_root/serve/fallback" "$tmp_root/pkg" "$tmp_root/bin"

printf '#!/bin/sh\necho "yundu test-ok"\n' > "$tmp_root/pkg/yundu"
chmod +x "$tmp_root/pkg/yundu"
COPYFILE_DISABLE=1 tar -czf "$tmp_root/serve/latest/$archive" -C "$tmp_root/pkg" yundu
cp "$tmp_root/serve/latest/$archive" "$tmp_root/serve/fallback/$archive"

if command -v sha256sum >/dev/null 2>&1; then
  hash=$(sha256sum "$tmp_root/serve/latest/$archive" | awk '{print $1}')
else
  hash=$(shasum -a 256 "$tmp_root/serve/latest/$archive" | awk '{print $1}')
fi
printf '%s  %s\n' "$hash" "$archive" > "$tmp_root/serve/latest/SHA256SUMS"
cp "$tmp_root/serve/latest/SHA256SUMS" "$tmp_root/serve/fallback/SHA256SUMS"

port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$tmp_root/serve" >/dev/null 2>&1 &
server_pid=$!
sleep 0.4

# 1. Valid SHA-256 install succeeds for yundu and compatibility symlink yundu-daemon.
YUNDU_DOWNLOADS_BASE_URL="http://127.0.0.1:$port" \
YUNDU_INSTALL_DIR="$tmp_root/bin" \
  sh "$repo_root/scripts/install.sh"
out=$("$tmp_root/bin/yundu")
[ "$out" = "yundu test-ok" ] || { echo "unexpected yundu output: $out" >&2; exit 1; }
alias_out=$("$tmp_root/bin/yundu-daemon")
[ "$alias_out" = "yundu test-ok" ] || { echo "unexpected alias output: $alias_out" >&2; exit 1; }

# 2. Tampered SHA-256 aborts without falling back.
printf '0000000000000000000000000000000000000000000000000000000000000000  %s\n' "$archive" > "$tmp_root/serve/latest/SHA256SUMS"
rm -f "$tmp_root/bin/yundu" "$tmp_root/bin/yundu-daemon"
if YUNDU_DOWNLOADS_BASE_URL="http://127.0.0.1:$port" \
   YUNDU_FALLBACK_BASE_URL="http://127.0.0.1:$port/fallback" \
   YUNDU_INSTALL_DIR="$tmp_root/bin" \
   sh "$repo_root/scripts/install.sh" 2>/dev/null; then
  echo "expected tampered SHA-256 install to abort" >&2
  exit 1
fi
[ ! -e "$tmp_root/bin/yundu" ] || { echo "tampered binary should not be installed" >&2; exit 1; }

# 3. Primary HTTP 404 falls back to secondary mirror and verifies SHA-256.
YUNDU_DOWNLOADS_BASE_URL="http://127.0.0.1:$port/missing" \
YUNDU_FALLBACK_BASE_URL="http://127.0.0.1:$port/fallback" \
YUNDU_INSTALL_DIR="$tmp_root/bin" \
  sh "$repo_root/scripts/install.sh"
out=$("$tmp_root/bin/yundu")
[ "$out" = "yundu test-ok" ] || { echo "unexpected fallback output: $out" >&2; exit 1; }

# 4. Homebrew formula template renders cleanly with valid Ruby syntax.
formula_out="$tmp_root/yundu-daemon.rb"
sed \
  -e "s|__VERSION__|0.1.0|g" \
  -e "s|__SHA_DARWIN_ARM64__|1111111111111111111111111111111111111111111111111111111111111111|g" \
  -e "s|__SHA_DARWIN_X64__|2222222222222222222222222222222222222222222222222222222222222222|g" \
  -e "s|__SHA_LINUX_X64__|3333333333333333333333333333333333333333333333333333333333333333|g" \
  -e "s|__SHA_LINUX_ARM64__|4444444444444444444444444444444444444444444444444444444444444444|g" \
  "$repo_root/scripts/homebrew-formula.rb.tmpl" > "$formula_out"

if grep -Eq '__[A-Z0-9_]+__' "$formula_out"; then
  echo "unresolved placeholder in rendered formula" >&2
  exit 1
fi
grep -Fq 'license "MIT"' "$formula_out" || { echo "missing license in formula" >&2; exit 1; }
grep -Fq 'bin.install "yundu"' "$formula_out" || { echo "missing yundu binary install in formula" >&2; exit 1; }
grep -Fq 'mirror "https://github.com/yundu-ai/yundu-daemon/releases/download/v0.1.0/' "$formula_out" || {
  echo "missing GitHub Releases mirror in formula" >&2
  exit 1
}
if command -v ruby >/dev/null 2>&1; then
  ruby -c "$formula_out" >/dev/null
fi

echo "yundu-daemon install.test.sh passed"

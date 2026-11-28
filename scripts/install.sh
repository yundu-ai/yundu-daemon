#!/bin/sh
# yundu 跨平台安装脚本（macOS / Linux），强制执行 SHA-256 完整性校验。
set -eu
LC_ALL=C
export LC_ALL

DEFAULT_BASE_URL="https://downloads.yunduapi.dev"
DEFAULT_GITHUB_REPO="yundu-ai/yundu-daemon"

BASE_URL="${YUNDU_DOWNLOADS_BASE_URL:-$DEFAULT_BASE_URL}"
INSTALL_DIR="${YUNDU_INSTALL_DIR:-$HOME/.local/bin}"
RAW_VERSION="${YUNDU_DAEMON_VERSION:-latest}"

case "$RAW_VERSION" in
  latest) VERSION="latest" ;;
  v*) VERSION="$RAW_VERSION" ;;
  *) VERSION="v${RAW_VERSION}" ;;
esac

if [ -n "${YUNDU_FALLBACK_BASE_URL+x}" ]; then
  FALLBACK_BASE="${YUNDU_FALLBACK_BASE_URL%/}"
elif [ -z "${YUNDU_DOWNLOADS_BASE_URL+x}" ]; then
  if [ "$VERSION" = "latest" ]; then
    FALLBACK_BASE="https://github.com/${DEFAULT_GITHUB_REPO}/releases/latest/download"
  else
    FALLBACK_BASE="https://github.com/${DEFAULT_GITHUB_REPO}/releases/download/${VERSION}"
  fi
else
  FALLBACK_BASE=""
fi

detect_target() {
  os=$(uname -s)
  arch=$(uname -m)
  case "$os:$arch" in
    Darwin:arm64|Darwin:aarch64) echo "aarch64-apple-darwin" ;;
    Darwin:x86_64) echo "x86_64-apple-darwin" ;;
    Linux:x86_64|Linux:amd64) echo "x86_64-unknown-linux-musl" ;;
    Linux:aarch64|Linux:arm64) echo "aarch64-unknown-linux-musl" ;;
    *)
      echo "不支持的平台: $os/$arch" >&2
      exit 1
      ;;
  esac
}

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    echo "缺少 sha256sum 或 shasum 校验工具" >&2
    exit 1
  fi
}

download_pair() {
  src_base="$1"
  rm -f "${tmp_dir}/${archive}" "${tmp_dir}/SHA256SUMS"
  curl --fail --silent --show-error --location "${src_base}/${archive}" -o "${tmp_dir}/${archive}" \
    && curl --fail --silent --show-error --location "${src_base}/SHA256SUMS" -o "${tmp_dir}/SHA256SUMS"
}

target=$(detect_target)
archive="yundu-daemon-${target}.tar.gz"
release_base="${BASE_URL%/}/${VERSION}"

tmp_dir=$(mktemp -d)
trap 'rm -rf "$tmp_dir"' EXIT INT TERM

echo "正在下载 yundu (${target}, ${VERSION})..."
if ! download_pair "$release_base"; then
  if [ -n "$FALLBACK_BASE" ]; then
    echo "主下载地址暂不可用，正在切换备用 GitHub Releases 地址..." >&2
    download_pair "$FALLBACK_BASE"
  else
    exit 1
  fi
fi

expected=$(awk -v f="$archive" '$2 == f || $2 == "*" f {print $1; exit}' "${tmp_dir}/SHA256SUMS")
if [ -z "$expected" ]; then
  echo "SHA256SUMS 中未找到 ${archive} 的校验摘要，已中止安装。" >&2
  exit 1
fi

actual=$(sha256_file "${tmp_dir}/${archive}")
if [ "$actual" != "$expected" ]; then
  echo "SHA-256 校验失败！期望 ${expected}，实际 ${actual}，已中止安装。" >&2
  exit 1
fi

tar -xzf "${tmp_dir}/${archive}" -C "${tmp_dir}"
if [ -f "${tmp_dir}/yundu" ]; then
  extracted_bin="${tmp_dir}/yundu"
elif [ -f "${tmp_dir}/yundu-daemon" ]; then
  extracted_bin="${tmp_dir}/yundu-daemon"
else
  echo "归档中未找到 yundu 可执行文件，已中止安装。" >&2
  exit 1
fi

mkdir -p "${INSTALL_DIR}"
install -m 0755 "${extracted_bin}" "${INSTALL_DIR}/yundu"
ln -sf "${INSTALL_DIR}/yundu" "${INSTALL_DIR}/yundu-daemon"

echo "已安装 yundu（含兼容别名 yundu-daemon）至 ${INSTALL_DIR}/yundu"
case ":${PATH:-}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo "提示：请将 ${INSTALL_DIR} 加入 PATH，例如："
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
if [ "$(uname -s)" = "Darwin" ]; then
  echo "提示：如 macOS 首次拦截未公证二进制，可执行：xattr -d com.apple.quarantine \"${INSTALL_DIR}/yundu\""
fi
echo "接下来请运行：yundu auth login && yundu doctor"

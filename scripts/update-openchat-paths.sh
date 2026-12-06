#!/usr/bin/env bash
set -euo pipefail

# Rebuild only the path-index block in OPENCHAT.md. The inventory comes from
# Git's tracked/untracked view, so build caches and ignored logs are excluded.
# File contents, especially .env.local, are never read or printed.
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
DOC="$ROOT/OPENCHAT.md"
CHECK=0
if [[ "${1:-}" == "--check" ]]; then
  CHECK=1
elif [[ "${1:-}" != "" ]]; then
  printf 'usage: %s [--check]\n' "$0" >&2
  exit 2
fi

TMP=$(mktemp "${TMPDIR:-/tmp}/openchat-paths.XXXXXX")
OUT=$(mktemp "${TMPDIR:-/tmp}/openchat-doc.XXXXXX")
trap 'rm -f "$TMP" "$OUT"' EXIT

cd "$ROOT"

git -c core.quotePath=false ls-files --cached --others --exclude-standard | LC_ALL=C sort -u | while IFS= read -r path; do
  [[ -f "$path" ]] || continue
  case "/$path/" in
    */target/*|*/build/*|*/.dart_tool/*|*/.gradle/*|*/log/*|*/logs/*|*/cache/*|*/caches/*) continue ;;
  esac
  case "$path" in
    *.log|*.key|*.pem|*.crt|*.pfx|*.p12|*.jks|*.keystore|*.db|*.sqlite|*.sqlite3) continue ;;
  esac
  case "$path" in
    .env.local|dist/*) continue ;;
    *.png|*.jpg|*.jpeg|*.webp|*.gif|*.svg) tag='图像资源' ;;
    *.md|*.markdown) tag='项目文档' ;;
    *.sh|*.ps1|*.py) tag='工程脚本' ;;
    *.toml|*.yaml|*.yml|*.json|*.xml|*.properties|*.kts|*.gradle|*.pro) tag='配置或构建元数据' ;;
    *) tag='源码或工程配套文件' ;;
  esac
  printf '[%s](<%s>) | %s\n' "$path" "$path" "$tag"
done > "$TMP"

awk -v list="$TMP" '
  /<!-- paths:begin -->/ {
    print
    while ((getline line < list) > 0) print "- " line
    close(list)
    inside=1
    next
  }
  /<!-- paths:end -->/ { inside=0; print; next }
  !inside { print }
' "$DOC" > "$OUT"

if (( CHECK )); then
  if cmp -s "$DOC" "$OUT"; then
    printf 'OPENCHAT.md path index is up to date\n'
  else
    printf 'OPENCHAT.md path index is stale; run scripts/update-openchat-paths.sh\n' >&2
    exit 1
  fi
else
  cp "$OUT" "$DOC"
  printf 'updated OPENCHAT.md path index\n'
fi

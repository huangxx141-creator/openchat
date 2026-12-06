#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

# Regenerate the compact notice bundle from the current lockfile and the
# target-specific Cargo resolution. No license text is copied from memory.
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../../.." && pwd)
case "${1:-android}" in
  android)
    platform=Android
    targets=(aarch64-linux-android armv7-linux-androideabi x86_64-linux-android)
    ASSET_DIR="$ROOT/apps/openchat_android/src/main/assets" ;;
  ios)
    platform=iOS
    targets=(aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios)
    ASSET_DIR="$ROOT/apps/openchat_ios/Resources" ;;
  *) echo 'usage: generate_third_party_notices.sh [android|ios]' >&2; exit 2 ;;
esac
OUT="$ASSET_DIR/THIRD_PARTY_NOTICES.txt"
LICENSE_MANIFEST="$ROOT/third_party/licenses/manifest.tsv"
cd "$ROOT"

command -v cargo >/dev/null || { echo "cargo is required" >&2; exit 1; }
command -v jq >/dev/null || { echo "jq is required" >&2; exit 1; }
command -v shasum >/dev/null || { echo "shasum is required" >&2; exit 1; }
[ -f "$LICENSE_MANIFEST" ] || { echo "Missing authoritative license manifest: $LICENSE_MANIFEST" >&2; exit 1; }

tmp=$(mktemp -d "${TMPDIR:-/tmp}/openchat-notices.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$ASSET_DIR"

if ! cargo metadata --format-version 1 --locked >"$tmp/metadata.json" 2>"$tmp/metadata.stderr"; then
  cat "$tmp/metadata.stderr" >&2
  echo "ERROR: cargo metadata failed; refusing to generate an incomplete notice." >&2
  exit 1
fi

for target in "${targets[@]}"; do
  if ! cargo tree --locked --target "$target" -p weiyi-ffi -e normal,build --prefix none \
    >"$tmp/tree-$target.txt" 2>"$tmp/tree-$target.stderr"; then
    cat "$tmp/tree-$target.stderr" >&2
    echo "ERROR: cargo tree failed for $target; refusing to generate an incomplete notice." >&2
    exit 1
  fi
done

# The tree is the authority for the target package set. Strip the tree shape,
# proc-macro marker, and local source paths, then keep each name/version once.
cat "$tmp"/tree-*.txt \
  | awk '$1 ~ /^[A-Za-z0-9_.+:-]+$/ && $2 ~ /^v/ {print $1 "\t" substr($2,2)}' \
  | sort -u >"$tmp/deps.tsv"

license_dir="$tmp/license-texts"
mkdir -p "$license_dir"
: >"$tmp/license-refs.tsv"
: >"$tmp/inventory.tsv"

while IFS=$'\t' read -r name version; do
  [ -n "$name" ] || continue
  row=$(jq -c --arg name "$name" --arg version "$version" '
    .packages[] | select(.name == $name and .version == $version) |
    [(.license // "UNSPECIFIED"), (.license_file // ""), .manifest_path]
  ' "$tmp/metadata.json" 2>/dev/null | head -n 1 || true)
  if [ -z "$row" ]; then
    echo "ERROR: metadata has no record for resolved package $name $version; refusing to generate a partial notice." >&2
    exit 1
  fi
  declared=$(jq -r '.[0]' <<<"$row")
  license_file=$(jq -r '.[1]' <<<"$row")
  manifest=$(jq -r '.[2]' <<<"$row")
  package_dir=$(dirname -- "$manifest")

  files="$tmp/files.list"
  : >"$files"
  if [ -n "$license_file" ] && [ -f "$package_dir/$license_file" ]; then
    printf '%s\n' "$package_dir/$license_file" >>"$files"
  fi
  if [ -d "$package_dir" ]; then
    find "$package_dir" -maxdepth 1 -type f \( \
      -iname 'license' -o -iname 'license.*' -o -iname 'license-*' \
      -o -iname 'copying' -o -iname 'copying.*' -o -iname 'copying-*' \
      -o -iname 'notice' -o -iname 'notice.*' -o -iname 'notice-*' \
      -o -iname 'copyright' -o -iname 'copyright.*' -o -iname 'copyright-*' -o -iname 'copyright*' \
    \) -print 2>/dev/null | sort -u >>"$files"
  fi
  # These two vendored sources are not package-root files, but they are part
  # of the Android runtime build and must be represented explicitly.
  if [ "$name" = "libsqlite3-sys" ] && [ -f "$package_dir/sqlcipher/LICENSE" ]; then
    printf '%s\n' "$package_dir/sqlcipher/LICENSE" >>"$files"
  fi
  if [ "$name" = "openssl-src" ] && [ -f "$package_dir/openssl/LICENSE.txt" ]; then
    printf '%s\n' "$package_dir/openssl/LICENSE.txt" >>"$files"
  fi
  source_url="https://crates.io/api/v1/crates/$name/$version/download"
  upstream_url=$(jq -r '.[0] // ""' <<<"$(jq -c --arg name "$name" --arg version "$version" '.packages[] | select(.name == $name and .version == $version) | [.repository // ""]' "$tmp/metadata.json")" 2>/dev/null || true)
  override=$(awk -F '\t' -v n="$name" -v v="$version" '$1 == n && $2 == v {print; exit}' "$LICENSE_MANIFEST")
  if [ -n "$override" ]; then
    IFS=$'\t' read -r _ _ override_paths override_source override_upstream <<<"$override"
    [ -n "$override_source" ] && source_url="$override_source"
    [ -n "$override_upstream" ] && upstream_url="$override_upstream"
    : >"$files"
    IFS=',' read -r -a override_files <<<"$override_paths"
    for override_file in "${override_files[@]}"; do
      case "$override_file" in
        third_party/*) license_path="$ROOT/$override_file" ;;
        LICENSE) license_path="$ROOT/LICENSE" ;;
        *) license_path="$ROOT/$override_file" ;;
      esac
      [ -f "$license_path" ] || { echo "ERROR: license manifest points to missing file: $override_file" >&2; exit 1; }
      printf '%s\n' "$license_path" >>"$files"
    done
  elif [[ "$name" == weiyi-* ]] && [ -f "$ROOT/LICENSE" ]; then
    # Workspace crates inherit the repository license; keep the package's SPDX
    # declaration in the inventory while using the actual checked-in text.
    source_url="project source tree: LICENSE"
    upstream_url=""
    : >"$files"
    printf '%s\n' "$ROOT/LICENSE" >>"$files"
  fi
  [ -s "$files" ] || { echo "ERROR: no authoritative license text for $name $version; refusing to generate a partial notice." >&2; exit 1; }
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$version" "$declared" "$package_dir" "$source_url" "$upstream_url" >"$tmp/inventory.current"
  cat "$tmp/inventory.current" >>"$tmp/inventory.tsv"
  while IFS= read -r license_path; do
    [ -f "$license_path" ] || continue
    # Normalize CRLF from upstream archives so hashes and output stay stable
    # across host platforms.
    hash=$(tr -d '\r' <"$license_path" | shasum -a 256 | awk '{print $1}')
    if [ ! -f "$license_dir/$hash.txt" ]; then
      tr -d '\r' <"$license_path" >"$license_dir/$hash.txt"
    fi
    if [[ "$license_path" == "$package_dir"/* ]]; then
      relative_path=${license_path#"$package_dir"/}
    elif [[ "$license_path" == "$ROOT"/* ]]; then
      relative_path="bundled:${license_path#"$ROOT"/}"
    else
      relative_path="$license_path"
    fi
    printf '%s\t%s\t%s\t%s\n' "$hash" "$name" "$version" "$relative_path" >>"$tmp/license-refs.tsv"
  done <"$files"
done <"$tmp/deps.tsv"

{
  printf '%s\n' \
    "OpenChat $platform internal-test third-party notices" \
    '====================================================' \
    '' \
    'Generated by apps/openchat_android/scripts/generate_third_party_notices.sh.' \
    "Scope: the union of cargo tree --locked for ${targets[0]}," \
    "       ${targets[1]}, and ${targets[2]} (normal + build)." \
    'Inputs: Cargo.lock, cargo metadata, locally cached package source trees,' \
    '        and third_party/licenses/manifest.tsv for authoritative fallbacks.' \
    'Generation is fail-closed: every resolved package must have license text.' \
    ''
  printf '%s\n' 'Project license:' '- repository root LICENSE (MIT), included separately in the source tree.' ''
  printf '%s\n' \
    'Embedded native license notes:' \
    '- libsqlite3-sys bundles SQLCipher; its embedded sqlcipher/LICENSE text is included below.' \
    '- openssl-src builds OpenSSL; its embedded openssl/LICENSE.txt text is included below.' \
    ''
  printf '%s\n' 'Resolved target packages:'
  while IFS=$'\t' read -r name version declared package_dir source_url upstream_url; do
    [ -n "$name" ] || continue
    printf '%s\n' "- $name $version — declared license: $declared"
  done <"$tmp/inventory.tsv"
  printf '\n%s\n' 'Source acquisition channels:'
  while IFS=$'\t' read -r name version declared package_dir source_url upstream_url; do
    [ -n "$name" ] || continue
    if [ -n "$upstream_url" ]; then
      printf '%s\n' "- $name $version — source archive: $source_url; upstream: $upstream_url"
    else
      printf '%s\n' "- $name $version — source archive: $source_url"
    fi
  done <"$tmp/inventory.tsv"
  printf '\n%s\n' 'License and notice texts:'
  if [ ! -s "$tmp/license-refs.tsv" ]; then
    printf '%s\n' '- No package LICENSE/COPYING/NOTICE text was available locally.'
  else
    cut -f1 "$tmp/license-refs.tsv" | sort -u | while IFS= read -r hash; do
      [ -n "$hash" ] || continue
      printf '\n### License text %s\n' "$hash"
      awk -F '\t' -v hash="$hash" '$1 == hash {printf "- %s %s (%s)\n", $2, $3, $4}' "$tmp/license-refs.tsv" | sort -u
      printf '\n'
      cat "$license_dir/$hash.txt"
      printf '\n'
    done
  fi
} >"$OUT"

printf 'Wrote %s (%s bytes)\n' "$OUT" "$(wc -c <"$OUT" | tr -d ' ')"

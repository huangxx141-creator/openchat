#!/usr/bin/env bash
set -euo pipefail

# This check is intentionally for a clean checkout. It catches documentation
# that only works in a developer's ignored dist/ or build/ directories.
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if [[ -n "$(git status --porcelain)" ]]; then
  echo "error: checkout is not clean" >&2
  git status --short >&2
  exit 1
fi

if git ls-files | grep -Ev '(^|/)\.env\.local\.example$' | grep -E '(^|/)(\.env(\..*)?|.*\.(apk|aab|ipa|xcarchive|xcresult|mobileprovision|p12|so|a|dylib|db|sqlite|jks|keystore|pem|key|crt))$'; then
  echo "error: forbidden generated or secret artifact is tracked" >&2
  exit 1
fi

python3 - <<'PY'
import pathlib, re, subprocess, sys

root = pathlib.Path(".").resolve()
md_files = subprocess.check_output(
    ["git", "-c", "core.quotePath=false", "ls-files", "--", "*.md"],
    text=True,
).splitlines()
link_re = re.compile(r'!?\[([^\]]*)\]\((<[^>]+>|[^)\s]+)(?:\s+"[^"]*")?\)')
errors = []

for md in md_files:
    p = root / md
    if not p.is_file():
        continue
    in_fence = None
    fence_start = 0
    for lineno, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
        stripped = line.lstrip()
        m_fence = re.match(r'^(`{3,}|~{3,})', stripped)
        if m_fence:
            marker = m_fence.group(1)
            if in_fence is None:
                in_fence = (marker[0], len(marker))
                fence_start = lineno
            elif marker[0] == in_fence[0] and len(marker) >= in_fence[1] and re.match(
                r'^' + re.escape(marker[0]) + r'{' + str(in_fence[1]) + r',}\s*$', stripped
            ):
                in_fence = None
            continue
        if in_fence is not None:
            continue
        clean = re.sub(r'`[^`]+`', '', line)
        for m in link_re.finditer(clean):
            raw_target = m.group(2)
            if raw_target.startswith("<") and raw_target.endswith(">"):
                raw_target = raw_target[1:-1]
            if re.match(r'^[a-zA-Z][a-zA-Z0-9+.-]*:', raw_target):
                continue
            path_part, _, _ = raw_target.partition("#")
            target_path = p if not path_part else (p.parent / path_part).resolve()
            try:
                rel_target = target_path.relative_to(root)
            except ValueError:
                errors.append(f"{md}:{lineno}: relative link escapes repository root: {raw_target}")
                continue
            if not target_path.exists():
                errors.append(f"{md}:{lineno}: broken relative link (missing target): {raw_target}")
                continue
            if subprocess.call(["git", "check-ignore", "-q", str(rel_target)]) == 0:
                errors.append(f"{md}:{lineno}: relative link points to gitignored path ({rel_target}): {raw_target}")
    if in_fence is not None:
        errors.append(f"{md}:{fence_start}: unclosed fenced code block")

if errors:
    for err in errors:
        print(f"error: {err}", file=sys.stderr)
    sys.exit(1)
PY

if git grep -n -I -E '(/Users/|/Volumes/|[A-Za-z]:\\Users\\|(^|[^0-9])10\.[0-9]{1,3}(\.[0-9]{1,3}){2}([^0-9]|$)|(^|[^0-9])192\.168\.[0-9]{1,3}\.[0-9]{1,3}([^0-9]|$))' -- ':!Cargo.lock' ':!scripts/check-clean-clone.sh'; then
  echo "error: private host path or RFC1918 address appears in tracked text" >&2
  exit 1
fi

bash scripts/update-openchat-paths.sh --check
echo "clean clone checks passed"

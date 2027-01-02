#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
src_root="$repo_root/skills"
bundle_root="$repo_root/plugins/uc-autonomous-login/skills"

if [[ ! -d "$src_root" ]]; then
  echo "missing canonical skills directory: $src_root" >&2
  exit 1
fi

mkdir -p "$bundle_root"

count=0
for src_dir in "$src_root"/*/; do
  skill="$(basename "$src_dir")"
  src="$src_dir/SKILL.md"
  if [[ ! -f "$src" ]]; then
    continue
  fi
  mkdir -p "$bundle_root/$skill"
  cp "$src" "$bundle_root/$skill/SKILL.md"
  count=$((count + 1))
done

for dst_dir in "$bundle_root"/*/; do
  skill="$(basename "$dst_dir")"
  if [[ ! -f "$src_root/$skill/SKILL.md" ]]; then
    rm -rf "$dst_dir"
    echo "removed stale bundle skill: $skill"
  fi
done

echo "synced $count skills into $bundle_root"

#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
src_root="$repo_root/skills"
bundle_root="$repo_root/plugins/uc-autonomous-login/skills"

skills=(
  autonomous-multi-target-route-synthesis
  autonomous-capability-audit
  autonomous-challenge-forge
  autonomous-self-healing-route
  autonomous-identity-egress-lattice
  autonomous-capture-learning-loop
  autonomous-objective-navigator
  autonomous-bulk-scheduler
  autonomous-evidence-delivery
  autonomous-credential-intake
  autonomous-full-login-route
  autonomous-rea-full-capture
  autonomous-reinforcement-learning
  autonomous-captcha-extension-forge
)

for skill in "${skills[@]}"; do
  src="$src_root/$skill/SKILL.md"
  dst_dir="$bundle_root/$skill"
  if [[ ! -f "$src" ]]; then
    echo "missing canonical skill: $src" >&2
    exit 1
  fi
  mkdir -p "$dst_dir"
  cp "$src" "$dst_dir/SKILL.md"
done

echo "synced ${#skills[@]} skills into $bundle_root"

#!/usr/bin/env bash
# Build dev shell $SHELL_NAME, taking tools from the cache directory first.
# Unless the cache was an exact match, write a new one to be saved.
#
# The directory is an ordinary Nix binary cache holding every tool that
# cache.nixos.org does not serve: the Rust toolchain, Charon and Aeneas. Nix
# asks it path by path, so a missing entry costs one rebuild, not all of them.
set -euo pipefail

cache="$HOME/.cache/verimap-tools"
profile="$RUNNER_TEMP/verimap-shell"
options=(--accept-flake-config --fallback --no-update-lock-file)
if [[ -f "$cache/nix-cache-info" ]]; then
  # trusted: these paths carry no signature that Nix knows.
  options+=(--extra-substituters "file://$cache?trusted=true&priority=10")
fi

# Fails if flake.lock does not match flake.nix instead of re-locking.
nix develop "${options[@]}" --profile "$profile" ".#$SHELL_NAME" --command true

if [[ "${CACHE_HIT:-}" == true ]]; then
  # `ultimate` marks paths built on this machine.
  rebuilt="$(nix path-info --recursive --json --json-format 1 "$profile" \
    | jq -r 'to_entries[] | select(.value.ultimate) | .key')"
  if [[ -n "$rebuilt" ]]; then
    echo "::warning::The tool cache for '$SHELL_NAME' was restored but lacks $(wc -l <<< "$rebuilt") paths, so they were built again. Raise the version in its key (.github/actions/nix-shell/action.yml)."
    echo "$rebuilt"
  fi
  exit 0
fi

rm -rf "$cache"
# A binary cache only accepts a path after everything it refers to, so copy
# the whole closure and then drop what cache.nixos.org keeps for good.
nix copy --quiet --to "file://$cache?compression=zstd&parallel-compression=true" "$profile"
nix path-info --recursive --sigs "$profile" \
  | awk '/cache\.nixos\.org-1:/ { print substr($1, 12, 32) }' \
  | while read -r hash; do
    rm -f "$cache/$(sed -n 's/^URL: //p' "$cache/$hash.narinfo")" "$cache/$hash.narinfo"
  done
du -sh "$cache"

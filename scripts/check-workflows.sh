#!/usr/bin/env bash
# Finds mistakes in this repo's workflows, and in the one that the sample starter brings along.
# GitHub never runs the sample's workflow here, so nothing else would notice a mistake in it.
# Use: bash scripts/check-workflows.sh
# Linux x86_64 downloads actionlint. Elsewhere, install actionlint first.
set -euo pipefail
cd "$(dirname "$0")/.."

version=1.7.12
sha256=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8

if [ "$(uname -sm)" = 'Linux x86_64' ]; then
  folder=$(mktemp -d)
  trap 'rm -rf "$folder"' EXIT
  curl -fsSL --proto '=https' --retry 5 --retry-all-errors -o "$folder/actionlint.tar.gz" \
    "https://github.com/rhysd/actionlint/releases/download/v$version/actionlint_${version}_linux_amd64.tar.gz"
  echo "$sha256  $folder/actionlint.tar.gz" | sha256sum --check --quiet
  tar -xzf "$folder/actionlint.tar.gz" -C "$folder" actionlint
  PATH="$folder:$PATH"
fi
actionlint .github/workflows/*.yml starter_template/.starterbase/tests/workflow.yml
echo 'The workflow files are fine.'

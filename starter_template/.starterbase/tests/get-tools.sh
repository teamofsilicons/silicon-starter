#!/usr/bin/env bash
# Puts the exact starter and silicon (Stemcell) that the tests on GitHub use into a folder.
# Use: bash .starterbase/tests/get-tools.sh FOLDER
#
# To test with a newer release, change its version and checksum here. The checksum is in the
# SHA256SUMS file of that release.
set -euo pipefail

starter_version=v0.5.0
starter_sha256=e48ff69cd40ee532878d01a953192caeceddf61508992057c8f8c79f34d36e10
stemcell_version=v8.0.8
stemcell_sha256=d9186968fdbc3d21b896883958a42e3d6cc5f4e91f816da1cf69679cb7d6531f

[ $# = 1 ] || { echo 'Use: bash .starterbase/tests/get-tools.sh FOLDER' >&2; exit 2; }
if [ "$(uname -sm)" != 'Linux x86_64' ]; then
  echo 'These builds run on Linux x86_64 only. Here, install starter and silicon yourself.' >&2
  exit 1
fi

folder=$1
download=$(mktemp -d)
trap 'rm -rf "$download"' EXIT
mkdir -p "$folder"

# get REPOSITORY VERSION ARCHIVE SHA256 PROGRAM: saves one program, if the checksum is right.
get() {
  curl -fsSL --proto '=https' --retry 5 --retry-all-errors -o "$download/$3" \
    "https://github.com/teamofsilicons/$1/releases/download/$2/$3"
  echo "$4  $download/$3" | sha256sum --check --quiet
  tar -xzOf "$download/$3" "$5" > "$folder/${5##*/}"
  chmod 755 "$folder/${5##*/}"
}

get silicon-starter "$starter_version" starter-x86_64-unknown-linux-musl.tar.gz "$starter_sha256" starter
get silicon-stemcell "$stemcell_version" silicon-x86_64-unknown-linux-gnu.tar.gz "$stemcell_sha256" bin/silicon

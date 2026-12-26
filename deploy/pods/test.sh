#!/usr/bin/env bash
# All backend tests against a finished image: deploy/pods/test.sh IMAGE
# It ends with 0 only if every one of them passed. Needs Docker and git.
set -euo pipefail
cd "$(dirname "$0")"
image="${1:?Name the image: deploy/pods/test.sh IMAGE}"
docker image inspect "$image" >/dev/null

echo "== Two copies, and every call of the API"
./two-copies.sh "$image"
echo "== The former server and the new one"
./old-and-new.sh "$image"
echo "All backend tests pass."

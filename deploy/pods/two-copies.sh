#!/usr/bin/env bash
# Proves that any copy of the API can stop at any moment and nobody loses anything.
# Builds the image, starts Postgres, a test bucket and two copies with a read-only disk, and removes all of it again.
# Needs Docker and git. `two-copies.sh IMAGE` uses an image that is there already, POSTGRES=image another Postgres.
set -euo pipefail
cd "$(dirname "$0")/../.."

id="silicon-starter-pods-$$"
finished="${1:-}"
image="${finished:-$id}"
work="$(mktemp -d)"
clean() {
  docker rm -fv "$id"-{postgres,files,test,copy-1,copy-2,beside-1,beside-2} >/dev/null 2>&1 || true
  docker network rm "$id" >/dev/null 2>&1 || true
  [ -n "$finished" ] || docker image rm -f "$image" >/dev/null 2>&1 || true
  rm -rf "$work"
}
failed() {
  echo "FAILED. The last lines of both copies:"
  for n in 1 2; do docker logs --tail 15 "$id-copy-$n" 2>&1 | cut -c1-300 || true; done
}
trap 'code=$?; [ "$code" = 0 ] || failed; clean; exit "$code"' EXIT

if [ -z "$finished" ]; then
  docker build -q -t "$image" . >/dev/null
fi

docker network create "$id" >/dev/null
docker run -d --name "$id-postgres" --network "$id" --network-alias postgres -e POSTGRES_PASSWORD=test "${POSTGRES:-postgres:18-alpine}" >/dev/null
docker run -d --name "$id-files" --network "$id" --network-alias files \
  -e COM_ADOBE_TESTING_S3MOCK_STORE_INITIAL_BUCKETS=starter-files -e initialBuckets=starter-files adobe/s3mock >/dev/null
docker run -d --name "$id-test" --network "$id" python:3-alpine sleep 3600 >/dev/null

# A starter with an umlaut in a file name, a program and a deleted file in its history.
(
  mkdir "$work/garden" && cd "$work/garden"
  git init -q -b main && git config user.name Test && git config user.email test@example.com
  mkdir notes && echo "# Grüße 🌱" >"notes/ü.md" && echo old >gone.txt
  printf 'silicon:\n  id: si:garden\nisi: {}\naccess: {}\nflow: []\n' >silicon.yaml
  git add -A && git commit -qm first
  git rm -q gone.txt && printf '#!/bin/sh\necho hi\n' >run.sh && chmod +x run.sh && git add -A && git commit -qm second
  git bundle create -q "$work/garden.bundle" HEAD main && git rev-parse HEAD >"$work/garden.commit"
)
docker exec "$id-test" mkdir /work
for file in "$work"/garden.{bundle,commit} deploy/pods/two-copies/{check,calls}.py crates/api/src/lib.rs; do docker cp -q "$file" "$id-test:/work/"; done
check() { docker exec "$id-test" python /work/check.py "$@"; }

settings=(
  -e STARTER_DATABASE_URL=postgres://postgres:test@postgres:5432/postgres
  -e STARTER_FILES_BUCKET=starter-files -e STARTER_FILES_PATH_STYLE=true -e AWS_ENDPOINT_URL_S3=http://files:9090
  -e AWS_REGION=us-east-1 -e AWS_ACCESS_KEY_ID=test -e AWS_SECRET_ACCESS_KEY=test
  -e STARTER_AUTH_ENCRYPTION_KEY="$(printf '07%.0s' $(seq 32))"
  -e STARTER_ACCOUNTS_APP_SECRET=test -e STARTER_ACCOUNTS_WEBHOOK_SECRET=webhook-test
  -e SILICON_STARTER_URL=http://127.0.0.1:5173
  -e SILICON_ACCOUNTS_BACKEND_URL=http://127.0.0.1:9100 -e SILICON_BRIEFCASE_BACKEND_URL=http://127.0.0.1:9100
)
# shellcheck disable=SC2054 # the comma belongs to the option
box=(--read-only --tmpfs /tmp:size=64m,mode=1777 --cap-drop ALL --security-opt no-new-privileges --memory 512m)

# Each copy lives beside its own stand-in for Accounts and Briefcase, which holds their shared address.
beside() {
  docker create --name "$id-beside-$1" --network "$id" --network-alias "copy-$1" python:3-alpine python /neighbours.py >/dev/null
  docker cp -q deploy/pods/two-copies/neighbours.py "$id-beside-$1:/neighbours.py"
  docker start "$id-beside-$1" >/dev/null
}
copy() { docker run -d --name "$id-copy-$1" --network "container:$id-beside-$1" "${box[@]}" "${settings[@]}" "$image" serve >/dev/null; }

for _ in $(seq 120); do docker exec "$id-postgres" pg_isready -q -h 127.0.0.1 -U postgres && break; sleep 0.5; done
# The test bucket needs a few seconds to start, and longer on a busy computer.
for _ in $(seq 120); do
  docker exec "$id-test" python -c 'import http.client as h; c = h.HTTPConnection("files", 9090, timeout=5); c.request("GET", "/"); c.getresponse()' 2>/dev/null && break
  sleep 0.5
done
echo "Tables"
for _ in 1 2; do docker run --rm --network "$id" "${box[@]}" "${settings[@]}" "$image" migrate; done
echo "  ok   migrate can run twice"

beside 1; beside 2; copy 1; copy 2
echo "Two copies with a read-only disk, user $(docker inspect -f '{{.Config.User}}' "$image")"
check health 200
echo "Size: image $(docker image inspect -f '{{.Size}}' "$image" | awk '{printf "%.0f MB", $1/1000000}'), idle memory $(docker stats --no-stream --format '{{.MemUsage}}' "$id-copy-1" | cut -d/ -f1)"

echo "1. What copy 1 saves, copy 2 can read at once"
check shared
echo "2. Live messages: left out, Starter has none"
echo "3. Timed work: left out, Starter has none"

echo "4. Copy 1 is stopped while people work"
docker exec -d "$id-test" python /work/check.py load
sleep 3
docker exec "$id-test" sh -c 'python -c "import time; print(time.time())" >/work/stopped'
begin=$(date +%s)
docker kill -s TERM "$id-copy-1" >/dev/null
code=$(docker wait "$id-copy-1")
took=$(($(date +%s) - begin))
[ "$code" = 0 ] && [ "$took" -le 26 ] || { echo "copy 1 ended with $code after $took s"; exit 1; }
echo "  ok   copy 1 ended by itself after $took s"
for _ in $(seq 60); do docker exec "$id-test" test -f /work/load.json && break; sleep 0.5; done
check loaded

echo "5. Both start again with nothing kept"
docker rm -fv "$id-copy-1" >/dev/null && copy 1
check health 200
check remember
docker rm -fv "$id-copy-1" "$id-copy-2" >/dev/null
copy 1; copy 2
check health 200
check same

echo "The database stops answering for a moment"
docker pause "$id-postgres" >/dev/null
check health 503
docker unpause "$id-postgres" >/dev/null
check health 200
if docker logs "$id-copy-1" 2>&1 | grep -v '^{' | head -n 5 | grep .; then echo "a log line is not JSON"; exit 1; fi
if docker logs "$id-copy-1" 2>&1 | grep -E 'sat_|sar_|slt_|sac_|sap_'; then echo "a token is in the log"; exit 1; fi
echo "Every call of the API, half of them on each copy"
docker exec "$id-test" python /work/calls.py
echo "All points pass."

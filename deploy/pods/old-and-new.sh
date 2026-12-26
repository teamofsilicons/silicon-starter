#!/usr/bin/env bash
# Proves that nothing changes for people when the data moves: the former server and the new one get the same made-up
# data, and every answer must be the same, byte for byte. Everything it starts is removed again.
# Needs Docker and git. `old-and-new.sh IMAGE` uses an image of the new server that is there already, OLD=folder the
# source of the former one; without it, git takes it from the last commit before the change.
set -euo pipefail
cd "$(dirname "$0")/../.."

former=10b4a28b75cfb9f8f2c44b81f302a9c7ce238846
id="silicon-starter-compare-$$"
finished="${1:-}"
image="${finished:-$id-new}"
work="$(mktemp -d)"
clean() {
  docker rm -fv "$id"-{postgres,files,test,old,copy-1,copy-2,beside-1,beside-2} >/dev/null 2>&1 || true
  docker volume rm "$id" >/dev/null 2>&1 || true
  docker network rm "$id" >/dev/null 2>&1 || true
  docker image rm -f "$id-old" >/dev/null 2>&1 || true
  [ -n "$finished" ] || docker image rm -f "$image" >/dev/null 2>&1 || true
  rm -rf "$work"
}
failed() {
  echo "FAILED. The last lines of each server:"
  for n in old copy-1 copy-2; do docker logs --tail 15 "$id-$n" 2>&1 | cut -c1-300 || true; done
}
# shellcheck disable=SC2154 # set in the trap itself
trap 'code=$?; [ "$code" = 0 ] || failed; clean; exit "$code"' EXIT

mkdir "$work/old"
if [ -n "${OLD:-}" ]; then cp -R "$OLD"/{Cargo.toml,Cargo.lock,crates} "$work/old/"
else
  # A checkout with only the newest commit does not have it.
  git cat-file -e "$former" 2>/dev/null || git fetch -q --depth 1 https://github.com/teamofsilicons/silicon-starter.git "$former"
  git archive "$former" Cargo.toml Cargo.lock crates | tar -x -C "$work/old"
fi
docker build -q -t "$id-old" -f Dockerfile "$work/old" >/dev/null
[ -n "$finished" ] || docker build -q -t "$image" . >/dev/null

docker network create "$id" >/dev/null
docker volume create "$id" >/dev/null
docker run -d --name "$id-postgres" --network "$id" --network-alias postgres -e POSTGRES_PASSWORD=test "${POSTGRES:-postgres:18-alpine}" >/dev/null
docker run -d --name "$id-files" --network "$id" --network-alias files \
  -e COM_ADOBE_TESTING_S3MOCK_STORE_INITIAL_BUCKETS=starter-files -e initialBuckets=starter-files adobe/s3mock >/dev/null
docker run -d --name "$id-test" --network "$id" python:3-alpine sleep 3600 >/dev/null

# Two starters: a small one and one close to the largest that a push allows. Random bytes do not compress.
make() (
  mkdir "$work/$1" && cd "$work/$1"
  git init -q -b main && git config user.name Test && git config user.email test@example.com
  mkdir notes && echo "# Grüße 🌱" >"notes/ü.md"
  printf 'silicon:\n  id: si:x\nisi: {}\naccess: {}\nflow: []\n' >silicon.yaml
  for i in $(seq "$2"); do head -c 60000 /dev/urandom >"blob-$i"; ln -sf silicon.yaml link; git add -A; git commit -qm "c $i"; done
  git bundle create -q "$work/$1.bundle" HEAD main && git rev-parse HEAD >"$work/$1.commit"
)
make a-small 1
make b-large 20
docker exec "$id-test" mkdir /work
for file in "$work"/*.{bundle,commit} deploy/pods/two-copies/{check,old_and_new}.py; do docker cp -q "$file" "$id-test:/work/"; done
compare() { docker exec "$id-test" python /work/old_and_new.py "$@"; }

common=(
  -e STARTER_AUTH_ENCRYPTION_KEY="$(printf '07%.0s' $(seq 32))" -e STARTER_ACCOUNTS_APP_SECRET=test
  -e STARTER_ACCOUNTS_WEBHOOK_SECRET=test -e SILICON_STARTER_URL=http://127.0.0.1:5173
  -e SILICON_ACCOUNTS_BACKEND_URL=http://127.0.0.1:9100 -e SILICON_BRIEFCASE_BACKEND_URL=http://127.0.0.1:9100
)
former_settings=(
  -e STARTER_DATABASE_URL=postgres://postgres:test@postgres:5432/former -e STARTER_AUTH_FILE=/data/sign-ins
  -e STARTER_FRONTEND_URL=http://127.0.0.1:5173 -e ACCOUNTS_URL=http://127.0.0.1:9100 -e BRIEFCASE_URL=http://127.0.0.1:9100
)
settings=(
  -e STARTER_DATABASE_URL=postgres://postgres:test@postgres:5432/new
  -e STARTER_FILES_BUCKET=starter-files -e STARTER_FILES_PATH_STYLE=true -e AWS_ENDPOINT_URL_S3=http://files:9090
  -e AWS_REGION=us-east-1 -e AWS_ACCESS_KEY_ID=test -e AWS_SECRET_ACCESS_KEY=test
)
# shellcheck disable=SC2054 # the comma belongs to the option
box=(--read-only --tmpfs /tmp:size=64m,mode=1777)

beside() {
  # The former server accepts only Briefcase's contract 4.
  docker create --name "$id-beside-$1" -e BRIEFCASE_CONTRACT=4.1.0 --network "$id" --network-alias "copy-$1" python:3-alpine python /neighbours.py >/dev/null
  docker cp -q deploy/pods/two-copies/neighbours.py "$id-beside-$1:/neighbours.py"
  docker start "$id-beside-$1" >/dev/null
}
for _ in $(seq 120); do docker exec "$id-postgres" pg_isready -q -h 127.0.0.1 -U postgres && break; sleep 0.5; done
# The test bucket needs a few seconds to start, and longer on a busy computer.
for _ in $(seq 120); do
  docker exec "$id-test" python -c 'import http.client as h; c = h.HTTPConnection("files", 9090, timeout=5); c.request("GET", "/"); c.getresponse()' 2>/dev/null && break
  sleep 0.5
done
docker exec "$id-postgres" psql -qU postgres -c 'CREATE DATABASE former' -c 'CREATE DATABASE new'
beside 1; beside 2

echo "The former server"
docker run --rm -v "$id:/data" --user 0 --entrypoint chown "$id-old" 65532 /data
docker run -d --name "$id-old" --network "container:$id-beside-1" -v "$id:/data" "${common[@]}" "${former_settings[@]}" "$id-old" >/dev/null
for _ in $(seq 60); do
  docker exec "$id-test" python -c 'import urllib.request as u; u.urlopen("http://copy-1:8080/healthz")' 2>/dev/null && break
  sleep 0.5
done
compare fill
compare before
# Not a clean stop, so that the newest records are still in the write-ahead log beside the SQLite file.
docker kill -s KILL "$id-old" >/dev/null
[ -z "${ONLY_OLD:-}" ] || exit 0

fingerprint() {
  docker run --rm -v "$id:/data:ro" --entrypoint sh "$id-old" -c 'cd /data && ls -l && sha256sum *'
  # pg_dump adds a random word to two lines.
  docker exec "$id-postgres" pg_dump -U postgres former | grep -v 'restrict' | sha256sum
}
fingerprint >"$work/before.txt"
echo "The move, twice"
docker run --rm --network "$id" "${box[@]}" "${common[@]}" "${settings[@]}" "$image" migrate
move() {
  docker run --rm --network "$id" "${box[@]}" -v "$id:/data:ro" "${common[@]}" "${settings[@]}" \
    -e STARTER_OLD_DATABASE_URL=postgres://postgres:test@postgres:5432/former -e STARTER_OLD_AUTH_FILE=/data/sign-ins \
    -e STARTER_OLD_ACCOUNTS_URL=http://127.0.0.1:9100 "$image" move-data
}
move
move | tail -n 1
fingerprint >"$work/after.txt"
diff "$work/before.txt" "$work/after.txt"
echo "  ok   the former data is unchanged"

echo "Two copies of the new server"
for n in 1 2; do
  docker run -d --name "$id-copy-$n" --network "container:$id-beside-$n" "${box[@]}" "${common[@]}" "${settings[@]}" "$image" serve >/dev/null
done
docker exec "$id-test" python /work/check.py health 200
compare after
if move >/dev/null 2>&1; then echo "move-data ran although the new server had started"; exit 1; fi
echo "  ok   move-data refuses once the new server has started"

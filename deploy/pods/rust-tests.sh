#!/usr/bin/env bash
# Runs `cargo test` with a Postgres of its own, and removes it again. Needs Docker.
# Example: deploy/pods/rust-tests.sh -p silicon-starter-api --locked
# The live database is Postgres 18. POSTGRES=image uses another one.
set -euo pipefail
name="silicon-starter-tests-$$-$RANDOM"
trap 'docker rm -fv "$name" >/dev/null 2>&1 || true' EXIT
docker run -d --name "$name" -e POSTGRES_PASSWORD=test -p 127.0.0.1::5432 \
  "${POSTGRES:-postgres:18-alpine}" -c max_connections=400 -c fsync=off >/dev/null
port=$(docker port "$name" 5432/tcp | head -n 1)
port=${port##*:}
# The image restarts Postgres once while it sets itself up; only the final one listens on TCP.
for _ in $(seq 60); do
  docker exec "$name" pg_isready -q -h 127.0.0.1 -U postgres && break
  sleep 0.5
done
export STARTER_TEST_DATABASE_URL="postgres://postgres:test@127.0.0.1:$port/postgres"
cargo test "$@"

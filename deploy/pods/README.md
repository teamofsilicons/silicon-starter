# Starter's API in pods

Last updated: 2026-12-29

## What this is

A **pod** is one running copy of a program in its own small box. Kubernetes starts more copies when there is much to do and stops them again. This folder shows that the [Starter API](../../crates/api/README.md) can run that way: any copy answers any request, and nobody notices when one stops.

It is live since 26 December 2026. The files of the server before it are still in [`deploy/ec2`](../ec2/README.md).

## How it works

- The image from the [`Dockerfile`](../../Dockerfile) holds one program with two commands: `serve` and `migrate`. It also holds `git`, which reads the files of a starter out of its bundle.
- Records are in Postgres, files in an S3 bucket. A copy keeps nothing: its disk is read-only except `/tmp`.
- `migrate` prepares the tables. It runs once before an update. The server never changes tables by itself.
- `/healthz` says that the program runs. `/readyz` says that its database answers.
- On `SIGTERM`, `/readyz` says 503, running requests are finished, and the program ends within 25 seconds.
- [`pod.yaml`](../pod.yaml) tells the infrastructure project what a copy needs.

| File | What it does |
| --- | --- |
| `test.sh` | Runs all tests against a finished image |
| `two-copies.sh` | Builds the image, starts two copies and checks that they work as one |
| `two-copies/check.py` | What it checks: sharing, stopping, starting again |
| `two-copies/calls.py` | Every call of the API: the normal case, without sign-in, with somebody else's sign-in, and with wrong input |
| `two-copies/neighbours.py` | Stands in for Accounts and Briefcase, so the test needs no sign-in |
| `rust-tests.sh` | Runs `cargo test` with a Postgres of its own |

## Run it on your computer

You need Docker and git. From the top folder of the repo:

```sh
docker build -t starter .
deploy/pods/test.sh starter
deploy/pods/rust-tests.sh -p silicon-starter-api --locked
```

The tests remove everything they started. On GitHub, [`pod.yml`](../../.github/workflows/pod.yml) runs the image tests for every pull request and every push to `staging`, and [`check.yml`](../../.github/workflows/check.yml) the Rust tests.

## What the test leaves out

- Live connections and timed work: Starter has neither.
- The real Accounts, Briefcase and Gemini.

## Things that surprise people

- Keep `STARTER_AUTH_ENCRYPTION_KEY` the same forever. With another one, nobody's sign-in can be read, and everybody has to sign in again.
- A sign-in counts only for the Accounts it came from. After a change of `SILICON_ACCOUNTS_BACKEND_URL` everybody has to sign in again.
- Times are saved as text. Postgres keeps six digits after the second, Starter shows up to nine.
- Files in the bucket are named by their checksum and never deleted, also when a newer bundle replaces them.
- A new API call without a case in `calls.py` makes the test fail. That is on purpose.
- `git` unpacks a bundle in `/tmp`: 3.2 MB for the largest one a push allows, for two requests at a time.
- In the test, each copy has its own stand-in for Accounts, because the server speaks plain HTTP only to its own computer.
- The table `data_move` and the three tables of the former server (`starter_accounts_state`, `starter_world_state`, `starter_state`) are not used any more. They stay until somebody decides to delete them.

# Starter's API in pods

Last updated: 2026-12-26

## What this is

A **pod** is one running copy of a program in its own small box. Kubernetes starts more copies when there is much to do and stops them again. This folder shows that the [Starter API](../../crates/api/README.md) can run that way: any copy answers any request, and nobody notices when one stops.

It is not live yet. The live server is still the one in [`deploy/ec2`](../ec2/README.md).

## How it works

- The image from the [`Dockerfile`](../../Dockerfile) holds one program with three commands: `serve`, `migrate` and `move-data`. It also holds `git`, which reads the files of a starter out of its bundle.
- Records are in Postgres, files in an S3 bucket. A copy keeps nothing: its disk is read-only except `/tmp`.
- `migrate` prepares the tables. It runs once before an update. The server never changes tables by itself.
- `/healthz` says that the program runs. `/readyz` says that its database answers.
- On `SIGTERM`, `/readyz` says 503, running requests are finished, and the program ends within 25 seconds.
- [`pod.yaml`](../pod.yaml) tells the infrastructure project what a copy needs.

| File | What it does |
| --- | --- |
| `test.sh` | Runs all tests against a finished image: the next one and `old-and-new.sh` |
| `two-copies.sh` | Builds the image, starts two copies and checks that they work as one |
| `two-copies/check.py` | What it checks: sharing, stopping, starting again |
| `two-copies/calls.py` | Every call of the API: the normal case, without sign-in, with somebody else's sign-in, and with wrong input |
| `two-copies/neighbours.py` | Stands in for Accounts and Briefcase, so the test needs no sign-in |
| `old-and-new.sh` | Gives the former server and the new one the same made-up data, moves it, and compares every answer byte for byte |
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

## Move the data of the former server

The former server kept its catalogue in one row in Postgres, and sign-ins and unfinished publications in two encrypted files on its disk. `move-data` copies all of it and changes nothing in the old place.

1. Run `migrate` on the new database.
2. Stop the former server, so that nothing changes any more.
3. Run `move-data` where it can read the two files. It needs the settings of the new server and these:

   | Name | What it is |
   | --- | --- |
   | `STARTER_OLD_DATABASE_URL` | The former database. It may be the same as the new one |
   | `STARTER_OLD_AUTH_FILE` | The former sign-in file. The file `<name>.features.sqlite` lies beside it |
   | `STARTER_OWNER_MIGRATION` | Only if the former server used it |
   | `STARTER_OLD_ACCOUNTS_URL` | Only if the former server used another Accounts than `https://backend.accounts.teamofsilicons.com` |

4. It compares every record and file with the original. It ends with "moved and compared", or with an error and nothing changed.
5. Start the new server.

What the command needs besides the settings:

- The user of the image, 65532, must be allowed to read the two files.
- It works on a copy of the SQLite file, so `TMPDIR` must name a folder with room for that file and its `-wal` file twice.
- It holds the whole catalogue in memory several times. Give it more memory than the server gets.

You can run it as often as you like before the new server starts for the first time, for example to practise while the former one still runs. After that it refuses, because it would overwrite newer data.

To practise with a copy of the real data:

- Copy the SQLite file with `sqlite3 <file> ".backup <copy>"`. A plain copy misses the newest records, which are in the `-wal` file beside it.
- Give the practice its own new database and bucket.
- **Without the real `STARTER_AUTH_ENCRYPTION_KEY`,** practise with the catalogue only: set `STARTER_OLD_AUTH_FILE` and `STARTER_OLD_FEATURES_FILE` to `none`, and use a made-up key. Sign-ins and unfinished publications need the real key, because `move-data` cannot open them otherwise.
- With the real key, all of it can be moved. Start the practice servers with another key and without the real `STARTER_ACCOUNTS_APP_SECRET`, so that they can use nobody's sign-in.

## Things that surprise people

- Keep `STARTER_AUTH_ENCRYPTION_KEY` the same as on the former server. With another one, nobody's sign-in can be read, and everybody has to sign in again.
- A sign-in counts only for the Accounts it came from. If `SILICON_ACCOUNTS_BACKEND_URL` is anything else than `https://backend.accounts.teamofsilicons.com`, everybody who came over from the former server has to sign in again.
- Times are saved as text. Postgres keeps six digits after the second, Starter shows up to nine.
- Files in the bucket are named by their checksum and never deleted, also when a newer bundle replaces them.
- A new API call without a case in `calls.py` makes the test fail. That is on purpose.
- `git` unpacks a bundle in `/tmp`: 3.2 MB for the largest one a push allows, for two requests at a time.
- In the test, each copy has its own stand-in for Accounts, because the server speaks plain HTTP only to its own computer.

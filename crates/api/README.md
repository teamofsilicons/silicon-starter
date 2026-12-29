# Starter API

Last updated: 2026-12-29

## What this is

The backend of Silicon Starter: the registry of starters, genes, ISIs and functions. It is a Rust server ([axum](https://docs.rs/axum)) and answers at `https://backend.starter.teamofsilicons.com`. The [website](../../frontend/README.md) and the [CLI](../cli/README.md) call it, and Silicon Accounts sends it account changes.

## How it works

1. `src/main.rs` has two commands: `serve` runs the server, `migrate` prepares the database.
2. `context_guard` in `src/auth_routes.rs` sees every request first. Except for the sign-in itself it checks the sign-in, checks that the request names the same account in `x-starter-context`, and refuses changes from any other website.
3. `src/auth.rs` finds the sign-in and renews it when needed. `src/accounts.rs` asks Accounts about an access token once and remembers the answer until Accounts says that the sign-in ended. Before every change it asks again. Requests without a sign-in can read public entries.
4. The handler reads and writes the shared records: starters in `src/lib.rs`, the other three kinds ("blocks") in `src/blocks.rs`.
5. Records are in PostgreSQL (`src/db.rs`, tables in `migrations/`), files in an S3 bucket (`src/objects.rs`).

No copy of the server keeps anything for itself, so several can run side by side. [The pod page](../../deploy/pods/README.md) shows how.

Publishing a public starter, or any block, also stores the file in Briefcase (`src/briefcase.rs`). Each step is written down first (`src/durable.rs`), so a retry with the same `Idempotency-Key` continues where it stopped. `src/authority.rs` asks Accounts for a proof for each Briefcase step. Briefcase never gets the user's sign-in.

`src/events.rs` hears from Accounts when a handle changes. It opens the connection itself, and what happened while no copy ran arrives later. This needs a stream subscription for Starter in Accounts. Until there is one, the webhook brings the same messages.

Other files: `src/files.rs` reads a starter's files from its Git bundle without running anything, `src/semantic.rs` ranks search results by meaning, and `src/seal.rs` encrypts saved sign-ins.

## Addresses it answers

[`openapi.json`](openapi.json) describes every call, and the server gives it out at `/v1/openapi.json`. A test compares it with the routes. `{id}` is a name such as `s.classic` or `g.creativity`.

| Address | What it does |
| --- | --- |
| `GET /healthz`, `/health` | Says `ok` when the program runs |
| `GET /readyz` | Says whether it can work: its database answers and it is not stopping |
| `GET /v1/search?q=` | Searches all four kinds |
| `GET`, `POST /v1/starters` | Lists or creates starters |
| `GET /v1/starters/{id}` | One starter. Add `/versions`, `/commits`, `/files` or `/discussions` for its parts |
| `GET /v1/starters/{id}/archive` | Downloads it as a Git bundle |
| `POST /v1/starters/{id}/push`, `/publish` | Uploads new commits, or releases a version. Owner only |
| `POST /v1/starters/{id}/star`, `/fork`, `/discussions` | Stars, copies or comments. Needs a sign-in. An account's star counts once |
| `GET`, `POST /v1/blocks` | Lists or publishes genes, ISIs and functions |
| `GET /v1/blocks/{id}` | One block. Add `/versions`, `/content` or `/download` |
| `/v1/auth/...` | Sign-in for the website and the CLI, switching accounts, and sign-out |
| `POST /v1/auth/upload` | Gives the browser a permission to publish one block straight to this server. It works once, for two minutes |
| `POST /v1/webhooks/accounts` | Signed messages from Accounts, for example when a handle changes |

- **Lists have pages:** `{"items": [...], "next": "50"}`. Ask again with `cursor=50`, until `next` is `null`. `limit` is 50 without it, and 100 at most.
- **Every error looks the same:** `{"error": {"code": "...", "message": "...", "hint": "..."}}`. `code` is for programs and stays the same.
- **The old addresses still work:** `/api/v1/...`, `/auth/...` and `/webhooks/accounts`. Installed programs up to 0.5 and the website use them. There a list comes as a whole. `src/addresses.rs` is the only place that knows them.

## Run and test

From the top folder of the repo:

```sh
deploy/pods/rust-tests.sh -p silicon-starter-api
cargo clippy -p silicon-starter-api --all-targets -- -D warnings
```

`rust-tests.sh` needs Docker: it starts a Postgres for the tests and removes it again. `deploy/pods/test.sh IMAGE` tests the finished image.

To run it by hand you need a Postgres and a bucket. Set the values marked "always" in [`.env.example`](../../.env.example), then:

```sh
cargo run -p silicon-starter-api -- migrate
cargo run -p silicon-starter-api -- serve
```

Without Starter's own identity in Accounts, nobody can sign in.

## Settings

All settings are environment variables. Every address is in `src/endpoints.rs`. It must be `https`, except on your own computer.

| Name | What it does |
| --- | --- |
| `STARTER_BIND` | Address and port to listen on. Default `0.0.0.0:8080` |
| `SILICON_STARTER_URL` | The website's address: the only site allowed to call it from a browser, and where people return after sign-in. Default `https://starter.teamofsilicons.com` |
| `SILICON_ACCOUNTS_BACKEND_URL` | Use another Accounts. The former name `ACCOUNTS_URL` alone stops the server with an error. Default `https://backend.accounts.teamofsilicons.com`. The sign-in page comes from its `/.well-known/openid-configuration` |
| `SILICON_BRIEFCASE_BACKEND_URL` | Use another Briefcase. Default `https://backend.briefcase.teamofsilicons.com` |
| `STARTER_DATABASE_URL` | PostgreSQL. Always needed |
| `STARTER_DATABASE_CONNECTIONS` | Most database connections of one copy. Default 5 |
| `STARTER_THREADS` | Threads for requests. Default 2 |
| `STARTER_FILES_BUCKET` | The S3 bucket for files. Always needed. Access comes from the AWS SDK's normal chain |
| `STARTER_FILES_PATH_STYLE` | `true` only for a test bucket on your own computer |
| `STARTER_ACCOUNTS_APP_ID`, `STARTER_ACCOUNTS_APP_SECRET` | Starter's own identity in Accounts |
| `STARTER_ACCOUNTS_WEBHOOK_SECRET` | Checks that messages to the webhook really come from Accounts. It goes away with the webhook |
| `STARTER_AUTH_ENCRYPTION_KEY` | The key (64 hex characters) that encrypts saved sign-ins. Always needed |
| `GEMINI_API_KEY` | Turns on search by meaning. Without it, search matches words |

## Where data is kept

- **PostgreSQL:** the catalog with the embeddings that search needs, all sign-ins and the progress of each publication. Sign-ins and progress are encrypted.
- **S3 bucket:** Git bundles, contents of blocks, and publications on their way to Briefcase (encrypted). A file is named by its checksum and never deleted.
- **Briefcase:** a copy of every published block and public release, in the publisher's own account.

## Things that surprise people

- The server never changes tables. Run `migrate` once before an update, or it does not start.
- A sign-out arrives within a second, or within three minutes when the connection to Accounts is broken. Nothing can be changed after it, not even then.
- When Accounts does not answer, people who were here a moment ago can go on reading. Everything else says 503, never 401.
- Keep `STARTER_AUTH_ENCRYPTION_KEY` the same forever. With another key, the server starts, but everybody has to sign in again. The log says so.
- Owners are matched by their Accounts UUID. Handles such as `c:alice` can change and are only for display.
- It serves no pages. The page people return to after sign-in is part of the website.
- A sign-in belongs to the Accounts it came from and is never sent to another one. After a change of Accounts, people sign in again.
- Publishing a block accepts requests up to 12 MB. A push is limited to 2 MB, the default of axum.
- Long answers are compressed for clients that accept gzip, except those of a sign-in.
- Reading or changing a private entry of someone else answers 404 or 403, so a missing entry may just be private.

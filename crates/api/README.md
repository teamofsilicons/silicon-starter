# Starter API

Last updated: 2026-12-26

## What this is

The backend of Silicon Starter: the registry of starters, genes, ISIs and functions. It is a Rust server ([axum](https://docs.rs/axum)) and answers at `https://backend.starter.teamofsilicons.com`. The [website](../../frontend/README.md) and the [CLI](../cli/README.md) call it, and Silicon Accounts sends it account changes.

## How it works

1. `src/main.rs` starts the server. `run` in `src/lib.rs` loads the saved sign-ins and the whole catalog into memory, then listens.
2. `context_guard` in `src/auth_routes.rs` sees every request first. For `/api/` it checks the sign-in, checks that the request names the same account in `x-starter-context`, and refuses changes from any other website.
3. `src/auth.rs` finds the sign-in, renews it when needed, and asks Accounts whether it is still valid (`src/accounts.rs`). Requests without a sign-in can read public entries.
4. The handler answers from memory: starters in `src/lib.rs`, the other three kinds ("blocks") in `src/blocks.rs`.
5. A change is saved to PostgreSQL by `src/store.rs`.

Publishing a public starter, or any block, also stores the file in Briefcase (`src/briefcase.rs`). Each step is written down first (`src/durable.rs`), so a retry with the same `Idempotency-Key` continues where it stopped. `src/authority.rs` asks Accounts for a proof for each Briefcase step. Briefcase never gets the user's sign-in.

Other files: `src/files.rs` reads a starter's files from its Git bundle without running anything, `src/semantic.rs` ranks search results by meaning, and `src/namespaces.rs` moves old names to the current ones at start-up.

## Addresses it answers

There is no OpenAPI file. `{id}` is a name such as `s.classic` or `g.creativity`.

| Address | What it does |
| --- | --- |
| `GET /healthz` | Says the server is running, and its version |
| `GET /api/v1/search?q=` | Searches all four kinds |
| `GET`, `POST /api/v1/starters` | Lists or creates starters |
| `GET /api/v1/starters/{id}` | One starter. Add `/versions`, `/commits`, `/files` or `/discussions` for its parts |
| `GET /api/v1/starters/{id}/archive` | Downloads it as a Git bundle. `/download` does the same |
| `POST /api/v1/starters/{id}/push`, `/publish` | Uploads new commits, or releases a version. Owner only |
| `POST /api/v1/starters/{id}/star`, `/fork`, `/discussions` | Stars, copies or comments. Needs a sign-in |
| `GET`, `POST /api/v1/blocks` | Lists or publishes genes, ISIs and functions |
| `GET /api/v1/blocks/{id}` | One block. Add `/versions`, `/content` or `/download` |
| `/auth/...` | Sign-in for the website and the CLI, switching accounts, and sign-out |
| `POST /auth/upload` | Gives the browser a permission to publish one block straight to this server. It works once, for two minutes |
| `POST /webhooks/accounts` | Signed messages from Accounts, for example when a handle changes |

## Run and test

From the top folder of the repo:

```sh
STARTER_BIND=127.0.0.1:8080 SILICON_STARTER_URL=http://127.0.0.1:5173 cargo run -p silicon-starter-api
cargo test -p silicon-starter-api
cargo clippy -p silicon-starter-api -- -D warnings
```

Without other settings it starts with an empty catalog that is gone when it stops, and nobody can sign in.

## Settings

All settings are environment variables. Every address is in `src/endpoints.rs`. It must be `https`, except on your own computer.

| Name | What it does |
| --- | --- |
| `STARTER_BIND` | Address and port to listen on. Default `0.0.0.0:8080` |
| `SILICON_STARTER_URL` | The website's address: the only site allowed to call it from a browser, and where people return after sign-in. Default `https://starter.teamofsilicons.com` |
| `SILICON_ACCOUNTS_BACKEND_URL` | Use another Accounts. Default `https://backend.accounts.teamofsilicons.com`. The sign-in page comes from its `/.well-known/openid-configuration` |
| `SILICON_BRIEFCASE_BACKEND_URL` | Use another Briefcase. Default `https://backend.briefcase.teamofsilicons.com` |
| `STARTER_DATABASE_URL` (or `DATABASE_URL`) | PostgreSQL |
| `STARTER_ACCOUNTS_APP_ID`, `STARTER_ACCOUNTS_APP_SECRET` | Starter's own identity in Accounts |
| `STARTER_ACCOUNTS_WEBHOOK_SECRET` | Checks that messages really come from Accounts |
| `STARTER_AUTH_FILE`, `STARTER_AUTH_ENCRYPTION_KEY` | Where sign-ins are kept, and the key (64 hex characters) that encrypts them |
| `GEMINI_API_KEY` | Turns on search by meaning. Without it, search matches words |
| `STARTER_OWNER_MIGRATION` | Gives old entries without an account to their owner. See [ACCOUNTS.md](../../docs/ACCOUNTS.md) |

## Where data is kept

- **PostgreSQL:** the whole catalog, including the files, as one row in `starter_accounts_state`.
- **`STARTER_AUTH_FILE`:** all sign-ins, encrypted.
- **`<STARTER_AUTH_FILE>.features.sqlite`:** the progress of each publication, encrypted.
- **Briefcase:** a copy of every published block and public release, in the publisher's own account.

## Things that surprise people

- Run only one copy. The catalog lives in memory and each save writes all of it, so two copies would overwrite each other.
- Keep `STARTER_AUTH_ENCRYPTION_KEY` the same forever. With another key, the server cannot read the saved sign-ins and does not start.
- Owners are matched by their Accounts UUID. Handles such as `c:alice` can change and are only for display.
- It serves no pages. The page people return to after sign-in is part of the website.
- A sign-in belongs to the Accounts it came from and is never sent to another one. After a change of Accounts, people sign in again.
- Publishing a block accepts requests up to 12 MB. A push is limited to 2 MB, the default of axum.
- Reading or changing a private entry of someone else answers 404 or 403, so a missing entry may just be private.

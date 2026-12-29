# Starter API server

Last updated: 2026-12-29

## What this is

The server that ran the [Starter API](../../crates/api/README.md) until 26 December 2026: one ARM64 server on AWS. Since then it runs [in the cluster](../pods/README.md). These files stay until somebody has confirmed that the server is off. Do not release with them.

The text below describes how it was.

## How it works

Requests to `backend.starter.teamofsilicons.com` reach Caddy, which handles HTTPS and passes them to the API on the same server.

A release goes like this:

1. `deploy.py` packs the finished program and the files it needs, uploads the package to S3 and tells the server to install it.
2. The server checks the package's checksum and runs `install.sh`.
3. `install.sh` writes the settings from AWS Secrets Manager, switches to the new release and restarts the API.
4. It then asks `/healthz` for up to a minute. If there is no good answer, it puts the previous release and settings back.

| File | What it does |
| --- | --- |
| `stack.yaml` | The AWS setup: server, network rules, permissions and the S3 bucket |
| `deploy.py`, `install.sh` | Release a new version, as above |
| `starter-api.service` | Keeps the API running |
| `refresh-database.py`, `starter-db-refresh.*` | Every hour, pick up a changed database password and restart the API if it changed |
| `Caddyfile`, `caddy.service`, `install-proxy.sh` | HTTPS. Installed once, when the server is new |

## Release a new version

From the top folder of the repo, signed in to AWS:

```sh
cargo test --workspace
cargo zigbuild --release --locked --target aarch64-unknown-linux-musl -p silicon-starter-api
python3 deploy/ec2/deploy.py
curl https://backend.starter.teamofsilicons.com/healthz
```

This changes the live API.

## Settings

`install.sh` sets `STARTER_BIND`. The rest comes from Secrets Manager. The addresses of the website, Accounts and Briefcase have the right defaults, so they are set only to use others. [The API's README](../../crates/api/README.md#settings) lists every name, and [ACCOUNTS.md](../../docs/ACCOUNTS.md) explains the Accounts setup.

## Where data is kept

- **PostgreSQL on AWS RDS:** the catalog.
- **`/var/lib/starter` on the server:** encrypted sign-ins and publication progress.
- **`/etc/starter/starter-api.env` on the server:** the settings, written again at every release.
- **S3:** every release package.

## Things that surprise people

- Editing the settings file on the server does not last. Change the secret, then release again.
- Changing `stack.yaml` or `Caddyfile` here changes nothing live. `deploy.py` sends neither of them.
- `deploy.py` stops waiting after three minutes, but the release can still be running. Check the command it printed before you try again.
- `deploy.py` refuses a program that was not built for ARM64 Linux.
- The logs are on the server: `journalctl -u starter-api`.

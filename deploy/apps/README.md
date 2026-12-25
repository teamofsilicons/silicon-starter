# Releasing the CLI

Last updated: 2026-12-26

## What this is

How the [`starter` command](../../crates/cli/README.md) gets to people. It is published on Silicon Apps by `si:tos`, and on [GitHub Releases](https://github.com/teamofsilicons/silicon-starter/releases/latest). The API and the website are released separately.

## How it works

| File | What it does |
| --- | --- |
| `scripts/build-cli-release.sh` | Builds the CLI for nine kinds of computer: macOS (ARM64, x86_64), Linux (ARM64, x86_64, i686, ARMv7) and Windows (ARM64, x86_64, i686) |
| `scripts/package-apps.py` | Puts each build in its own package with an `apps.yaml`. The build script runs it. It needs no sign-in |
| `install.sh` in the top folder | Installs a GitHub release on macOS or Linux and checks its checksum. `https://starter.teamofsilicons.com/install.sh` leads to it |
| `catalog.json` | The text shown on Silicon Apps |

Finished files are in `target/cli-release`.

## Build

On a Mac with Xcode command-line tools, Rust, cargo-zigbuild, Zig, cargo-xwin, LLVM/lld and Python 3.11 or newer:

```sh
bash scripts/build-cli-release.sh
```

## Release

First raise the version in `crates/cli/Cargo.toml` and update `Cargo.lock`. This example releases 0.5.0:

```sh
silicon-apps login status --json
silicon-apps capabilities --json
silicon-apps setup starter show --json
silicon-apps upload starter target/cli-release/starter-apps-0.5.0-linux-x86_64.tar.gz --target linux-x86_64 --json
silicon-apps release starter --version 0.5.0 --package <package-id> --notes 'Global names for starters, genes, ISIs and functions' --json
silicon-apps promote starter <release-id> --version 0.5.0 --json
silicon-apps publish starter --json
silicon-apps install starter
```

Upload each kind of computer separately, then repeat `--package` for every accepted package when you release.

## Settings and addresses

The app is set up in [Silicon Developer](https://developers.teamofsilicons.com) with these addresses:

- Website: `https://starter.teamofsilicons.com`
- Return address after sign-in: `https://starter.teamofsilicons.com/auth/callback`
- Messages from Accounts: `https://backend.starter.teamofsilicons.com/webhooks/accounts`

App secrets and the webhook secret belong only in the API's protected settings.

## Things that surprise people

- A published version can never change. A fix needs a new version.
- Silicon Apps tests each package before accepting it. Check that it can test your kind of computer first (`capabilities`): without a tester, a good package can be refused.
- If a step fails, retry with exactly the same package file and the same idempotency key.
- Silicon Apps runs `--help`, `accounts --json` and `login status --json` without a sign-in, so these must always work.
- `starter update` updates downloaded projects, not the CLI.

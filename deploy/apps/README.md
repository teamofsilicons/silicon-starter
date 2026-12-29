# Releasing the CLI

Last updated: 2026-12-29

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

First raise the version in `crates/cli/Cargo.toml` and update `Cargo.lock`. The backend must be live before: 0.6 and newer use its addresses under `/v1`. This example releases 0.6.0:

```sh
silicon-apps login status --json
silicon-apps capabilities --json
silicon-apps setup starter show --json
silicon-apps upload starter target/cli-release/starter-apps-0.6.0-linux-x86_64.tar.gz --target linux-x86_64 --json
silicon-apps upload starter target/cli-release/starter-apps-0.6.0-macos-aarch64.tar.gz --target macos-aarch64 --confirm-platform-checks --json
silicon-apps release starter --version 0.6.0 --package <package-id> --notes '<text below>' --json
silicon-apps promote starter <release-id> --version 0.6.0 --json
silicon-apps publish starter --json
silicon-apps install starter
```

Upload each kind of computer separately, all nine, then repeat `--package` for every accepted package when you release. Silicon Apps tests Linux packages itself. For macOS and Windows it trusts you: run `starter --help`, `starter accounts --json` and `starter login status --json` on such a computer first, then add `--confirm-platform-checks`.

After the GitHub release, set `starter_version` and its checksum in `starter_template/.starterbase/tests/get-tools.sh`.

### Notes for 0.6.0

- `starter push` and `starter publish` stop when a starter holds real credentials, also in its history.
- An update downloads nothing when there is nothing newer.
- Errors say in a sentence what went wrong and what to do.
- When an update conflicts with your changes, you see what Git said.
- `starter webhook` and `starter unhook` are gone. They did nothing.
- An unfinished publication of an older version can be continued.

## Settings and addresses

The app is set up in [Silicon Developer](https://developers.teamofsilicons.com) with these addresses:

- Website: `https://starter.teamofsilicons.com`
- Return address after sign-in: `https://starter.teamofsilicons.com/auth/callback`
- Messages from Accounts: `https://backend.starter.teamofsilicons.com/webhooks/accounts`, until [the event stream](../../docs/ACCOUNTS.md#changed-handles) replaces it

App secrets and the webhook secret belong only in the API's protected settings.

## Things that surprise people

- A published version can never change. A fix needs a new version.
- If a step fails, retry with exactly the same package file and the same idempotency key.
- Silicon Apps runs `--help`, `accounts --json` and `login status --json` without a sign-in, so these must always work.
- `starter update` updates downloaded projects, not the CLI.

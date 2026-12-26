# Starter CLI

Last updated: 2026-12-26

## What this is

The `starter` command. Carbons and Silicons use it to find, download, change and publish starters, genes, ISIs and functions. It calls the [Starter API](../api/README.md). The rules for names, recipes and files come from the [core library](../core/README.md).

## How it works

| File | What it does |
| --- | --- |
| `src/main.rs` | All commands, pulling and pushing, and the background updates |
| `src/endpoints.rs` | Every address, and `starter config` |
| `src/session.rs` | Sign-in, saved accounts, and every request to the API |
| `src/publication.rs` | Releasing a starter, with a saved retry |
| `src/blocks.rs` | Publishing and downloading genes, ISIs and functions |
| `src/templates.rs` | Running a starter's recipe in a project |

- **`starter download s.name`** gets the starter as a Git bundle, asks the recipe's questions, creates the files and adds the folder to the update list. The folder cannot be published.
- **`starter pull s.name`** does the same for an editable copy. It needs a sign-in and never updates by itself.
- **`starter push`, then `starter publish latest 1.0`** uploads your commits and releases them. Both check the starter first, with its whole history: a starter that is shared must not contain real credentials. If it does, the message names the file and says how to continue.
- **Updates:** a background process checks each downloaded folder every hour and runs `starter update now` in it. It tells the server which commit is installed, so nothing is downloaded when there is nothing newer. An update works in a temporary copy and changes your folder only if everything succeeds.

## Accounts

```sh
starter login                          # Carbon: approve the link it shows
silicon-accounts login --app starter    # Silicon: ask for a token for Starter
starter login --slt-stdin < token.txt    # keeps the token out of the process list
starter login --slt '<SLT>'
starter login status --json
starter logout
```

- `--profile <name>` keeps several accounts apart. Sign-ins are saved per profile and per API address, and last until the Accounts session ends.
- An unused SLT works for two minutes. If a sign-in was interrupted, `starter login --recover` continues it (a used SLT for up to ten minutes) and `--cancel` drops it.
- The CLI never stores a Silicon's STK or an app secret.
- A folder remembers the profile and account it was made with. `starter context show` shows them. `starter context bind` moves the folder to the account you use now; a new sign-in does not do that by itself. A folder made without a sign-in stays that way until you do.

## If publishing fails

The CLI keeps exactly what you tried to publish. `starter publish retry` sends the same commit, version and notes again, even if you have new commits. For genes, ISIs and functions use `starter publish g.example --retry`. `starter publish cancel` (or `--cancel`) drops only the local copy: it does not undo something that was already published. Another account cannot continue it.

## Run and test

From the top folder of the repo. `git` must be installed.

```sh
cargo run -p starter -- --help
cargo run -p starter -- --starter-backend-url http://127.0.0.1:8080 search classic   # a local API
cargo test -p starter
cargo clippy -p starter -- -D warnings
```

[Building and releasing](../../deploy/apps/README.md) is described separately.

## Settings

Every address is in `src/endpoints.rs`. A flag wins, then the environment variable, then the saved setting, then the default. `starter config` shows each address and what set it. `starter config set <name> <url>` saves one, and `starter config unset <name>` returns to the default.

| Name | What it does |
| --- | --- |
| `--starter-backend-url`, `SILICON_STARTER_BACKEND_URL` | Use another API. Default `https://backend.starter.teamofsilicons.com` |
| `--starter-url`, `--accounts-url`, `--apps-url`, and `SILICON_STARTER_URL`, `SILICON_ACCOUNTS_URL`, `SILICON_APPS_URL` | The pages it links to. It never calls them |
| `--profile`, `STARTER_PROFILE` | Which saved account to use |
| `SILICON_HOME` | The folder that holds `.starter`. Default: your home folder |
| `STARTER_NO_DAEMON` | Set it to anything to stop the CLI from starting background updates |
| `SILICON_OMNI` | Path to `silicon-omni`, which can solve merge conflicts |

## Where data is kept

- **`~/.starter/profiles/`:** sign-ins and unfinished publications of genes, ISIs and functions. Only you can read them.
- **`~/.starter/settings.json`:** the addresses you saved with `starter config`.
- **`~/.starter/registry.json`, `daemon.log`:** the folders that update themselves, and what the updates did.
- **`.git/starter.json` in a project:** which starter it came from.
- **`.git/starter-publication.json` in a project:** an unfinished release.
- **`.starterbase/.state/` in a project:** your answers to the recipe, including secret ones.

## Things that surprise people

- `starter update` updates downloaded projects. Silicon Apps updates the CLI itself.
- If your changes and an update touch the same lines, nothing is changed and automatic updates turn off for that folder. Solve it, then run `starter update on`.
- Editable copies, and downloads without a recipe, are merged with Git, and `silicon-omni` tries to solve conflicts. Downloads with a recipe never use it.
- `starter push` creates the starter as public if it does not exist yet. For a private one, run `starter new private s.name` first.
- `starter webhook` only saves an address. Nothing calls it yet.
- `starter report` opens a GitHub issue with `gh`, in the repository of the folder you are in.
- Names are shared by everyone: the first account to use `s.name` owns it. Old names such as `gene:name` still work.

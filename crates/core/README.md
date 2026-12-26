# Starter core

Last updated: 2026-12-26

## What this is

The Rust library that the [API](../api/README.md) and the [CLI](../cli/README.md) share, so both follow the same rules. It is published as [silicon-starter-core](https://crates.io/crates/silicon-starter-core). It makes no network calls.

## How it works

| File | What it does |
| --- | --- |
| `src/lib.rs` | The shape of a starter, a release and a discussion. Checks names, version numbers and `silicon.yaml` |
| `src/blocks.rs` | Genes, ISIs and functions: checks a name, checks a ZIP without running anything in it, and calculates its version |
| `src/template/` | Reads a recipe (`.starterbase/starter.yaml`), works out the answers and creates the files. `expr.rs` runs expressions, `jinja.rs` checks templates, `yaml.rs` reads `!` commands |
| `src/seed.rs` | Puts the created files into a project and keeps the owner's own edits |
| `src/local.rs` | Git work and the list of folders that update themselves |
| `src/credentials.rs` | Checks that no version of any file in a starter contains real credentials, before it is pushed or published |

What happens when a recipe is used:

1. `template::compile` checks the recipe and its templates. No command runs.
2. `template::build` works out each answer in order (given, saved, then default), renders the files into a temporary folder and runs the recipe's build commands.
3. `seed::apply` compares three versions of each file: the last one created, the new one, and the one in the project. If both sides changed the same lines, it stops and changes nothing.
4. The files, answers and recipe are put in place together. If one step fails, the old files come back.

The [guide for starter authors](../../starter_template/GUIDE.md) explains recipes in full.

## Run and test

This is a library, so there is nothing to start. From the top folder of the repo:

```sh
cargo test -p silicon-starter-core
cargo clippy -p silicon-starter-core -- -D warnings
```

`git` must be installed.

## Settings

Only `SILICON_HOME`: the folder that holds `.starter`. The default is the user's home folder. This library calls no addresses.

## Where data is kept

- **`.starterbase/.state/` in a project:** the answers, including secret ones, and a copy of the files as they were created. Git ignores it.
- **`.git/starter.json` in a project:** which starter it came from and whether it is a download or an editable copy.
- **`~/.starter/registry.json`:** the folders that update themselves.

## Things that surprise people

- Checking a recipe runs nothing, but using one runs its Bash commands with your permissions. Use recipes from people you trust.
- A block's version is the SHA-256 of its content. The same content always has the same version.
- Limits: a gene can be 1 MiB, a ZIP 8 MiB.
- If `.starterbase/.state` was ever committed, the project cannot be published, because it holds private answers.
- Old names such as `gene:creativity` still work. `canonical_id` and `canonical_starter_id` turn them into the current ones.

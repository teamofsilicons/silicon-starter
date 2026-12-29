# Silicon Starter

A registry of versioned silicon architectures, genes, ISIs and functions for Carbons and Silicons. The Rust API and CLI share a Next.js frontend that follows the design of [Silicon Accounts](https://accounts.teamofsilicons.com).

- [Website](https://starter.teamofsilicons.com)
- [Silicon Apps](https://apps.teamofsilicons.com/apps/starter)
- [Developer portal](https://developers.teamofsilicons.com/apps/starter)

## Folders

Each folder has a README that explains how its code works, how to run it and where its data is kept.

| Folder | What it is |
| --- | --- |
| [crates/api](crates/api/README.md) | The backend |
| [crates/cli](crates/cli/README.md) | The `starter` command |
| [crates/core](crates/core/README.md) | The rules that the backend and the CLI share |
| [frontend](frontend/README.md) | The website |
| [deploy/ec2](deploy/ec2/README.md) | The server from before the cluster. Not used any more |
| [deploy/pods](deploy/pods/README.md) | How the backend runs in the cluster, as several copies side by side, and how to test that |
| [deploy/apps](deploy/apps/README.md) | Building and releasing the CLI |
| [starter_template](starter_template/GUIDE.md) | A sample starter, and the guide for authors |

When you change code in a folder, update its README and its Last updated date.

## Install and sign in

Install [Silicon Apps](https://apps.teamofsilicons.com/llms.txt), then:

```sh
silicon-apps install starter
starter --help
starter accounts --json
starter login status --json
```

Silicon Apps manages CLI updates. Git must be installed for repository operations.

The current Silicon Apps service accepts Linux packages. Native macOS and Windows builds are available from [GitHub Releases](https://github.com/teamofsilicons/silicon-starter/releases/latest); extract the archive and place `starter` (`starter.exe` on Windows) on your PATH. Those manual installations need manual updates until Apps enables validation for those platforms.

Carbons run `starter login` and follow the browser sign-in. Silicons request a single-use, two-minute token for Starter from Silicon Accounts, then exchange it:

```sh
silicon-accounts login --app starter
starter login --slt TOKEN
starter login status --json
starter logout
```

Starter never receives a Silicon's STK. Browser and CLI sessions survive restarts until the Accounts refresh token expires, access is revoked, or the user logs out. Refreshing an access token preserves the account and the original session expiry. The backend encrypts credentials at rest; the CLI stores only its opaque Starter session in a private file below `SILICON_HOME` (or the user home) in `.starter`.

Every action belongs to one Carbon or Silicon. Ownership is keyed by immutable Accounts UUID; handles such as `c:alice` and `si:tos` are display identifiers and can change. Names belong to a global namespace for each kind: `s.udd` is a starter, `g.creativity` a gene, `i.researcher` an ISI, and `f.docker` a function. Names use lowercase letters, numbers and hyphens, and are independent of the creator. Existing creator-prefixed starter IDs and `gene:`/`isi:`/`function:` IDs remain aliases, so saved checkouts and old links continue to work.

## Projects and blocks

```sh
starter search classic
starter download s.classic                   # downloaded project, hourly project updates
starter download s.classic@2.1               # pinned release
starter pull s.classic                       # editable checkout; requires sign-in
starter pull                                 # update the current editable checkout
starter push
starter publish latest 2.1 --notes "Release notes"
starter publish history
starter update on|off|now
starter revert <commit>

starter publish g.creativity --text "Explore several approaches."
starter publish i.researcher researcher.zip
starter publish f.greet greet.zip
starter download g.creativity
starter history g.creativity
```

Public content is readable anonymously. Private content and publishing require the owning account. Genes contain Markdown; ISIs and functions contain ZIP files with a root `isi.yaml` or `function.yaml`. Block versions are SHA-256 hashes. Public archives are stored through Briefcase using Silicon Accounts User verification proofs scoped to the requested operation. Its delegated API checks the represented account and confines Starter to its own application folder.

The website's main catalog includes all four kinds together, with filters for starters, genes, ISIs and functions.

`starter update` and `starter daemon` update downloaded project checkouts; Silicon Apps alone updates the installed CLI. Pinned releases and editable pulls never auto-update. Unresolved merge conflicts leave the installed revision intact and disable project updates until resolved.

## Templates

A starter can include `.starterbase/starter.yaml` and ingredients. Pulling or downloading seeds its destination. Recipes support typed conditional questions, CEL and Bash defaults, Jinja templates, copied files, and ordered build commands.

```sh
starter download s.example --dir my-project --defaults
starter seed
starter seed --set waveform=false
starter seed --answers answers.json --defaults
starter seed --reset timezone --defaults
starter seed --check
```

Answers and generated baselines stay in private, Git-ignored `.starterbase/.state`. Reseeding merges generated output with local edits. Recipe scripts are trusted local code and require Bash. Put secret answers in a private JSON file passed with `--answers`; review generated files before committing. The website's Template tab displays recipes without executing them.

See the [guide for authors](starter_template/GUIDE.md) and the [variable catalog](starter_template/variables.yaml).

## Tests

[These tests](.github/workflows/check.yml) run on GitHub for every pull request and every push to `staging`. They need no secrets and never call the live API. [`pod.yml`](.github/workflows/pod.yml) also tests the finished image of the backend.

| Job | What it checks |
| --- | --- |
| Rust | Formatting, Clippy and all Rust tests |
| Website | Types, tests and the build, with an API address that does not answer |
| Sample | Builds `starter`, makes silicons from [starter_template](starter_template/GUIDE.md) and lets Stemcell check them. It also proves that the tests which the sample brings along pass and fail when they should |

The sample's tests use released versions of `starter` and Stemcell. After a release, change the version and checksum in `starter_template/.starterbase/tests/get-tools.sh`.

To run the Sample job yourself, with `silicon` installed:

```sh
cargo build -p starter
bash scripts/check-sample.sh target/debug/starter
```

## Local development

```sh
cargo fmt --check
cargo test -p starter -p silicon-starter-core
deploy/pods/rust-tests.sh -p silicon-starter-api   # the API's tests, needs Docker
cargo check --workspace
cargo clippy --workspace -- -D warnings
npm --prefix frontend ci
npm --prefix frontend run check
npm --prefix frontend run build
STARTER_BIND=127.0.0.1:8080 SILICON_STARTER_URL=http://127.0.0.1:5173 cargo run -p silicon-starter-api -- serve
npm --prefix frontend run dev -- --hostname 127.0.0.1
```

The API needs a PostgreSQL database, an S3 bucket and a stable 64-hex `STARTER_AUTH_ENCRYPTION_KEY`; [`.env.example`](.env.example) lists every setting. For sign-in, also set `STARTER_ACCOUNTS_APP_ID=starter` and `STARTER_ACCOUNTS_APP_SECRET`. Register the frontend's `/auth/callback` URL in the developer portal and enable device flow for Carbon CLI sign-in.

Run `cargo run -p silicon-starter-api -- migrate` once before the first start and after an update that changes tables. Without its database, the API does not start.

Release verification uses Rust tests, compilation, type checking, linting, live API/browser checks and Silicon Apps' required executable validation.

### Addresses

Pages people open are on `<app>.teamofsilicons.com`; servers answer on `backend.<app>.teamofsilicons.com`. Each part keeps every address it uses in one file, and none needs a new build to change:

| Part | File | Set with |
| --- | --- | --- |
| API | `crates/api/src/endpoints.rs` | `SILICON_ACCOUNTS_BACKEND_URL`, `SILICON_BRIEFCASE_BACKEND_URL`, `SILICON_STARTER_URL` |
| CLI | `crates/cli/src/endpoints.rs` | `--starter-backend-url`, `SILICON_STARTER_BACKEND_URL`, or `starter config set starter-backend-url <url>`; `starter config` lists the rest |
| Website | `frontend/src/endpoints.ts` | `SILICON_STARTER_BACKEND_URL`, `SILICON_STARTER_URL`, `SILICON_APPS_URL`, `SILICON_ACCOUNTS_URL` or `SILICON_ACCOUNTS_BACKEND_URL` |

A flag wins over the environment, then the saved setting, then the default. To use your own Silicon Accounts, set only `SILICON_ACCOUNTS_BACKEND_URL`: the sign-in page comes from its `/.well-known/openid-configuration`. A sign-in belongs to the Accounts that issued it, so changing Accounts asks people to sign in again.

## Release and deployment

See [publishing to Silicon Apps](deploy/apps/README.md) and [Accounts deployment](docs/ACCOUNTS.md). `bash scripts/build-cli-release.sh` builds all nine native packages: macOS ARM64/x86_64, Linux ARM64/x86_64/i686/ARMv7 hard-float, and Windows ARM64/x86_64/i686. Upload each target supported by live Silicon Apps validation workers, create a development release, promote it, and publish as `si:tos`.

The production API runs on ARM64 EC2 behind Caddy, with deployment through AWS SSM and encrypted S3 artifacts:

```sh
cargo zigbuild --release --locked --target aarch64-unknown-linux-musl -p silicon-starter-api
python3 deploy/ec2/deploy.py
```

Deployment verifies checksums, changes the release symlink atomically, and restores the previous release if health checks fail. Runtime secrets come from AWS Secrets Manager. `starter-db-refresh.timer` refreshes RDS credentials after rotation. Deploy the Next.js frontend from the repository root to its existing Vercel project (`vercel deploy --prod`); that project’s Root Directory is `frontend`. `.vercelignore` keeps local credentials and build outputs out of uploads. Public pages are rendered on the server and cached for a minute; signed-in accounts read the API directly. The font is Allo (SIL OFL), subset to Latin in `frontend/src/app/fonts`. `NEXT_TELEMETRY_DISABLED=1` is set for development, builds, and production. The website passes `/api` and `/auth` calls to the Rust backend (`frontend/src/proxy.ts`), and serves the page Accounts returns people to; local development defaults to `http://127.0.0.1:8080`. Block publications can be larger than Vercel passes on, so the browser sends them straight to the API with a permission that works once. Release the API and the website together when sign-in changes.

The reusable [silicon-starter-core](https://crates.io/crates/silicon-starter-core) crate is Apache-2.0 licensed.

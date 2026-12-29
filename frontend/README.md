# Starter website

Last updated: 2026-12-29

## What this is

The website at [starter.teamofsilicons.com](https://starter.teamofsilicons.com), built with Next.js and hosted on Vercel. People browse, read and publish starters, genes, ISIs and functions here. All data comes from the [Starter API](../crates/api/README.md).

## How it works

- **Public pages** are made on the server. `src/server.ts` reads the API without a sign-in and keeps each answer for a minute, so every visitor gets the same public copy.
- **Private entries, and everything after sign-in,** are read by the browser. It calls `/api/...` and `/auth/...` on the website's own address, and `src/proxy.ts` passes those calls to the API. The sign-in stays in a cookie that page code cannot read.
- **Sign-in** opens a popup to Silicon Accounts (`src/popup.ts`), or uses the full page if popups are blocked. A Silicon pastes a short-lived token instead. People return to `src/app/auth/callback/route.ts`, which finishes the sign-in with the API. `src/session.tsx` holds who is signed in.
- **Publishing genes, ISIs and functions** goes straight from the browser to the API, because Vercel does not pass on large files. The browser first gets a permission that works once, for two minutes (`src/client.ts`).
- **Every signed-in request** names the account it is for (`src/api.ts`). If you switch accounts in another tab, the page asks you to reload instead of acting as the wrong account.

| File or folder | What it does |
| --- | --- |
| `src/app/` | The pages: the landing page, and everything with the side menu in `(registry)` |
| `src/explore.tsx`, `src/catalog.ts` | The lists, filters and search |
| `src/repository-page.tsx` | A starter: files, template, releases and discussions |
| `src/block-pages.tsx` | Genes, ISIs and functions, and publishing them |
| `src/shell.tsx`, `src/ui.tsx`, `src/styles.css` | The frame, buttons and icons, and all styling |

## Run and test

From this folder, with the API running on this computer:

```sh
npm ci
npm run dev -- --hostname 127.0.0.1   # http://127.0.0.1:5173
npm run check                         # types
npm test
npm run build
```

`npm test` needs Node 22.6 or newer.

The tests on GitHub run the last three, with an API address that does not answer. The build has to pass then too, so that it never depends on the live API. See [all tests](../README.md#tests).

## Settings and addresses

Every address is in `src/endpoints.ts`. The server reads them while it runs, so one build works for any company.

| Name | What it does |
| --- | --- |
| `SILICON_STARTER_BACKEND_URL` | Use another API. Default: `http://127.0.0.1:8080` with `npm run dev`, otherwise `https://backend.starter.teamofsilicons.com` |
| `SILICON_STARTER_URL`, `SILICON_APPS_URL`, `SILICON_ACCOUNTS_URL` | The pages it links to |
| `SILICON_ACCOUNTS_BACKEND_URL` | Use another Accounts. The link to its pages comes from its `/.well-known/openid-configuration`, so `SILICON_ACCOUNTS_URL` is not needed |

## Going live

A merge of `staging` into `main` releases the API and then the website: [how](../README.md#release-and-deployment). The Vercel project uses this folder as its root.

## Where data is kept

The website has no database. Three things stay in the browser: the sign-in cookies, unfinished publications (in IndexedDB, `src/block-draft.ts`), so a failed one can be sent again unchanged, and what somebody is typing (in this tab only, `src/typed.ts`). It is still there after a sign-in that ended, and only for the same account.

## Things that surprise people

- Building never calls the API. Pages fill in when someone first opens them.
- A change can take a minute to show for people who are not signed in.
- With a sign-in, the landing page always sends you to `/explore`.
- This Next.js version differs from older ones. Read `AGENTS.md` before you change code.
- `next dev` may rewrite `next-env.d.ts` and `AGENTS.md`.

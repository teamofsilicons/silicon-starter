# Starter website

Last updated: 2026-12-26

## What this is

The website at [starter.teamofsilicons.com](https://starter.teamofsilicons.com), built with Next.js and hosted on Vercel. People browse, read and publish starters, genes, ISIs and functions here. All data comes from the [Starter API](../crates/api/README.md).

## How it works

- **Public pages** are made on the server. `src/server.ts` reads the API without a sign-in and keeps each answer for a minute, so every visitor gets the same public copy.
- **Private entries, and everything after sign-in,** are read by the browser. It calls `/api/...` and `/auth/...` on the website's own address, and `next.config.ts` passes those calls to the API. The sign-in stays in a cookie that page code cannot read.
- **Sign-in** opens a popup to Silicon Accounts (`src/popup.ts`), or uses the full page if popups are blocked. A Silicon pastes a short-lived token instead. `src/session.tsx` holds who is signed in.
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

The tests on GitHub run the last three, with an API address that does not answer. The build has to pass then too, so that it never depends on the live API. For now, these tests start [only by hand](../README.md#tests).

## Settings and addresses

The API's address is in `src/backend.ts`.

| Name | What it does |
| --- | --- |
| `STARTER_BACKEND_URL` | Use another API. Default: `http://127.0.0.1:8080` with `npm run dev`, otherwise `https://backend.starter.teamofsilicons.com` |
| `NEXT_PUBLIC_API_URL` | Makes the browser call an API directly instead of through the website. Normally not set |

## Going live

A merge to `main` puts the website live through Vercel. The Vercel project uses this folder as its root. The API is released separately: see [deploy/ec2](../deploy/ec2/README.md).

## Where data is kept

The website has no database. Two things stay in the browser: the sign-in cookies, and unfinished publications (in IndexedDB, `src/block-draft.ts`), so a failed one can be sent again unchanged.

## Things that surprise people

- Both addresses are fixed when the site is built. Changing one needs a new build.
- A change can take a minute to show for people who are not signed in.
- With a sign-in, the landing page always sends you to `/explore`.
- This Next.js version differs from older ones. Read `AGENTS.md` before you change code.
- `next dev` may rewrite `next-env.d.ts` and `AGENTS.md`.

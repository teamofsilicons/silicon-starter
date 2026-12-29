# Silicon Accounts deployment

Starter 0.4 uses Silicon Accounts and Silicon Apps. Configure the `starter` application in [Silicon Developer](https://developers.teamofsilicons.com/apps/starter), authenticated as `si:tos`.

## Runtime configuration

- `STARTER_ACCOUNTS_APP_ID=starter`
- `STARTER_ACCOUNTS_APP_SECRET`: the new application's secret, stored only on the backend.
- `SILICON_ACCOUNTS_BACKEND_URL`: only for another Accounts; defaults to `https://backend.accounts.teamofsilicons.com`.
- `SILICON_BRIEFCASE_BACKEND_URL`: only for another Briefcase; defaults to `https://backend.briefcase.teamofsilicons.com`.
- `STARTER_AUTH_ENCRYPTION_KEY`: stable 32-byte hex key, preserved across deployments.
- `STARTER_ACCOUNTS_WEBHOOK_SECRET`: signing secret for `/webhooks/accounts`.
- `SILICON_STARTER_URL`: only for another website; defaults to `https://starter.teamofsilicons.com`.
- `STARTER_DATABASE_URL`: existing PostgreSQL database.

Register `https://starter.teamofsilicons.com/auth/callback` and the required local development callback. Enable `device_flow` for Carbon CLI sign-in and `remember_browser` for hosted sign-in. Every authenticated request checks Accounts for session revocation. Webhooks update display handles without changing UUID ownership; delayed events never revoke a newer sign-in.

Briefcase publication uses fresh, operation-scoped Silicon Accounts User verification proofs. Keep Starter enabled in Briefcase's proof issuer configuration. No app secret or Accounts access token is sent to Briefcase.

## Names and owners

Names are global: `s.`, `g.`, `i.` and `f.` with a name. Older names, such as `alice.udd` or `gene:docker`, still lead to the same entry. Ownership belongs to an account's UUID. An old entry without one stays readable and cannot be changed. Never give it to an account only because the names match.

Back up the runtime secret and retain the previous release before deployment. Never commit credential files. Cross-platform release archives contain only `apps.yaml` and native binaries.

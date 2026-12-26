import assert from 'node:assert/strict';
import { accountsPagesDefault, customAccountsBackend, starterBackend, starterInApps, starterPages } from '../src/endpoints.ts';

const set = (values: Record<string, string>) => {
  for (const name of Object.keys(process.env)) if (/^(SILICON_|STARTER_)/.test(name)) delete process.env[name];
  Object.assign(process.env, values);
};
set({});
assert.equal(starterBackend(), 'https://backend.starter.teamofsilicons.com');
assert.equal(starterPages(), 'https://starter.teamofsilicons.com');
assert.equal(starterInApps(), 'https://apps.teamofsilicons.com/apps/starter');
assert.equal(accountsPagesDefault(), 'https://accounts.teamofsilicons.com');
assert.equal(customAccountsBackend(), undefined);
set({ SILICON_STARTER_BACKEND_URL: 'https://set.example/' });
assert.equal(starterBackend(), 'https://set.example');
set({ SILICON_STARTER_BACKEND_URL: 'http://127.0.0.1:9000' });
assert.equal(starterBackend(), 'http://127.0.0.1:9000');
for (const refused of ['http://starter.example', 'https://user:pass@starter.example', 'https://starter.example/path', 'starter.example']) {
  set({ SILICON_STARTER_BACKEND_URL: refused });
  assert.throws(() => starterBackend(), /SILICON_STARTER_BACKEND_URL must be an https address/);
}
// Accounts names its own pages when only its server is set.
set({ SILICON_ACCOUNTS_BACKEND_URL: 'https://backend.accounts.example' });
assert.equal(customAccountsBackend(), 'https://backend.accounts.example');
set({ SILICON_ACCOUNTS_BACKEND_URL: 'https://backend.accounts.example', SILICON_ACCOUNTS_URL: 'https://accounts.example' });
assert.equal(customAccountsBackend(), undefined);
assert.equal(accountsPagesDefault(), 'https://accounts.example');
console.log('Addresses come from the environment, then the defaults.');

# AuthBaton personal cloud

English | [简体中文](README.zh-CN.md)

An optional component: a Worker with a SQLite Durable Object in your own Cloudflare account. It stores and renews refresh tokens in one place, so several devices can share the same accounts. It does not proxy model requests and does not record request bodies or credentials. In the macOS app, open the 个人云端 (Personal cloud) page, enter the Worker address and pair the device.

An account can also move back to one device: `/v1/export.begin` gives that device the full credential and stops cloud renewal, `/v1/export.commit` then deletes the account from the Worker, and `/v1/export.abort` (or an hour without a commit) returns it to cloud renewal. `/v1/accounts` lists the devices that used each account in the last 30 days, and `/v1/leave` lets a device unpair itself.

Antigravity accounts are only kept here, never renewed. `/v1/sync.put` stores a device's whole Antigravity sign-in, one per email, and makes a new version only when its refresh token changed; `/v1/sync.get` gives it to another of your devices, which renews its own copy (Google does not rotate the refresh token, so the copies do not displace each other). The Worker never sends an Antigravity sign-in anywhere: it cannot be leased, checked, taken back or set to renew. `/v1/remove` deletes the Worker's copy; AuthBaton on your other paired Macs deletes its copy once the list no longer has it. Anything else that already took the sign-in keeps it until you revoke Antigravity's access in the Google account.

A device can pair with the role `lease` (`/v1/pair.begin` with `"role": "lease"`). The admin page shows the role before you approve it. Such a device can only list accounts and lease short-lived access: it cannot import, take back, remove or change an account, and it neither sees nor gets Antigravity accounts. Use it for a machine that only runs work with your accounts. `/v1/lease` accepts `min_validity_s` (3600 at most): when the access would not last that long, the account is renewed in that reply, so a device that hands the access on to work in progress has the new one before the old one stops working.

## Grok accounts

Grok accounts use the same actions as Codex and Claude: `import`, `lease`, `check`, `export.*` and `remove`. Every paired device with the full role can lease them, with no approval per device. Devices with the `lease` role cannot.

- Moving an account up: the Worker checks the user and team with xAI, then takes over renewal. The plain `grok` on that Mac is signed out; start it from the separate directory instead.
- Renewal happens before expiry, and devices only receive short-lived access. After a network failure or a temporary xAI error the account is marked unconfirmed and retried on its own. Only an explicit refusal from xAI needs a new sign-in. The reason and time of each failure stay on the account (`last_failure`).
- Accounts an older Worker kept behind its `grok.*` actions become ordinary accounts when the new version first starts. No new sign-in is needed.
- Pi needs the `api:access` scope in the Grok sign-in.

## Worker configuration

| Name | Type | Description |
|---|---|---|
| `VAULT_KEY` | Secret | Base64 of 32 random bytes, used to encrypt the credentials in the Durable Object |
| `ACCESS_TEAM` | Variable | Cloudflare Access team name (`<team>.cloudflareaccess.com`) |
| `ACCESS_AUD` | Variable | AUD of the Access application that protects this Worker |
| `OWNER_EMAIL` | Variable | The only Access sign-in email allowed to manage the Worker |

If any of them is missing, the Worker returns `deployment_not_configured`. The management page accepts only `OWNER_EMAIL`, after Access has verified it.

## Commands

Run all commands from the repository root. The build and the runtime test use a tools directory you have already set up (including `wrangler`). The scripts do not install dependencies and do not read Wrangler's sign-in state.

```bash
node --test cloud/test/*.test.ts                      # synthetic core/alarm regression tests
node cloud/scripts/build.ts <tools dir>               # writes dist/cloud/worker.js
node cloud/scripts/runtime-test.ts <tools dir>        # Miniflare with every upstream mocked: checks the real Worker and a restart with persisted state
CLOUDFLARE_ACCOUNT_ID=<account ID> node cloud/scripts/deploy-personal.ts           # prints the deployment plan only
CLOUDFLARE_ACCOUNT_ID=<account ID> node cloud/scripts/deploy-personal.ts --apply   # uploads dist/cloud/worker.js
```

`--apply` reads the API token from `dist/cloud-bootstrap/personal-api-token`, which must have mode 0600. You can also run `wrangler deploy` directly; the configuration is in `wrangler.jsonc`.

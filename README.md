# AuthBaton

English | [简体中文](README.zh-CN.md)

A macOS menu-bar app that manages several Codex (ChatGPT), Claude Code and Antigravity desktop subscription accounts: sign-in, token renewal, quota and switching. You keep using the official clients; AuthBaton only handles the accounts and their credentials. When an account runs low, AuthBaton can use a reset or pass the baton to another account, so your work keeps going.

The interface is in Chinese.

> [!NOTE]
> AuthBaton was developed under the name AuthManager. The app bundle file (`AuthManager.app`), its data directory, the source folders and the integration names still use that name.

> [!IMPORTANT]
> This is an unofficial project, not affiliated with OpenAI or Anthropic. It relies on the official clients' local storage formats and undocumented interfaces, so it may stop working when they update. Check for yourself whether your use complies with each service's terms.

## Features

- **Accounts**: sign in new accounts in an isolated directory, take over the account you are already signed in to, or import an existing Codex `auth.json`. Make any account the official default sign-in.
- **Keeping sign-ins valid**: local checks, online authentication checks and automatic renewal per account. For the current Claude account, renewal follows the official lock protocol together with the CLI. If a renewal response is lost, AuthBaton reconciles automatically and never resends old credentials.
- **Quota**: every 5 minutes, a read-only query of the 5-hour and weekly windows, model windows, remaining resets and their expiry. Queries come faster when an account is close to empty.
- **Automatic relay**: on the Codex and Claude pages, the accounts that take part wait in a queue you order by dragging. Each has a low line and an order (reset first, switch first, reset only, switch only). When the account in use reaches its line, AuthBaton acts automatically and keeps a record. ▶ marks the account it will switch to next, and you can switch to it early. Codex and Claude each have their own switch, off by default. Claude's queue orders itself by default (Codex's can too): an account whose weekly quota resets before it could be used up goes first, and with the relay on AuthBaton may switch back to such an account before the one in use runs low. Dragging the queue, or switching by hand, keeps your order for 10 hours.
- **Codex desktop (experimental)** uses the current ChatGPT desktop app and its bundled Codex app-server. If the desktop was started without the shared server, finish any active tasks and reopen it in debugging mode from AuthBaton once. You can then switch accounts without quitting the desktop. Automatic relay can pause and resume running sessions.
- **Claude**: switches accounts without quitting the client; running sessions pick up the change within about 30 seconds. 5-hour window warm-up: one Haiku message sent through the official CLI starts an account's 5-hour window ahead of your work. On by default for each Claude account: AuthBaton learns from this Mac when you usually start, and spaces the accounts out by their relay order. You can pick a fixed hour or turn it off for each account.
- **Claude desktop**: keeps the local Code session list of every account and organization in the Claude desktop app the same, so switching accounts no longer leaves the sidebar empty (transcripts were always shared in `~/.claude/projects`). Switches the desktop app to another account without signing out (macOS): Claude quits, its sign-in is set aside and the other one put back, and Claude opens again. Snapshots and a 30-day trash make every change undoable. Ported from [cc-same](https://github.com/songkeys/cc-same) (MIT). Background sync is off by default. When the desktop app's Code tab asks you to sign in again, the Claude page says so. Claude Code and the desktop app share one Claude page: quota and reset cards belong to the account (read through its AuthBaton sign-in), and switching can move Claude Code, the desktop app or both; the page shows only the side you use.
- **Claude desktop Code seamless switching (macOS, optional)**: for accounts in one Team organization. The Code tab of the Claude desktop app follows the account you switch Claude Code to, mid-conversation and without restarting the desktop app. A small managed plugin leases only a short-lived same-Team access token over a local `0600` Unix socket (never refresh tokens, never written to disk or environment variables), while Claude desktop's own built-in engine still sends model requests directly to Anthropic. A request refused for quota (429) retries immediately with the next account of the same Team before the desktop app sees an error. A request whose leased token is refused (401: renewing a sign-in ends its earlier token at once) does not reach the desktop app as an error either: it goes out again on the renewed token once AuthBaton has it, else on the next account of the same Team, and with neither on the desktop app's own sign-in. Turning it on installs the managed plugin once (one administrator password prompt); the Claude setup offers it already ticked, but nothing is installed until you go on. When the installed plugin is older than the app's, the Claude page, the sidebar and the menu bar ask you to update it (another password prompt). Turn it off or uninstall it cleanly on the Claude page.
- **Antigravity desktop (macOS)**: save the account the desktop app is signed in to, or sign in another one in your browser. Switching takes effect within seconds without restarting the app. Quota is shown per model group (Gemini; Claude and GPT) with its 5-hour and weekly windows, together with banked resets. Antigravity has its own relay queue, which goes by Gemini quota only (switch, or use a reset, when Gemini reaches an account's line; Claude and GPT quota is shown, and running out of it never switches accounts), and a warm-up of Gemini's 5-hour window, both off by default. Removing the account the desktop is signed in with signs the desktop out. The agy CLI is not supported, and AuthBaton does not switch or sign out while it runs, because agy writes its old sign-in back.
- **Usage**: a 用量 page shows how much Claude Code, Codex and Antigravity used each day, by account and model, with the equivalent API cost, read from their session logs on this Mac (`~/.claude/projects`, `~/.codex/sessions`, `~/.gemini/antigravity*/brain`). Claude Code and Antigravity logs do not say which account was used, so AuthBaton splits them by the times of its own switches; usage from before 0.45.0 counts as an unknown account. Prices work as in cc-switch: a built-in table you can edit, with the common models updated from models.dev every 6 hours.
- **Safe network switching (macOS)**: switching Wi-Fi cuts every model reply in flight, and Claude Code does not resume a reply that was already streaming. Pick the next network (a Wi-Fi, or your iPhone's hotspot) and AuthBaton switches only when no AI client is in the middle of a reply: the Claude Code plugin holds new requests meanwhile; Codex (CLI and desktop) counts as busy while its session records show a turn that has started and not finished; the Claude desktop app, and Claude Code without the plugin, are watched through mihomo's controller or `nettop`. Browsers and other programs are not waited for. It gives up after 5 minutes and leaves the network alone. An iPhone hotspot is turned on remotely over Continuity, without touching the phone. A Wi-Fi password is typed the first time and remembered until it stops working.
- **Integrations**: the pi extension takes access tokens per account and gives Codex models Codex's own web search (`web_run`). The Claude Code plugin reports quota, a turn cut off by the quota limit resumes automatically after the switch, and new model requests wait while the network is switched.
- **Personal cloud (optional)**: a Worker deployed to your own Cloudflare account renews tokens centrally, so several devices share the same accounts. Antigravity accounts synced there are only kept: each Mac gets the whole sign-in and its Antigravity renews its own copy. See [`cloud/`](cloud/README.md).
- **External account sources (optional)**: pair AuthBaton, with a pairing string from its web page, with an external credential center that keeps the sign-ins of a group of accounts. Its Codex and Claude accounts appear with their quota and reset cards. For each one you choose whether this Mac only views it, may use its reset cards, or may also switch to it and put it in the relay queue. One that may be switched to and has joined the relay queue is then used like this Mac's own accounts: warm-up, Code seamless switching and pi all include it, while signing in and renewal stay with the source. An account also signed in here is shown once, as the local one. Its Antigravity accounts appear on the Antigravity page: one this Mac only views shows the quota the center read; one that may use reset cards, or may also be switched to, is handed over whole and kept here like this Mac's own (each copy renews itself). That copy is deleted when you set the account back to view-only, when the center removes or disables it or revokes this Mac, or when you disconnect; if the desktop is signed in with it, it first moves to the next account it may use, or signs out.

> [!TIP]
> Claude accounts in the same Team organization share the prompt cache. After a switch, the next request still reads the conversation's cache, so the new account does not write the whole context to the cache again. In our test (Claude Code 2.1.303, Haiku 5.5 and Opus 5.5, five switches back and forth in one conversation), the first request after every switch read the entire earlier prefix from the cache (99.9%). Accounts in different organizations were not tested.

## Security boundaries

- Credentials exist only in AuthBaton's Keychain Vault, the storage the official clients need, and private pipes between processes. They are never written to SQLite, the UI's IPC or logs.
- There is one exception for command-line arguments. When an official Claude or Codex Keychain entry is larger than the 4096-byte single-line limit of `security -i`, it is passed to `/usr/bin/security` as a command-line argument instead. While that write runs, processes of the same macOS user can see the entry in the process list.
- In debugging mode the official desktop and AuthBaton connect to one private app-server over a Unix socket. The server address is passed only to this desktop launch. The existing local debugging port remains open on loopback. AuthBaton verifies the desktop, server and socket before taking over. For an external login, a renewal request receives only access credentials for the bound account. No refresh token passes through the desktop bridge. The server stays up across AuthBaton restarts and exits with the desktop.
- With Codex desktop hot switching on, AuthBaton sets `CODEX_ELECTRON_DISABLE_QUIT_CONFIRMATION=1` in the login session environment (`launchctl setenv`) while it runs. It clears the variable when hot switching is turned off or AuthBaton quits. This keeps a desktop app opened from the Dock, or restarted after an update, from stopping at the quit confirmation when AuthBaton restarts it in debugging mode. A desktop app that AuthBaton opens itself gets `=0` and asks for confirmation on quit as usual. Before a restart, AuthBaton looks in the desktop app's own log (`~/Library/Logs/com.openai.codex/`) for the line that says the process has finished starting, and does not let it quit before then. It reads only that line and keeps nothing from the log.
- Claude Code may stop a session whose sign-in has moved to another account and ask "This session belongs to another account" (from 2.1.333, where Anthropic turns it on); the turn that was running ends there. A switch is that move. So before AuthBaton moves Claude Code's default sign-in to another account, and when it starts with two Claude accounts or more, it adds `"CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1"` under `env` in Claude Code's user settings (`~/.claude/settings.json`, or the one in `CLAUDE_CONFIG_DIR`). It writes only that key, only while the file has no value for it (a value already there stays as it is), and leaves every other byte of the file as it was. If the file cannot be read as JSON, nothing is written and the switch goes on.
- Claude desktop: switching moves the desktop app's whole sign-in (its `Cookies`, `Local Storage`, `Session Storage`, `IndexedDB` and `WebStorage`, and three keys of its `config.json`) into `~/Library/Application Support/AuthManager/claude-desktop/logins/<account>` and back, renamed on the same disk while Claude is closed. Claude encrypts these with its own Keychain key; AuthBaton never decrypts, reads, renews or sends them, with one exception you turn on yourself. For accounts signed in only to the desktop app (no AuthBaton sign-in), you can let AuthBaton read their quota through the desktop sign-in: macOS asks once per AuthBaton launch to let it use the "Claude Safe Storage" key, which then stays in memory only. AuthBaton decrypts only the OAuth token cache in Claude's `config.json` (never the cookies), and sends only the usage request (`GET /api/oauth/usage`) with an unexpired access token. It never renews that token, uses reset cards with it, sends model requests, or writes Claude's files. Off by default; turn it off at the bottom of the Claude page. Session lists are only copied, never linked (Claude stops saving through a symlinked folder). Claude desktop keeps, for each account, whether bypass permissions mode may be used (`preferences.bypassPermissionsGateByAccount` in `claude_desktop_config.json`). When you switch from an account that has it on to one that does not, AuthBaton turns it on for the account switched to, and says so in the confirmation and in the result. It never turns it off and changes nothing else in that file. Without this, sessions started under the new account leave bypass mode and stop receiving messages from their child sessions. AuthBaton starts Claude with an empty environment. To tell when the Code tab needs a new sign-in, AuthBaton reads Claude's own `main*.log` files in `~/Library/Logs/Claude/` while Claude is open, looking only for the `session_stale_relogin` lines and the lines that clear them; it keeps nothing else from them.
- Claude desktop Code seamless switching (macOS, optional): turning it on asks once for an administrator password to install a managed Claude Code plugin under `/Library/Application Support/ClaudeCode/plugins/authbaton-relay/` and register it in `/Library/Application Support/ClaudeCode/managed-settings.json` (merging with any existing settings; uninstalling restores or removes the file). Only in the Claude desktop Code tab (`CLAUDE_CODE_ENTRYPOINT=claude-desktop`), the plugin asks `~/Library/Application Support/AuthManager/claude-desktop-relay.sock` (0600, same macOS user only) for a short-lived access token and `account_uuid` of the current same-Team account, swaps `Authorization` and `metadata.user_id` in place in memory, and lets Claude desktop's own built-in engine send `POST /v1/messages` directly to `api.anthropic.com` (`count_tokens` is untouched). In terminal Claude Code sessions (`cli`, `sdk-cli`) the same plugin changes nothing in the request or the response: when `POST /v1/messages` is answered with a 401, it tells AuthBaton over the same socket (`POST /v1/refused`, carrying only the kind of session), waits up to 15 seconds while AuthBaton brings the default login up to date, and hands the same 401 back to Claude Code, which reads its login again and resends; no credential or account identifier crosses that route. Refresh tokens never leave AuthBaton, and tokens are never written to disk or environment variables. When AuthBaton is not running, the feature is off, or the organization differs, the plugin falls back immediately to Claude desktop's own sign-in. `claude-desktop/relay.log` (0600, rotated at 256 KB) contains no credentials, account IDs, or organization IDs.
- Network switching: a Wi-Fi password typed in the switch sheet goes once from the UI to the service (it never comes back to the UI), is kept in memory until the join works, and is then stored in the Vault; a refused join forgets it. Joining runs `/usr/sbin/networksetup -setairportnetwork`, which takes the password as a command-line argument: for the few seconds it runs, processes of the same macOS user can see it in the process list. An iPhone hotspot's password comes from the phone through Sharing.framework's private `SFRemoteHotspotSession` (the hotspot helper) and is never stored. A switch changes the Mac's Wi-Fi only after you ask for it. The check afterwards is an unauthenticated request to `api.anthropic.com`, not a model request. `network-log.jsonl` (0600) records the time, the networks' names and the result.
- External account sources: the device key and access token from the pairing string are kept in the Vault, never in the config file, database, IPC or logs. For quota requests and switching, AuthBaton leases short-lived access tokens from the center (never refresh tokens) and keeps them in the service's memory, except for an Antigravity account you let this Mac use, whose whole sign-in the center hands over and AuthBaton keeps in its Vault; switching to an external account writes an access-only sign-in, as with personal cloud. An external account in the relay queue also uses its leased access token for warm-up, Code seamless switching and pi, as a local account does. When the center renews a sign-in, access tokens leased before it can stop working at once (seen with Claude), so AuthBaton takes a new lease within a minute of the center's list showing a newer version, and after a 401 asks the center to renew, at most once a minute per account. After each quota read it reports the windows and reset cards it read back to the center. Disconnecting removes the external accounts and deletes the keys; the center revokes the device on its own page.
- Antigravity desktop: the desktop app and the agy CLI keep one sign-in in the login Keychain (service `gemini`, account `antigravity`). AuthBaton reads and writes it with `/usr/bin/security`, keeps each account's copy in its Vault, and after a switch only asks the desktop app's own language server to take the new sign-in (`HasAuthToken`). AuthBaton never sends a request to Google with an Antigravity sign-in itself: quota, banked resets, signing in and the warm-up go through the desktop app's language server, or through a private copy of the same binary signed in to one account. A private copy runs under a sandbox that cannot run `/usr/bin/security` or `/usr/bin/open` or write the real Antigravity folders, in a folder under `~/Library/Application Support/AuthManager/antigravity/runs/` that is deleted when it stops. With personal cloud, an Antigravity account you sync is stored whole in your own Worker and handed to your other paired Macs (not to `lease` devices); the Worker never sends it anywhere. Removing it there deletes it on your other paired Macs too, once they read the list (a desktop signed in with it signs out); a copy anywhere else stays until you revoke Antigravity's access in the Google account. Antigravity's terms do not allow its sign-in to be used through other software. AuthBaton only moves sign-ins between the Keychain and its Vault and lets the official binary use them, but Google may still restrict an account, and AuthBaton cannot promise otherwise.
- The UI process never gets credentials other than the Wi-Fi password you type. The Rust service is the only source of account state, and IPC responses use a field allowlist.
- Apart from the warm-ups, AuthBaton sends no model requests and never uses one as an authentication check: the Claude warm-up (on by default, can be turned off for each account) and the Antigravity warm-up (off by default), one short conversation started in the official language server. To time the warm-up, the service keeps in its database when Claude was used on this Mac (10-minute slots, the last 56 days), worked out from quota changes and the plugins' turns. This record never leaves the Mac.
- Usage statistics: every ten minutes the bundled `usage-service` imports token counts from the session logs into `usage.sqlite3` in AuthBaton's data folder, and the service keeps `usage-timeline.jsonl` (the times and account IDs of its switches). Neither holds credentials or conversation text, and neither leaves the Mac. Every 6 hours AuthBaton downloads models.dev's public price list; the request carries no credentials and nothing about your accounts or usage.
- Updates: once an hour AuthBaton downloads `appcast.xml` from this repository's latest GitHub Release, and the update zip when there is a new version. It sends no account data or system profile. An update is installed only if its EdDSA signature matches the public key built into the app.
- The runtime directory `~/Library/Application Support/AuthManager/` has mode 0700; sockets and the database are 0600. The desktop operation log `desktop-log.jsonl` (0600, rotated once it passes 512 KB) records only the time, the operation on the Codex desktop app, the account ID and a fixed reason. It contains no credentials. These measures protect against mistakes and credential leaks; they cannot defend against malicious programs running as the same macOS user.

## Anthropic's terms

Claude Code's [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use) page sets rules for signing in with a Claude subscription. The table maps each rule to what AuthBaton does, checked against the page on 2026-11-02. Where AuthBaton departs from a rule, the table says so.

| Anthropic's rule | What AuthBaton does |
|---|---|
| Sign-in to a Claude account must complete through Anthropic's own flow. Third parties may not offer Claude.ai login in their own apps. | Follows it. Adding or re-signing an account runs the official `claude auth login --claudeai` in an isolated directory, and you sign in on Anthropic's pages. AuthBaton only shows the link, so you can open it or copy it into the browser you want. It has no sign-in of its own. |
| Developers may not collect, store or intermediate Claude.ai credentials or session tokens. | **Departs.** Accounts other than the current one keep their tokens in AuthBaton's Keychain Vault, and AuthBaton renews them itself with Claude Code's OAuth client. With personal cloud on, the Worker in your own Cloudflare account holds and renews them. For the Claude desktop app, the sign-ins set aside for switching stay on disk as the encrypted files Claude wrote. AuthBaton opens them only if you turn on quota through the desktop sign-in, and then only to send the read-only usage request described above. The tokens stay on your Mac or in your own Cloudflare account; accounts from an external source you pair with are held and renewed by that source, and AuthBaton gets only short-lived access tokens for them. |
| Subscription credentials may not be used to route requests on behalf of users. | Follows it. AuthBaton has no server, sends no model requests for anyone else and does not share accounts. Conversations go from the unmodified Claude Code to Anthropic. The only model request AuthBaton starts is the warm-up (on by default, can be turned off for each account), which runs through the official CLI. The pi extension gets Codex tokens only, never Claude ones. |
| OAuth is meant for subscribers' ordinary use of Claude Code and Anthropic's native apps. Signing in to the unmodified Claude Code with your own subscription is allowed. | **Partly.** Claude Code is not modified. AuthBaton itself also calls Anthropic's account endpoints with the tokens: renewal, quota and profile queries, and the reset cards you choose to use. None of these is a model request. |
| Advertised usage limits for Pro, Max and Ultra plans assume ordinary, individual usage. | **Your call.** Every account is meant to be your own, or, from an external source, one you are entitled to use. Automatic switching when an account runs low is off by default; turning it on moves your work to another of your subscriptions. |

Switching writes the chosen account into Claude Code's own storage while holding Claude Code's locks. Anthropic's documentation covers using several accounts through a separate `CLAUDE_CONFIG_DIR` for each, not switching the default sign-in. Anthropic may enforce these rules without notice, and AuthBaton cannot promise that an account will not be restricted.

## Architecture

```mermaid
flowchart TD
    UI[SwiftUI window and menu bar] -->|Unix socket JSON| S[Rust account service]
    S -->|private pipe| H["credential-store: Vault / SQLite"]
    S -->|private pipe| K["/usr/bin/security: official Keychain items"]
    S --> L[Official Codex / Claude CLI sign-in]
    S -->|curl| API[Official renewal and quota APIs]
    S -->|"private pipe: access token"| B[desktop-bridge]
    B -->|local CDP| D[Codex desktop]
    D <-->|private Unix socket| AS[Bundled Codex app-server]
    S <-->|identity checks and renewal| AS
    P[pi extension] -->|pi.sock| S
    M[Claude Code plugin] -->|claude-mod.sock| S
    CR[Claude desktop Code plugin] -->|claude-desktop-relay.sock| S
    S -->|"private pipe: hotspot password"| HS[hotspot-helper]
    HS -->|Continuity| PH[iPhone hotspot]
    S -->|networksetup| WIFI[Wi-Fi]
    S -.->|optional| W[Personal cloud Worker]
```

| Path | Contents |
|---|---|
| `services/auth-service/` | Rust account service: account directory, renewal, quota, switching, automatic strategy, IPC |
| `macos/Sources/AuthManager/` | SwiftUI interface and menu bar |
| `macos/Sources/CredentialStore/` | Fixed-version Keychain Vault / SQLite component |
| `macos/Sources/DesktopBridge/` | Codex desktop connection helper and the scripts it injects into the page |
| `macos/Sources/HotspotHelper/` | Finds nearby iPhones and turns on a hotspot over Continuity |
| `integrations/pi/` | pi extension and install script |
| `integrations/claude-code/` | Claude Code companion plugin |
| `integrations/claude-desktop-relay/` | Claude desktop Code tab seamless same-Team switching managed plugin |
| `cloud/` | Personal cloud Worker |
| `scripts/` | Build script, UI preview and interaction checks, synthetic tests |

## Install

Download the DMG from [Releases](https://github.com/WUXM5/AuthBaton/releases/latest) and drag `AuthManager.app` to Applications. It needs macOS 14 or later on Apple silicon.

The app is ad-hoc signed and not notarized by Apple, so macOS blocks it when it comes from the internet. Before you open it the first time, remove the download quarantine:

```bash
xattr -dr com.apple.quarantine /Applications/AuthManager.app
```

From 0.31.0 on, AuthBaton updates itself (0.30 and earlier have to be replaced by hand once). It checks GitHub every hour and downloads a new version in the background. Once it is downloaded, a window shows what changed and asks whether to install it now. It comes up when it interrupts nobody: just after AuthBaton opens, when you bring AuthBaton to the front or click its menu bar item, or after five minutes away from the Mac. 安装并重启应用 (Install and Relaunch) installs it and opens AuthBaton again within a few seconds; 退出应用时安装 (Install on Quit) asks again the next day, and the update goes in whenever you quit. Versions 0.37.3–0.40.1 checked once a day and installed a downloaded update without asking once AuthBaton had been idle; earlier ones installed it when you quit. AuthBaton → 检查更新… (Check for Updates) checks right away. After an update, the main window shows once what changed; AuthBaton → 更新记录… (Release Notes) shows it again. Updates come through [Sparkle](https://sparkle-project.org) and are checked against an EdDSA signature before they are unpacked; they arrive without the download quarantine, so `xattr` is only needed the first time.

## Build

Requirements:

- To run: macOS 14 or later.
- To build: Rust 1.89+ and the **macOS 26.5 SDK** from the Xcode Command Line Tools. `scripts/build.sh` pins this SDK because the 27.0 SDK declares the SwiftUI macros without shipping the macro plugin.
- To test: Node 22.6+.

```bash
cargo fetch --locked          # the build script builds offline, so fetch the dependencies first
bash scripts/build.sh         # writes dist/AuthManager.app (ad-hoc signed locally)
open dist/AuthManager.app
```

Set `AUTHMANAGER_BUILD_APP=<path>.app` to build somewhere else, so you do not overwrite the running app.

> [!WARNING]
> On first launch, the bundled `credential-store` is copied to `~/Library/Application Support/AuthManager/credential-store-v1`. The Keychain items in the Vault trust only this file's code signature. Do not delete or replace it, or the saved credentials can no longer be read.

## Tests

```bash
cargo test --locked --offline -- --test-threads=1      # must run serially: some tests share global state
cargo clippy --locked --offline --all-targets -- -D warnings
for t in scripts/test-desktop-*.ts scripts/test-automatic-*.ts; do node --experimental-strip-types "$t"; done
node --test cloud/test/*.test.ts
(cd integrations/pi && node --experimental-strip-types --test test-*.ts)   # needs pi installed globally
bash scripts/accounts-preview/render.sh interact        # builds the production UI against a synthetic service and drives interaction checks with OCR
```

For the Codex desktop integration test, run `bash scripts/test-desktop-vm.sh dist/AuthManager.app` with a clean Tart image named `ui-base` or pass its name as the second argument. The script runs the built app's service and bridge with the installed ChatGPT app in a disposable macOS VM. It uses synthetic accounts, a loopback API and a simulated maintenance command. It checks startup, 401 recovery, switching, process ownership, reconnection and shutdown.

Tests that need a real environment are skipped by default:

- `cargo test --locked --offline native_ -- --ignored --test-threads=1` needs the app built first, and reads and writes the system Keychain (synthetic accounts only).
- `scripts/claude-protocol/live-hot-switch.py` drives the real Claude CLI with an isolated `CLAUDE_CONFIG_DIR`.

## Integrations

- **pi**: `node --experimental-strip-types integrations/pi/install.ts` previews the changes; add `--install` to install the extension. Then run `/authmanager` in pi to refresh the account list, and choose the AuthManager Codex provider in `/model`.
- **Claude Code**: `bash integrations/claude-code/install.sh` copies the plugin into the app's data directory and prints that directory. In `~/.claude/settings.json`, set `CLAUDE_CODE_PLUGIN_DIRS` under `env` to that directory.
- **Personal cloud**: see [`cloud/README.md`](cloud/README.md).

## License

AuthBaton is released under the [MIT License](LICENSE.md).

The Claude desktop session sync and account switching in `services/claude-desktop/` are derived from [cc-same](https://github.com/songkeys/cc-same) 0.1.12 by Songkeys, released under the MIT License; its notice is in [`services/claude-desktop/LICENSE-cc-same.txt`](services/claude-desktop/LICENSE-cc-same.txt).

The usage statistics in `services/usage/` (reading Claude Code, Codex and Antigravity session logs, pricing and the usage queries) are derived from [cc-switch](https://github.com/farion1231/cc-switch) 4.0.50 by Jason Young, released under the MIT License; its notice is in [`services/usage/LICENSE-cc-switch.txt`](services/usage/LICENSE-cc-switch.txt), and [`services/usage/UPSTREAM.md`](services/usage/UPSTREAM.md) lists what changed.

The description and command schema of the `web_run` tool in `integrations/pi/authmanager-codex/web-run.ts` are adapted from [OpenAI Codex](https://github.com/openai/codex) rust-v0.163.0, Copyright 2025 OpenAI, licensed under the [Apache License 2.0](http://www.apache.org/licenses/LICENSE-2.0); the file's header says what changed.

Updates use [Sparkle](https://github.com/sparkle-project/Sparkle) 2.10.1, released under the MIT License together with the licenses of the code it includes; its notice ships in the app as `Contents/Resources/LICENSE-Sparkle.txt`.

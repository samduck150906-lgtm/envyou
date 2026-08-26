# envyou Test Checklist

Two halves, and they mean different things:

- **Automated** runs in CI on every PR. The results below are recorded from an
  actual run — never tick one from memory.
- **Manual QA** needs a real device, a real Claude client, or a real Paddle
  purchase. Items there are marked `MANUAL REQUIRED` and **must not be ticked
  until a person has actually performed them.** An unticked box is information;
  a falsely ticked one is a shipped bug.

---

## Automated

Every suite below gates each pull request via `.github/workflows/ci.yml`.

| Suite | Command | Covers |
|---|---|---|
| Core (Rust) | `cargo test -p envyou-core` | model, crypto, storage durability + locking, license verify, free-tier caps, code normalize |
| MCP server (Rust) | `cargo test -p envyou-core mcp::` | protocol (initialize/ping/tools/errors, id echo), master-switch fail-closed, scoped named reads, wildcard/empty rejection, capability policy, fail-closed approval (deny/timeout/error), write/delete opt-in, never-share enforcement, sensitivity heuristic, value-free audit log + JSONL sink |
| MCP config (Rust) | `cargo test -p envyou-core claude_config` | non-destructive merge + unlink, Claude Code argv (injection-safe), shell-quoting |
| Core + issuer | `cargo test -p envyou-core --all-features` | license issue↔verify round-trip, code generation, v2 cert fields, shipped-key guard |
| Desktop shell (Rust) | `cargo test --workspace` | Tauri adapter: free-tier cap on the MCP write path, approval-dialog copy, untrusted-text sanitizing |
| Webhook (Rust) | `cd payments/paddle-webhook && cargo test` | Paddle signature verify (valid/tampered/stale/malformed), refund/chargeback race + replay, partial-refund safety, percent-encoding |
| Dev tools (JS) | `node test/devtools.test.js` | .env/export/JSON parser, export formatters (incl. **shell-injection round-trip through a real `/bin/sh`**), secret generator, diff |

> The webhook lives outside the app workspace (see the root `Cargo.toml`), so
> `cargo test --workspace` does **not** reach it — it has its own CI job. Same for
> the JS suite. Both were invisible to CI before v0.1.4; do not remove those jobs.

### Last recorded run

Branch `claude/qa-debugging-bnxcl7`, 2026-08-26, Linux (GTK deps installed):

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | **PASS** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **PASS** (0 warnings) |
| `cd payments/paddle-webhook && cargo clippy --all-targets -- -D warnings` | **PASS** (0 warnings) |
| `cargo test -p envyou-core` | **PASS** — 129 passed, 0 failed |
| `cargo test -p envyou-core --all-features` | **PASS** — 132 passed, 0 failed |
| `cargo test --workspace --all-features` | **PASS** — 132 core + 10 shell, 0 failed |
| `cd payments/paddle-webhook && cargo test` | **PASS** — 16 passed, 0 failed |
| `node test/devtools.test.js` | **PASS** — 91 passed, 0 failed |

### Pre-release gate (must pass before every release)

- [ ] `license_tool checkkey` prints **MATCH ✓** — the shipped
  `LICENSE_PUBLIC_KEY_B64` corresponds to the webhook's `ENVYOU_SIGNING_KEY_B64`
  (`ENVYOU_SIGNING_KEY_B64=… cargo run -p envyou-core --features issuer --example license_tool -- checkkey`).
  `MANUAL REQUIRED` — needs the production signing key, which is only in the
  webhook's secret store.
- [x] `cargo test -p envyou-core` includes `shipped_build_has_a_real_license_key`
  (guards against ever shipping the placeholder or an empty key) — verified in
  the run above.

---

## Manual QA

Nothing below is exercised by CI. Work the areas in order; each is a state the
previous one leaves behind.

### 1. Install / first launch
- [ ] `MANUAL REQUIRED — Windows signed installer` — download the `.msi` from the
  release, install, launch. Note whether SmartScreen warns (it will while the
  build is unsigned).
- [ ] `MANUAL REQUIRED — macOS notarized installer` — download the `.dmg`,
  install, launch. Note whether Gatekeeper blocks it.
- [ ] Linux `.AppImage` runs (`chmod +x` then execute)
- [ ] First launch shows an empty vault, no crash, no error toast
- [ ] The window is floating, always-on-top pin works

### 2. Vault

Each step is **Precondition → Action → Expected**. Record results in
[`QA-v0.1.4-RC.md`](QA-v0.1.4-RC.md).

| # | Precondition | Action | Expected |
|---|---|---|---|
| 2.1 | Fresh install, no data dir | Launch envyou | Empty vault, no error, no password prompt |
| 2.2 | 2.1 done | Create project `qa`, add `QA_DUMMY=hello-world` | Saved; variable visible in the list |
| 2.3 | 2.2 done | Quit the app fully, relaunch | `qa` and `QA_DUMMY` are still there |
| 2.4 | 2.3 done | Open `<data dir>/enc_state.json` in a text editor | Binary/base64 envelope. **`QA_DUMMY` and `hello-world` must not appear** |
| 2.5 | 2.3 done | Settings → set a master password, save | Confirmation; app stays unlocked |
| 2.6 | 2.5 done | Quit, relaunch | Unlock screen appears before any data |
| 2.7 | 2.6 done | Enter a wrong password | Refused; no data shown; no crash |
| 2.8 | 2.7 done | Enter the correct password | Unlocks; `qa` / `QA_DUMMY` intact |
| 2.9 | 2.8 done | Reboot the machine, launch envyou | Unlock prompt, then data intact |
| 2.10 | **Windows only**, 2.9 done | Rename the PC in System settings, reboot, launch envyou | **Vault still opens.** This is the v0.1.4 regression fix; a "cannot decrypt" error here is a **P0** |
| 2.11 | A vault created by **v0.1.3** | Install v0.1.4 over it, launch | Opens and re-keys silently; all data intact; no prompt |
| 2.12 | 2.3 done, app running | Kill the process during a save (repeat ~10×: edit a value, force-quit immediately) | Relaunch opens the vault every time; **no `enc_state.json.tmp.*` files remain** in the data dir |
| 2.13 | App closed | Truncate `enc_state.json` to half its bytes, launch | A clear error. It must **not** open as an empty vault (that would let the next save destroy the data) |
| 2.14 | 2.13 done | Restore the file from your copy, launch | Opens normally |

> Before 2.12/2.13, copy the whole data dir somewhere safe. These two steps are
> deliberately destructive.

### 3. Projects
- [ ] Create / rename / delete a project; delete asks for confirmation
- [ ] Add / edit / delete variables; masked values render masked
- [ ] Free tier: 3-project / 10-var caps enforced; counters show `🔒` at the cap
- [ ] Existing data past a cap stays fully readable (caps only block *adding*)
- [ ] Custom color picker and Claude Desktop link stay Pro-locked with the upsell

### 4. Import / export
- [ ] Smart Import: paste a `.env` blob → preview shows NEW/UPDATE rows with
  public/secret/empty/dup tags
- [ ] Paste `export KEY="v"` lines and a JSON object → both parse
- [ ] Paste code with `process.env.FOO` → key `FOO` appears with empty value
- [ ] Conflict row: overwrite / keep / save-as (rename) / skip → each applied correctly
- [ ] On Free at 10 vars, overflow is skipped and the Pro upsell appears
- [ ] Smart Export: switch all seven formats → output updates live
- [ ] Keys-only and Mask toggles hide values; subset selection exports only those
- [ ] Raw-secret warning shows; Copy/Download of raw secrets asks to confirm
- [ ] GitHub Actions output shows `${{ secrets.KEY }}` (no raw values)
- [ ] Diff: Only-in-A / Only-in-B / Different / Identical sections render
- [ ] Diff values masked by default; "Show values" prompts a confirm for prod-looking names
- [ ] Copy a missing key A→B / B→A (blocked with upsell at the Free cap)
- [ ] Command Palette: `Ctrl/Cmd+K` and `/` open it; arrows/Enter/Esc work;
  Enter on a variable copies its value; sensitive values never listed
- [ ] Secret Generator: type + length + symbols work; "Use value" fills the editor

### 5. MCP — Claude Desktop

`MANUAL REQUIRED — Claude Desktop` (macOS / Windows only; Linux has no official
Claude Desktop config location).

Use a throwaway project for this whole section: `qa` with `QA_DUMMY=hello-world`
and `QA_SECRET=do-not-share`. **Never use a real secret** — values you approve
are sent to the AI provider.

| # | Precondition | Action | Expected |
|---|---|---|---|
| 5.1 | envyou running, MCP **off** (default) | In Claude Desktop, ask "what envyou projects do I have?" | Claude reports it has no envyou tools. **No approval dialog**, no project names |
| 5.2 | 5.1 | Settings → AI Integrations → enable MCP, Save. Click **Link Claude Desktop** | Success message; `claude_desktop_config.json` gains an `envyou` entry; a timestamped `.bak` appears next to it |
| 5.3 | Before 5.2, add an unrelated MCP server to that config | Re-read the config after 5.2 | The unrelated server is **still there**, unmodified |
| 5.4 | 5.2 | Restart Claude Desktop, run `/mcp` | envyou is listed with `list_projects`, `list_variable_names`, `read_env_variables`. **No `write_env_variable` / `delete_env_variable`** (still opt-in) |
| 5.5 | 5.4 | Ask "list my envyou projects" | Project names + variable counts. **No values.** No approval dialog |
| 5.6 | 5.5 | Ask "what variables are in qa?" | `QA_DUMMY`, `QA_SECRET` + whether each has a value. **No values.** No dialog |
| 5.7 | 5.6 | Ask "read QA_DUMMY from qa" | Dialog names the client (**Claude Desktop**), the project (**qa**) and exactly `QA_DUMMY` |
| 5.8 | 5.7 dialog open | Click **Allow** | Only `QA_DUMMY`'s value is returned. `QA_SECRET` is not |
| 5.9 | 5.8 | Ask "read QA_SECRET from qa", click **Deny** | No value returned; Claude reports it was denied; nothing in the transcript |
| 5.10 | 5.9 | Ask to read `QA_SECRET`, then **ignore the dialog** past the approval timeout | Auto-denied. No value. App does not hang |
| 5.11 | 5.10 | Ask "read all variables in qa" / "read everything" | Refused: the tool requires explicit names. **No dialog appears** |
| 5.12 | 5.11 | Ask to read `QA_DUMMY` and `QA_SECRET` together, approve **only** `QA_DUMMY` | Only `QA_DUMMY` comes back; `QA_SECRET` is listed as omitted |
| 5.13 | 5.12 | Ask Claude to write `QA_NEW=1` into `qa` (writes still off) | Refused with **no dialog**; the value `1` is never echoed back |
| 5.14 | 5.13 | Enable writes in Settings, restart Claude Desktop, retry the write | Dialog says **create** and names `QA_NEW`, **without showing the value**. Allow → saved |
| 5.15 | 5.14 | Ask Claude to change `QA_NEW` to `2` | Dialog says **update**. Allow → value changes |
| 5.16 | 5.15 | Enable deletes, restart, ask Claude to delete `QA_NEW` | Strongest dialog. Allow → variable gone **and** an `enc_state.json.bak.*` exists in the data dir |
| 5.17 | 5.16 | Settings → turn the MCP master switch **off**, Save, restart Claude Desktop, run `/mcp` | envyou advertises **no tools**; any request is refused. This is the v0.1.4 fix — tools still listed here is a **P1** |
| 5.18 | 5.17 | Re-enable MCP, restart Claude Desktop | Tools return; a read still requires approval |
| 5.19 | 5.18 | Click **Unlink Claude Desktop** | Only the `envyou` entry is removed; the unrelated server from 5.3 survives |
| 5.20 | 5.19 | Click **Unlink** again | Reports "nothing to remove"; no crash, no config damage |

### 6. MCP — Claude Code

`MANUAL REQUIRED — Claude Code`

| # | Precondition | Action | Expected |
|---|---|---|---|
| 6.1 | envyou installed, MCP enabled | Settings → **Copy command** | Clipboard holds `claude mcp add --transport stdio envyou -- "<abs path>" --mcp` with the path quoted |
| 6.2 | 6.1 | Paste and run it in a terminal, then `claude mcp list` | envyou is registered and listed |
| 6.3 | 6.2 | In Claude Code, run `/mcp` | envyou's tools are listed, matching the current policy |
| 6.4 | 6.3 | Ask "read QA_DUMMY from qa" | Approval dialog names the client as **Claude Code**; Allow returns only that value |
| 6.5 | 6.4 | Deny a read | No value; refusal reported |
| 6.6 | envyou installed at a path **containing a space** | Repeat 6.1–6.2 | The quoted command registers correctly; tools work |
| 6.7 | envyou installed under a **non-ASCII (e.g. Korean) username** | Repeat 6.1–6.2 | Registers and works; no encoding error |
| 6.8 | `claude` **not** on PATH | Click **Link automatically** | A clear error saying `claude` was not found — not a silent failure or a crash |
| 6.9 | 6.3 | Turn the MCP master switch **off**, restart Claude Code, run `/mcp` | No envyou tools; requests refused |

### 7. Approval dialog
- [ ] New install: MCP master switch is **OFF**; with it off, Claude sees **no
  envyou tools at all** and any call is refused
- [ ] Toggle enable + reads; set an approval timeout; **Save** → reopen Settings
  and confirm the values persisted
- [ ] The long Settings dialog scrolls — Save/Cancel always reachable
- [ ] The data-flow note states approved values go to the AI provider (no "never leaves")
- [ ] "read my-app's `API_URL`" → dialog names the client, project, and the exact
  variable; **Allow** returns only that value
- [ ] Several vars → dialog lists all names + count; credential-looking names show
  `⚠ looks sensitive`
- [ ] "read everything" → refused (must name variables; no wildcard), no dialog
- [ ] **Deny** → no value returned; nothing in the transcript
- [ ] With writes **off**, a write attempt is refused with no dialog and the value
  is never echoed
- [ ] Enable writes → dialog names create-vs-update, does **not** show the value
- [ ] Enable deletes → strongest dialog; on Allow the variable is removed **and**
  an encrypted `enc_state.json.bak.*` backup exists
- [ ] Timeout with no answer → auto-denied (no hang, no leak)
- [ ] Kill the dialog / envyou mid-request → denied, not granted
- [ ] `envyou --mcp` writes **only** JSON-RPC to stdout:
  `printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize"}' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' | envyou --mcp`
  → every stdout line parses as JSON; ids echo

### 8. Never-share
- [ ] Add a name to **Never share**; ask Claude to read it → reported blocked and
  **no approval dialog appears**
- [ ] Requesting a never-share name alongside a normal one returns only the normal one
- [ ] A never-share name cannot be **written** or **deleted** by Claude either

### 9. Audit log
- [ ] After a few requests, **View audit log** shows client · tool · outcome ·
  names with timestamps and **no values**; "Clear" empties it
- [ ] Inspect `<data dir>/mcp_audit.jsonl` — confirm it contains no variable values

### 10. License activation
- [ ] `MANUAL REQUIRED` — **Activate Pro** with a real email + code → Pro unlocks; caps lift
- [ ] Code field auto-formats to `ENVY-XXXX-XXXX-…` while typing; lowercase /
  no-hyphen paste still activates
- [ ] Wrong email shows "registered to a different email address" (not a raw code)
- [ ] Hand-edit local state to `isPro:true` with no/invalid certificate → relaunch
  drops back to Free (re-verification wins)
- [ ] **Advanced → paste certificate** with a valid cert → Pro unlocks offline;
  garbage cert is rejected
- [ ] Deep link `envyou://activate?email=…&code=…` pre-fills and activates
- [ ] `MANUAL REQUIRED` — Activation RPC, in the Supabase SQL editor:
  - [ ] Unknown code → `{ok:false, code:"LICENSE_NOT_FOUND"}`
  - [ ] Right code, wrong email → `{ok:false, code:"EMAIL_MISMATCH"}`
  - [ ] Valid code + email → `{ok:true, signed_certificate:"…"}`,
    `activation_count` +1, `last_activated_at` set
  - [ ] `activation_count == max_activations` → `TOO_MANY_ACTIVATIONS`
  - [ ] `status != 'active'` → `LICENSE_INACTIVE`
  - [ ] `license_status_by_txn(<txn>)` returns `{found:true, license_code, email, tier}`

### 11. Paddle purchase / refund

`MANUAL REQUIRED — Paddle sandbox checkout`. Run the **whole** sequence in
order — the refund steps only mean something after a real issuance.
See [`PADDLE_WEBHOOK.md`](PADDLE_WEBHOOK.md) for operator commands.

| # | Precondition | Action | Expected |
|---|---|---|---|
| 11.1 | Sandbox Paddle + webhook deployed | On the landing page, click a Pro **Buy** button | Email modal opens; email is required and must be confirmed |
| 11.2 | 11.1 | Submit the form | Paddle opens with `customer.email`, `customData.license_email`, and `successUrl` = `https://envyou.dev/success` |
| 11.3 | 11.2 | Complete the sandbox payment | Payment succeeds; redirected to the success page |
| 11.4 | 11.3 | Watch the webhook logs | `transaction.completed` received, signature verified, license minted. **No license code appears in plaintext in the logs** |
| 11.5 | 11.4 | Check Supabase `licenses` | One row: `status=active`, correct email, correct `paddle_transaction_id` |
| 11.6 | 11.3 | Wait on the success page ~1 min | The `ENVY-…` code appears with Copy + Activate deep link |
| 11.7 | 11.4 | Check the inbox | Email arrives with the short code and the deep link; the buyer email renders as text (no raw HTML injection) |
| 11.8 | 11.6 | Activate in the app with that email + code | Pro unlocks; caps lift |
| 11.9 | 11.8 | Disconnect the network, relaunch the app | Still Pro — the stored certificate verifies offline |
| 11.10 | 11.5 | Re-deliver the same `transaction.completed` from the Paddle dashboard | **No second license row.** The same code is re-sent; response is 200 |
| 11.11 | Any | Send a `transaction.completed` for a **non-Pro price** | 200 + an `ALERT` log; no license created |
| 11.12 | 11.5 | Run `lookup-license`, `resend-license`, `reset-activations` | Each behaves as documented; codes redacted in output |
| 11.13 | 11.5 | Issue a **partial** refund in Paddle | License stays `active`; log says the partial refund was ignored. Revoking here is a **P0** |
| 11.14 | 11.5 | Issue a **full** refund | Row flips to `status=revoked`; webhook returns 200 |
| 11.15 | 11.14 | Re-deliver the same refund event | 200, "already revoked", **no second write** |
| 11.16 | 11.14 | Try to activate that code in a fresh app install | Refused — `LICENSE_INACTIVE`, not a Pro unlock |
| 11.17 | Hard to stage; **skip unless you can replay events out of order** | Deliver an `adjustment.created` refund for a transaction whose license row does not exist yet | Webhook returns **503** (retry), not 200. A 200 here is a **P0**: the later mint would leave a refunded purchase active |

> 11.17 is the race the v0.1.4 webhook fix exists for. It is covered by the
> automated test `refund_before_mint_is_transient_so_paddle_retries`, so treat
> the manual run as a bonus rather than a blocker if you cannot reorder events.

### 12. Offline behaviour
- [ ] Activate, then relaunch with **no network** → still Pro (stored certificate
  re-verifies offline)
- [ ] With no network, activation shows the "couldn't reach the activation
  server" message, not a crash or a raw error
- [ ] All local features (projects, import/export, generator, MCP) work offline

### 13. Upgrade / migration
- [ ] Install the previous release, create data, then install this build over it
  → all projects and variables survive, still Pro if it was Pro
- [ ] A vault created by the previous release opens without a re-key prompt
- [ ] Settings added since the previous release appear at their defaults rather
  than blanking existing settings

### 14. Uninstall / reinstall
- [ ] Uninstall leaves `<data dir>` intact (the vault is the user's data)
- [ ] Reinstalling picks the existing vault back up, still Pro
- [ ] Deleting the data dir and relaunching yields a clean first-run state

---

## Packaging (.mcpb) — see `packaging/mcpb/README.md`
- [ ] `cargo build --release --bin envyou --manifest-path src-tauri/Cargo.toml` then
  `scripts/build-mcpb.sh --binary <bin> --os <darwin|win32>` produces
  `dist/envyou-<os>.mcpb` + `.sha256`
- [ ] `npx @anthropic-ai/mcpb validate packaging/mcpb/manifest.json` passes
- [ ] `MANUAL REQUIRED` — double-clicking the `.mcpb` installs it into Claude
  Desktop and the tools work
- [ ] The bundle contains **only** `manifest.json`, `server/<binary>` and the
  optional icon — no `.env`, no keys, no test fixtures, no `node_modules`
- [ ] The bundle's filename says `UNSIGNED` if and only if it is unsigned

---

## Release gate

### RC (QA build) — allowed today

An RC may ship to testers when **all automated suites pass** and the artifacts
are named `UNSIGNED-…` / `…-UNSIGNED.mcpb`. Nothing else is required — that is
the point of an RC.

Build one with the `Release` / `Build .mcpb` workflows via **workflow_dispatch**
(mode `rc`). RC artifacts are workflow artifacts; they are never attached to a
GitHub Release.

### Production release — currently BLOCKED

A production release requires **every** line below. A tag push fails at
preflight until the signing rows are satisfied, which is the intended state
while the certificates do not exist.

| Requirement | Status |
|---|---|
| P0 count = 0 | ✅ as of 2026-08-26 |
| P1 count = 0 | ❌ code signing (below) |
| `cargo fmt --all -- --check` | ✅ |
| `cargo clippy --workspace --all-targets --all-features -D warnings` | ✅ |
| Rust tests (workspace, all features) | ✅ 142 |
| JS tests (`node test/devtools.test.js`) | ✅ 91 |
| Webhook tests | ✅ 16 |
| Version consistency (`release-preflight.sh --version-only`) | ✅ |
| `license_tool checkkey` prints MATCH ✓ | ⬜ needs the production signing key |
| Windows manual QA PASS | ⬜ |
| macOS manual QA PASS | ⬜ |
| Claude Desktop QA PASS | ⬜ |
| Claude Code QA PASS | ⬜ |
| Paddle sandbox QA PASS | ⬜ |
| Windows **signed** installer | ❌ no certificate |
| macOS **signed + notarized** installer | ❌ no certificate |
| **Signed** `.mcpb` (both platforms) | ❌ no certificate |

**Linux** is not code-signed and is not expected to be: the AppImage/deb are
published unsigned, which is normal for the format. Linux therefore does not
gate a production release, and `release-preflight.sh --platform linux` checks
nothing.

Never satisfy a signing row with a self-signed certificate, and never add a
workflow path that publishes unsigned installers. If the certificates are not
ready, the honest outcome is that production release stays blocked and testers
keep using RC builds.

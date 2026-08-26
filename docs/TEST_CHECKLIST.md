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
- [ ] Add a project + variable, quit, relaunch → data is still there
- [ ] `<data dir>/enc_state.json` is unreadable as plaintext (no key names visible)
- [ ] Set a master password → relaunch prompts to unlock; wrong password is refused
- [ ] Correct password unlocks and all data is intact
- [ ] `MANUAL REQUIRED` — **rename the machine** (Windows: rename the PC and
  reboot) → the vault still opens. This is the regression that locked users out
  before v0.1.4.
- [ ] Kill the app mid-save (repeatedly) → the vault still opens on relaunch;
  no `enc_state.json.tmp.*` files are left in the data dir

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
- [ ] `MANUAL REQUIRED — Claude Desktop` (macOS / Windows only)
- [ ] **Link** writes an `envyou` entry into `claude_desktop_config.json`; a
  pre-existing unrelated server is preserved and a timestamped `.bak` is created
- [ ] Restart Claude Desktop → envyou tools appear
- [ ] **Unlink** removes only the `envyou` entry; a second Unlink reports
  "nothing to remove"
- [ ] Installing `dist/envyou-<os>.mcpb` registers the server without editing config

### 6. MCP — Claude Code
- [ ] `MANUAL REQUIRED — Claude Code`
- [ ] **Copy command** yields
  `claude mcp add --transport stdio envyou -- "<abs path>" --mcp`, quoted if the
  path has spaces; pasting it registers envyou
- [ ] **Link automatically** runs it in-app; if `claude` isn't on PATH the error says so
- [ ] `claude mcp list` shows envyou; inside Claude Code `/mcp` lists its tools
- [ ] A path with a space and a non-ASCII (e.g. Korean) username both work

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
- [ ] `MANUAL REQUIRED — Paddle sandbox checkout` — test purchase → email arrives
  with a short `ENVY-…` code + deep link
- [ ] Re-deliver the same `transaction.completed` → no second license; code re-sent
- [ ] Transaction with no Pro price → 200 + `ALERT` log, no license
- [ ] `lookup-license` / `resend-license` / `reset-activations` CLI behave
- [ ] Refund the sandbox purchase → license flips to `revoked`; a subsequent
  activation attempt is refused
- [ ] A Pro **Buy** button opens the email modal; email is required + confirmed
- [ ] Paddle opens with `customer.email`, `customData.license_email`, and
  `successUrl` = `https://envyou.dev/success`
- [ ] Success page shows the code (Copy + Activate deep link) within ~a minute;
  falls back to "check your email" on timeout / missing `_ptxn`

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
- [ ] **Known gap:** without signing secrets the `mcpb.yml` workflow still
  produces an *unsigned* bundle under the same filename and stays green. Until
  the artifact name distinguishes signed from unsigned, confirm by hand which
  one a release actually shipped.

# envyou v0.1.4 — Security & Stability

A hardening release. No new features: this one closes correctness and safety
gaps found in a full-codebase QA pass, and puts the regression tests that guard
them into CI so they stay closed.

**Everyone on v0.1.3 should update.** Two of these fixes can affect your data.

## 🔒 Security

- **The MCP master switch is now actually enforced.** Turning MCP access off in
  Settings previously left the server running with access enabled. It is now
  honored end to end: with the switch off, envyou advertises **no tools at all**
  to Claude and refuses every call, without ever showing an approval dialog.
- **Never-share now covers writes and deletes**, not only reads. A name on the
  never-share list cannot be modified or removed by an AI either.
- **Safe shell export.** `export KEY=…` output is single-quoted, so a value
  containing shell metacharacters is restored as text instead of being
  interpreted when the file is sourced. Verified by a test that sources the
  generated script with a real shell and compares every value byte for byte.
- **Approval dialogs sanitize untrusted text.** The client name and stated reason
  come from the AI client; they are stripped of control characters and length
  capped so they cannot dress up a prompt to look like envyou's own words.
- **Claude Desktop config is written safely** — backed up first, written
  atomically, and never clobbering other MCP servers when the file can't be read.
- Blank and whitespace-padded variable names are rejected, and the MCP stdio loop
  survives a non-UTF-8 line instead of dropping the connection.

## 🗄️ Vault integrity

- **Your vault no longer depends on your computer's name.** The device key was
  derived from the hostname, so renaming a PC (or a container with a changing
  hostname) could lock the vault out of itself. The key now comes from a
  persisted per-install secret. **Existing vaults are migrated automatically** on
  first launch — nothing to do.
- **No more lost edits between the app and Claude.** The GUI and the `--mcp`
  process each did an unsynchronized read-modify-write on the same file, so a
  concurrent edit could be silently discarded. Both paths now hold a
  cross-process lock for the whole cycle.
- **Durable saves.** The vault is flushed to disk before the atomic rename, so a
  crash or power loss can't leave a truncated or empty vault. An unreadable
  vault is now reported as an error instead of being treated as empty — which
  could previously let the next save overwrite real data with nothing.
- A device-keyed process can no longer overwrite a password-protected vault and
  silently strip its protection.

## 💳 Payments

- **Refunds can't be lost to a race.** A refund or chargeback that arrives before
  its license row exists is no longer acknowledged as handled; Paddle re-delivers
  it until the license exists to revoke. Replays are idempotent.
- **Partial refunds no longer revoke a paid license.** Chargebacks still do.
- License codes are redacted in logs, buyer email is escaped in the email body,
  signature verification accepts multiple `h1` values (secret rotation), and the
  server handles requests on a worker pool so one stalled client can't wedge
  issuance.

## 🐛 Other fixes

- `.env` parsing (quoted-value inline comments, escaped quotes), Docker Compose
  YAML typing, and generated-password character distribution.
- UI: no double-wired listeners on retry, the diff modal reads live state, the
  variable counter no longer shows a stale count, and Smart Import can't be
  double-submitted.

## 🧪 Testing

- Regression tests added for every fix above, including a real-shell export
  round-trip, concurrent writes from two processes, vault corruption handling,
  and the full refund race → revoke → replay sequence.
- **CI now runs the JavaScript and webhook suites**, which it previously never
  did — those suites hold the shell-injection and refund-race regressions, so a
  green build had not been proving they still pass.

## ⚠️ Known limitations

- Installers are **not code-signed** yet. Windows SmartScreen will warn; macOS
  bundles are not published.
- A license certificate is a bearer token: it is not bound to the activating
  device by default, and expiry is checked against the local clock. Copying a
  certificate to another machine, or moving the clock back on an annual license,
  is not currently prevented. Lifetime licenses have no expiry to roll back.

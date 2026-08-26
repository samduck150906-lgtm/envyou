# envyou v0.1.4 RC — manual QA record

Fill this in **while testing**, not afterwards. One sheet per tester per OS.

An empty box means "not yet run" and is a perfectly good answer. Ticking a box
you did not actually perform is the only way to make this document harmful — it
converts "we don't know" into "we verified", and the whole point of the sheet is
to keep those apart.

Detailed steps live in [`TEST_CHECKLIST.md`](TEST_CHECKLIST.md). This file is
the **result log**.

---

## Environment

| Field | Value |
|---|---|
| OS + version | |
| envyou version | `0.1.4` |
| Build SHA | |
| Artifact filename | |
| Artifact SHA-256 | |
| Signed? | `UNSIGNED (RC)` / `signed` |
| Claude Desktop version | |
| Claude Code version | |
| Tester | |
| Date | |

> RC artifacts are named `UNSIGNED-…` or `…-UNSIGNED.mcpb`. If the filename does
> not say UNSIGNED and you did not get it from a signed production release,
> **stop and find out where it came from** before installing it.

---

## Summary

| | Count |
|---|---|
| Passed | |
| Failed | |
| Blocked (couldn't run) | |
| Not run | |

**Verdict:** `PASS` / `FAIL` / `INCOMPLETE`

---

## Results

Mark each area from `TEST_CHECKLIST.md`. `n/a` is valid (e.g. Claude Desktop on
Linux, which has no official config location).

| # | Area | Result | Notes |
|---|---|---|---|
| 1 | Install / first launch | | |
| 2 | Vault | | |
| 3 | Projects | | |
| 4 | Import / export | | |
| 5 | MCP — Claude Desktop | | |
| 6 | MCP — Claude Code | | |
| 7 | Approval dialog | | |
| 8 | Never-share | | |
| 9 | Audit log | | |
| 10 | License activation | | |
| 11 | Paddle purchase / refund | | |
| 12 | Offline behaviour | | |
| 13 | Upgrade / migration | | |
| 14 | Uninstall / reinstall | | |

---

## Failures

One block per failure. Copy the block as many times as needed.

```
### F1
Area:
Step (from TEST_CHECKLIST):
Precondition that was in place:
What I did:
What I expected:
What actually happened:
Reproducible?           always / sometimes / once
Severity:               P0 (data loss / secret leak / cannot ship)
                        P1 (blocks release, no data risk)
                        P2 (should fix, can ship)
                        P3 (cosmetic)
Screenshot / log path:
```

> **Never paste a real secret value** into this file — not in a note, not in a
> screenshot. Use a throwaway variable like `QA_DUMMY=hello-world` for anything
> that will be photographed or copied into a bug report.

---

## Sign-off

A release candidate is only "QA passed" when every applicable area is `PASS`
and there are **no open P0 or P1 failures**.

| | Name | Date |
|---|---|---|
| Windows QA | | |
| macOS QA | | |
| Claude Desktop QA | | |
| Claude Code QA | | |
| Paddle sandbox QA | | |

#!/usr/bin/env bash
#
# release-preflight.sh — refuse to build a release that would mislead a buyer.
#
# Two modes:
#   --mode rc          A QA build. Unsigned is fine; artifacts must be named so
#                      nobody can mistake them for a shipping build.
#   --mode production  A real release. Every required signing secret must be
#                      present, or this exits non-zero and the release stops.
#
# The point is the production mode. Before this script existed, a tag pushed
# with no signing secrets configured produced UNSIGNED installers under the
# normal filenames, attached them to a GitHub Release, and reported success —
# so "the release is green" said nothing about whether it was signed.
#
# Usage:
#   scripts/release-preflight.sh --mode <rc|production> [--platform <darwin|win32|linux|all>]
#   scripts/release-preflight.sh --version-only      # just the version cross-check
#
# Secrets are checked for PRESENCE ONLY. This script never prints a secret
# value, and never writes one to the job log or the step summary.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

MODE=""
PLATFORM="all"
VERSION_ONLY=0

while [ $# -gt 0 ]; do
  case "$1" in
    --mode)       MODE="$2"; shift 2 ;;
    --platform)   PLATFORM="$2"; shift 2 ;;
    --version-only) VERSION_ONLY=1; shift ;;
    -h|--help)    grep '^#' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

FAILURES=0
note()  { printf '  %s\n' "$*"; }
good()  { printf '  ok    %s\n' "$*"; }
bad()   { printf '  FAIL  %s\n' "$*"; FAILURES=$((FAILURES + 1)); }
warn()  { printf '  warn  %s\n' "$*"; }
head2() { printf '\n== %s ==\n' "$*"; }

# ---------------------------------------------------------------------------
# 1. Version consistency
#
# Every place that declares the *product* version must agree. Historical
# version numbers in changelogs and release notes are not product declarations
# and are deliberately not checked.
# ---------------------------------------------------------------------------
head2 "Version consistency"

read_version() {
  python3 - "$@" <<'PY'
import json, re, sys
kind, path = sys.argv[1], sys.argv[2]
try:
    text = open(path, encoding="utf-8").read()
except FileNotFoundError:
    print("MISSING"); raise SystemExit
if kind == "toml":
    m = re.search(r'^\s*version\s*=\s*"([^"]+)"', text, re.M)
    print(m.group(1) if m else "UNPARSEABLE")
else:
    try:
        print(json.loads(text).get("version", "ABSENT"))
    except Exception:
        print("UNPARSEABLE")
PY
}

WORKSPACE_VERSION="$(read_version toml Cargo.toml)"
declare -a MISMATCH=()

check_version() {
  local label="$1" found="$2"
  if [ "$found" = "$WORKSPACE_VERSION" ]; then
    good "$label = $found"
  else
    bad "$label = $found (workspace Cargo.toml says $WORKSPACE_VERSION)"
    MISMATCH+=("$label")
  fi
}

note "workspace version: $WORKSPACE_VERSION"
check_version "src-tauri/tauri.conf.json"     "$(read_version json src-tauri/tauri.conf.json)"
check_version "packaging/mcpb/manifest.json"  "$(read_version json packaging/mcpb/manifest.json)"

# The lockfile records the built crate versions; a stale lock means the built
# artifact carries a different version than the manifests claim.
for crate in envyou envyou-core; do
  locked="$(python3 - Cargo.lock "$crate" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'\[\[package\]\]\nname = "%s"\nversion = "([^"]+)"' % re.escape(sys.argv[2]), text)
print(m.group(1) if m else "ABSENT")
PY
)"
  check_version "Cargo.lock ($crate)" "$locked"
done

if [ "$VERSION_ONLY" = "1" ]; then
  echo
  if [ "$FAILURES" -gt 0 ]; then
    echo "version check FAILED (${FAILURES} mismatch(es): ${MISMATCH[*]})"
    exit 1
  fi
  echo "version check passed ($WORKSPACE_VERSION)"
  exit 0
fi

if [ -z "$MODE" ]; then
  echo "error: --mode <rc|production> is required (or pass --version-only)" >&2
  exit 2
fi
case "$MODE" in
  rc|production) ;;
  *) echo "error: --mode must be 'rc' or 'production' (got '$MODE')" >&2; exit 2 ;;
esac

# ---------------------------------------------------------------------------
# 2. Required release files
# ---------------------------------------------------------------------------
head2 "Required files"

for f in \
  "docs/release-notes-v${WORKSPACE_VERSION}.md" \
  "packaging/mcpb/manifest.json" \
  "scripts/build-mcpb.sh" \
  "docs/TEST_CHECKLIST.md" \
  "README.md"
do
  if [ -f "$f" ]; then good "$f"; else bad "missing $f"; fi
done

# ---------------------------------------------------------------------------
# 3. Working tree
# ---------------------------------------------------------------------------
head2 "Working tree"

if git rev-parse --git-dir >/dev/null 2>&1; then
  if [ -n "$(git status --porcelain)" ]; then
    if [ "$MODE" = "production" ]; then
      bad "working tree is dirty; a production release must build exactly what is committed"
      git status --short | sed 's/^/        /'
    else
      warn "working tree is dirty (allowed for an RC build)"
    fi
  else
    good "clean"
  fi
else
  warn "not a git repository; skipping cleanliness check"
fi

# ---------------------------------------------------------------------------
# 4. Signing configuration
#
# Presence only — never the value. A secret that is set but empty counts as
# missing, which is what an unset GitHub secret expands to.
# ---------------------------------------------------------------------------
head2 "Signing configuration ($MODE, platform: $PLATFORM)"

APPLE_SECRETS=(
  APPLE_CERTIFICATE_P12_BASE64
  APPLE_CERTIFICATE_PASSWORD
  APPLE_SIGNING_IDENTITY
  APPLE_ID
  APPLE_TEAM_ID
  APPLE_APP_PASSWORD
)
WINDOWS_SECRETS=(
  WINDOWS_CERT_PFX_BASE64
  WINDOWS_CERT_PASSWORD
)

missing_for() {
  # Echoes the names of unset/empty vars among "$@". Values are never touched.
  local out=()
  for name in "$@"; do
    if [ -z "${!name:-}" ]; then out+=("$name"); fi
  done
  printf '%s\n' "${out[@]:-}"
}

report_group() {
  local label="$1"; shift
  local -a names=("$@")
  local -a missing=()
  for name in "${names[@]}"; do
    if [ -n "${!name:-}" ]; then
      printf '  %-32s SET\n' "$name:"
    else
      printf '  %-32s MISSING\n' "$name:"
      missing+=("$name")
    fi
  done
  if [ "${#missing[@]}" -gt 0 ]; then
    if [ "$MODE" = "production" ]; then
      bad "$label signing is not configured (${#missing[@]} secret(s) missing) — production release refused"
    else
      warn "$label signing is not configured; this build will be marked UNSIGNED"
    fi
    return 1
  fi
  good "$label signing configured"
  return 0
}

APPLE_OK=1
WINDOWS_OK=1

case "$PLATFORM" in
  darwin) report_group "macOS" "${APPLE_SECRETS[@]}" || APPLE_OK=0 ;;
  win32)  report_group "Windows" "${WINDOWS_SECRETS[@]}" || WINDOWS_OK=0 ;;
  linux)
    note "Linux artifacts are not code-signed by design (AppImage); nothing to check."
    ;;
  all)
    report_group "macOS" "${APPLE_SECRETS[@]}" || APPLE_OK=0
    report_group "Windows" "${WINDOWS_SECRETS[@]}" || WINDOWS_OK=0
    ;;
  *) echo "error: --platform must be darwin|win32|linux|all (got '$PLATFORM')" >&2; exit 2 ;;
esac

# ---------------------------------------------------------------------------
# 4b. Windows INSTALLER signing is configured in tauri.conf.json, not by a
# secret. Tauri signs the .msi using `bundle.windows.certificateThumbprint`;
# the WINDOWS_CERT_* secrets only sign the raw binary inside the .mcpb. Without
# this check, setting the secrets but forgetting the thumbprint would produce an
# UNSIGNED installer in a green production release — the exact failure mode this
# script exists to prevent.
# ---------------------------------------------------------------------------
if [ "$PLATFORM" = "win32" ] || [ "$PLATFORM" = "all" ]; then
  THUMBPRINT="$(python3 - src-tauri/tauri.conf.json <<'THUMB'
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception:
    print(""); raise SystemExit
print((d.get("bundle", {}).get("windows", {}) or {}).get("certificateThumbprint", "") or "")
THUMB
)"
  if [ -n "$THUMBPRINT" ]; then
    good "tauri.conf.json declares bundle.windows.certificateThumbprint (installer signing)"
  else
    printf '  %-32s %s\n' "windows installer signing:" "NOT CONFIGURED"
    if [ "$MODE" = "production" ]; then
      bad "bundle.windows.certificateThumbprint is unset in src-tauri/tauri.conf.json — the .msi would ship UNSIGNED"
      WINDOWS_OK=0
    else
      warn "the Windows installer will be UNSIGNED (no certificateThumbprint)"
      WINDOWS_OK=0
    fi
  fi
fi

# Expose the outcome to a calling workflow without printing anything sensitive.
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  {
    echo "apple_signing=$([ "$APPLE_OK" = 1 ] && echo configured || echo missing)"
    echo "windows_signing=$([ "$WINDOWS_OK" = 1 ] && echo configured || echo missing)"
    echo "version=$WORKSPACE_VERSION"
  } >> "$GITHUB_OUTPUT"
fi

# ---------------------------------------------------------------------------
# Verdict
# ---------------------------------------------------------------------------
echo
if [ "$FAILURES" -gt 0 ]; then
  echo "PREFLIGHT FAILED — $FAILURES blocking problem(s)."
  if [ "$MODE" = "production" ]; then
    cat <<'EOF'

A production release must ship signed artifacts. If the signing certificates
do not exist yet, that is the correct outcome: production release is BLOCKED
until they do. Build a QA candidate instead:

    scripts/release-preflight.sh --mode rc

RC artifacts are named *-UNSIGNED and are never attached to a GitHub Release.
Do not work around this with a self-signed certificate.
EOF
  fi
  exit 1
fi

echo "PREFLIGHT PASSED — mode=$MODE version=$WORKSPACE_VERSION"
if [ "$MODE" = "rc" ] && { [ "$APPLE_OK" = 0 ] || [ "$WINDOWS_OK" = 0 ]; }; then
  cat <<'EOF'

  UNSIGNED BUILD
  NOT FOR PUBLIC DISTRIBUTION
  FOR QA ONLY
EOF
fi

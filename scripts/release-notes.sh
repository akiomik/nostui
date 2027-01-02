#!/usr/bin/env bash
# Prints what the GitHub release page says about one section of CHANGELOG.md.
#
#   scripts/release-notes.sh 0.2.0 v0.2.0     # the section of 0.2.0
#   scripts/release-notes.sh Unreleased main  # what the next release has so far
#
# The second argument is the tag or branch that links into the repository point at.
set -euo pipefail

section="$1"
ref="$2"
blob="https://github.com/akiomik/nostui/blob/${ref}"
changelog="$(dirname "$0")/../CHANGELOG.md"

# GitHub turns every line break in a release body into one on the page, so lines
# wrapped in the file are joined here. Code blocks stay as they are.
body="$(awk -v section="$section" '
  function flush() { if (text != "") print text; text = "" }
  /^```/ || /^ +```/ { if (found) { flush(); print }; fenced = !fenced; next }
  fenced { if (found) print; next }
  /^## / { flush(); found = index($0, "## [" section "]") == 1; next }
  /^\[[^]]+\]: / { flush(); next }
  !found { next }
  /^ *$/ { flush(); print ""; next }
  /^#/ { flush(); print; next }
  /^ *([-*+]|[0-9]+\.) / || /^ *[>|]/ { flush(); text = $0; next }
  text != "" { sub(/^ +/, ""); text = text " " $0; next }
  { text = $0 }
  END { flush() }
' "$changelog" | sed -E "s@\]\(([A-Za-z0-9_./-]+)(#[^)]*)?\)@](${blob}/\1\2)@g")"

if [ -z "${body//[[:space:]]/}" ]; then
  echo "CHANGELOG.md has nothing under ## [${section}]" >&2
  exit 1
fi

if [[ "$body" == *'**Breaking:**'* ]]; then
  printf 'An entry that opens with **Breaking** can need something from you. The [migration guide](%s/docs/MIGRATION_GUIDE.md) says what.\n\n' "$blob"
fi
# `$(...)` drops the blank lines at the end, and this the ones at the start.
sed '/./,$!d' <<< "$body"

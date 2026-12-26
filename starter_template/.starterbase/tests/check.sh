#!/usr/bin/env bash
# Checks this starter, or a silicon made from it. GitHub runs it on every pull request.
#
# Use: bash .starterbase/tests/check.sh            with the starter and silicon you have installed
#      bash .starterbase/tests/check.sh --pinned   with the versions GitHub uses (Linux x86_64)
#
# It reads what Git has, committed or staged, so stage your changes first. It works in a temporary
# folder, starts no silicon, signs in nowhere, needs no token and never shows one.
set -euo pipefail

case "$*" in ''|--pinned) ;; *) echo 'Use: bash .starterbase/tests/check.sh [--pinned]' >&2; exit 2 ;; esac
cd "$(dirname "$0")/../.."
top=$(git rev-parse --show-toplevel) || { echo 'Run this in a Git project.' >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export SILICON_HOME="$work/home" STARTER_NO_DAEMON=1
mkdir "$SILICON_HOME"

failed=0
problem() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::$*"; else echo "FAILED: $*"; fi
  failed=1
}

# Reads a silicon.yaml and prints a copy that Stemcell can check: an empty ID becomes si:test, and
# the token becomes "placeholder". Ends with 3 if there was a real token. An empty token, the word
# placeholder, and an expression (! or {) that reads the token from elsewhere are fine.
without_token() {
  awk '
    function value_of(text,  quote, end) {
      gsub(/^[ \t]+|[ \t]+$/, "", text)
      quote = substr(text, 1, 1)
      if (quote == "\"" || quote == "\047") {
        end = index(substr(text, 2), quote)
        return end ? substr(text, 2, end - 1) : text
      }
      sub(/(^|[ \t]+)#.*$/, "", text)
      return text
    }
    function real(text,  parts, count, i) {
      count = split(value_of(text), parts, "!>>")
      for (i = 1; i <= count; i++) {
        text = value_of(parts[i])
        if (text !~ /^[!{]/ && text !~ /^(null|~|placeholder)?$/) return 1
      }
      return 0
    }
    { sub(/\r$/, "") }
    /^[ \t]*(#.*)?$/ { print; next }
    { match($0, /^ */); level = RLENGTH }
    # Written in an unusual way, a token cannot be read here. Then it counts as a real one.
    below && level > below { found = 1 }
    { below = 0 }
    level == 0 {
      inside = ($0 ~ /^["\047]?silicon["\047]?[ \t]*:/)
      first = 0
      if (inside && $0 ~ /token/) found = 1
    }
    inside && level && !first { first = level }
    inside && match($0, /^[ \t]*(-[ \t]+)*["\047]?([A-Za-z0-9_-]*_)?token["\047]?[ \t]*:/) {
      rest = substr($0, RLENGTH + 1)
      if (real(rest)) found = 1
      if (value_of(rest) == "") below = level
      if (level == first && $0 ~ /^ *["\047]?token/) {
        print substr($0, 1, level) "token: placeholder"
        next
      }
    }
    inside && level == first && match($0, /^ *["\047]?id["\047]?[ \t]*:/) {
      if (value_of(substr($0, RLENGTH + 1)) ~ /^(null|~)?$/) {
        print substr($0, 1, level) "id: si:test"
        next
      }
    }
    { print }
    END { exit found ? 3 : 0 }
  '
}

# compile NAME FOLDER: lets Stemcell check the silicon.yaml in a temporary folder.
compile() {
  without_token < "$2/silicon.yaml" > "$work/silicon.yaml" || {
    problem "$1 has a real token in it. Take the token out of .starterbase, and get a new one for that silicon."
    return
  }
  cp "$work/silicon.yaml" "$2/silicon.yaml"
  echo "Stemcell checks $1:"
  (cd "$2" && silicon compile silicon.yaml) || problem "Stemcell does not accept $1."
}

# make NAME [OPTIONS]: makes a silicon from the recipe alone, then checks it.
make() {
  local name=$1 folder
  shift
  folder=$(mktemp -d "$work/made.XXXXXX")
  cp -R "$project/.starterbase" "$folder/"
  if (cd "$folder" && starter seed --defaults "$@" </dev/null >/dev/null); then
    compile "the silicon.yaml made with $name" "$folder"
  else
    problem "The recipe does not work with $name."
  fi
}

# 1. Nothing private is in Git. If something is, stop here.
advice='Do not push it. If it is pushed already, get a new token for this silicon, because Git keeps the old one.'
if [ -n "$(git ls-files -- .starterbase/.state)" ]; then
  problem ".starterbase/.state is in Git. It holds your answers, and the token is one of them. $advice"
fi
if git ls-files --error-unmatch silicon.yaml >/dev/null 2>&1 &&
  ! git show :./silicon.yaml | without_token >/dev/null; then
  problem "silicon.yaml is in Git with a real token in it. $advice"
fi
files=$(git grep --cached -lE 'stk-[0-9a-f]{8,}' -- . ':!.starterbase/.state' || true)
if [ -n "$files" ]; then
  problem "Git has a silicon's token (stk-...) in: ${files//$'\n'/, }. $advice"
fi
[ "$failed" = 0 ] || exit 1

# 2. The tools.
if [ "${1:-}" = --pinned ]; then
  bash .starterbase/tests/get-tools.sh "$work/tools"
  PATH="$work/tools:$PATH"
fi
for tool in starter silicon; do
  command -v "$tool" >/dev/null || { problem "$tool is not installed."; exit 1; }
  "$tool" --version
done

# From here on, only a copy of what Git has is used.
git -C "$top" checkout-index --all --prefix="$work/git/"
project=$work/git/$(git rev-parse --show-prefix)
if [ ! -f "$project/.starterbase/starter.yaml" ] && [ ! -f "$project/silicon.yaml" ]; then
  problem 'Git has no .starterbase/starter.yaml and no silicon.yaml here, so there is nothing to check.'
  exit 1
fi

# 3. The recipe is valid, and makes a silicon that Stemcell accepts: once with every default, and
#    once with each file in tests/answers.
if [ -f "$project/.starterbase/starter.yaml" ]; then
  (cd "$project" && starter seed --check) || { problem 'The recipe is not valid.'; exit 1; }
  make 'its defaults'
  for answers in "$project"/.starterbase/tests/answers/*.json; do
    [ ! -f "$answers" ] || make "${answers##*/}" --answers "$answers"
  done
fi

# 4. The silicon.yaml in Git, if there is one, still works after your own changes.
if [ -f "$project/silicon.yaml" ]; then
  compile 'the silicon.yaml in Git' "$project"
fi

[ "$failed" = 0 ] || exit 1
echo 'All checks passed.'

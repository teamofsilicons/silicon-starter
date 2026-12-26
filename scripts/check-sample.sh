#!/usr/bin/env bash
# Checks the sample starter in starter_template/, and the tests that it brings along.
# Use: cargo build -p starter && bash scripts/check-sample.sh target/debug/starter
#
# It works in a temporary folder, starts no silicon and uses no sign-in. On Linux x86_64 it downloads
# the Stemcell release that the sample's tests use. Elsewhere it uses the silicon you have installed.
set -euo pipefail

[ $# = 1 ] && [ -x "$1" ] || { echo 'Use: bash scripts/check-sample.sh PATH_TO_STARTER' >&2; exit 2; }
starter=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export SILICON_HOME="$work/home" STARTER_NO_DAEMON=1
export GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@localhost
export GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=test@localhost
mkdir "$SILICON_HOME" "$work/tools"

linux=
[ "$(uname -sm)" != 'Linux x86_64' ] || linux=1
[ -z "$linux" ] || bash starter_template/.starterbase/tests/get-tools.sh "$work/tools"
ln -sf "$starter" "$work/tools/starter"
export PATH="$work/tools:$PATH"
starter --version
silicon --version

fail() { echo "FAILED: $*" >&2; exit 1; }

cp -R starter_template "$work/sample"
rm -rf "$work/sample/.starterbase/.state"

echo
echo '1. The sample makes a silicon that Stemcell accepts, with and without Waveform.'
for waveform in true false; do
  cp -R "$work/sample" "$work/waveform-$waveform"
  cd "$work/waveform-$waveform"
  starter seed --check
  starter seed --defaults --set silicon_id=si:test --set silicon_token=placeholder \
    --set "waveform=$waveform" </dev/null
  silicon compile silicon.yaml
  for file in README.md silicon.yaml prompts/silicon.md prompts/tools.md .starterbase/.state/state.json; do
    [ -f "$file" ] || fail "$file was not made"
  done
  [ -d workspace ] && [ -d memories ] || fail 'workspace/ or memories/ was not made'
  cmp .starterbase/tests/workflow.yml .github/workflows/check-silicon.yml || fail 'the workflow was changed'
  sed -n 3p README.md | grep -Eq '^Last updated: [0-9]{4}-[0-9]{2}-[0-9]{2}$' ||
    fail 'README.md has no "Last updated" line under its title'
  if [ "$waveform" = true ]; then
    grep -q '^    - waveform$' silicon.yaml || fail 'silicon.yaml does not list Waveform'
    grep -q 'default_tts_provider: "google"' silicon.yaml || fail 'silicon.yaml has no Waveform settings'
    grep -q '^## Waveform$' prompts/tools.md || fail 'prompts/tools.md does not explain Waveform'
    grep -q Waveform README.md || fail 'README.md does not mention Waveform'
  elif grep -ril waveform README.md silicon.yaml prompts .github; then
    fail 'the files above still mention Waveform'
  fi
done

# project NAME [OPTIONS]: a new Git project with a silicon made from the sample.
project() {
  cp -R "$work/sample" "$work/$1"
  cd "$work/$1"
  shift
  git init -q -b main
  starter seed --defaults "$@" </dev/null >/dev/null
}
# check: stages everything and runs the sample's own tests.
check() {
  git add -A
  bash .starterbase/tests/check.sh >"$work/log" 2>&1
}
passes() {
  check || { cat "$work/log"; fail "$1: the check has to pass"; }
  echo "Passes: $1"
}
# fails NAME MESSAGE: the check has to fail, say why, and not show the token.
fails() {
  if check; then cat "$work/log"; fail "$1: the check has to fail"; fi
  grep -qF "$2" "$work/log" || { cat "$work/log"; fail "$1: the message has to be: $2"; }
  ! grep -qF -e "$secret" -e "$stk" "$work/log" || fail "$1: the check showed the token"
  echo "Fails:  $1"
}
# add_org_id FILE: adds a line that Stemcell no longer knows.
add_org_id() {
  awk '{ print } /^silicon:$/ { print "  org_id: test" }' "$1" >"$work/edited"
  cp "$work/edited" "$1"
}
secret=not-a-real-token
stk=stk-$(printf '%032d' 1)

echo
echo '2. The tests it brings along pass when they should.'
cp -R "$work/sample" "$work/source"
cd "$work/source"
git init -q -b main
passes 'a starter with only its source'
project starter
passes 'a starter with its files made from the defaults, as starter push saves them'
project own --set silicon_id=si:own --set "silicon_token=$secret"
echo silicon.yaml >.gitignore
passes 'a silicon that keeps silicon.yaml out of Git'

echo
echo '3. They fail when they should, and never show a token.'
project org-id-in-recipe
add_org_id .starterbase/silicon.yaml.tmpl
fails 'org_id in the recipe' 'unknown field in silicon: "org_id"'
project org-id-in-silicon
add_org_id silicon.yaml
fails 'org_id in silicon.yaml' 'Stemcell does not accept the silicon.yaml in Git'
project token-in-silicon --set silicon_id=si:own --set "silicon_token=$secret"
fails 'a token in silicon.yaml' 'silicon.yaml is in Git with a real token in it'
project state --set silicon_id=si:own --set "silicon_token=$secret"
echo silicon.yaml >.gitignore
git add -f .starterbase/.state
fails 'answers in Git' '.starterbase/.state is in Git'
project token-elsewhere
echo "$stk" >notes.md
fails 'a token in another file' "Git has a silicon's token (stk-...) in: notes.md"
project token-in-recipe
awk -v secret="$secret" '/^  silicon_token:/ { inside = 1 }
  inside && /default:/ { print "    default: " secret; inside = 0; next } { print }' \
  .starterbase/starter.yaml >"$work/edited"
cp "$work/edited" .starterbase/starter.yaml
fails 'a token in the recipe' 'made with its defaults has a real token in it'

echo
echo '4. Its workflow works in a fresh clone, with the released starter and Stemcell.'
if [ -n "$linux" ]; then
  cd "$work/starter"
  git commit -qm 'Sample starter'
  git clone -q "$work/starter" "$work/clone"
  cd "$work/clone"
  step=$(sed -n 's/^ *run: //p' .github/workflows/check-silicon.yml)
  [ -n "$step" ] || fail 'the workflow has no step to run'
  echo "$step"
  bash -e -c "$step"
else
  echo 'Skipped: the released programs it downloads run on Linux x86_64 only.'
fi

echo
echo 'The sample starter is fine.'

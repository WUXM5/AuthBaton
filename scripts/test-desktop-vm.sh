#!/bin/bash
# Test the built app against the installed desktop, entirely inside a disposable VM.
# bash scripts/test-desktop-vm.sh dist/candidates/AuthManager.app [clean-tart-image]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
app="${1:?provide the path to a built AuthManager.app}"
base="${2:-ui-base}"
for tool in tart codesign tar; do command -v "$tool" >/dev/null; done
codesign --verify --strict /Applications/ChatGPT.app
codesign --verify --strict "$app"
test -x "$app/Contents/MacOS/auth-service"
test ! -e "$app/Contents/MacOS/desktop-bridge"
test ! -e "$app/Contents/Resources/AuthManager_DesktopBridge.bundle"
mkdir -p "$root/dist"
stage=$(mktemp -d "$root/dist/desktop-vm.XXXXXXXX")
vm="authmanager-${stage##*/}"
cloned=0
cleanup() {
    if [[ "$cloned" == 1 ]]; then
        tart stop "$vm" --timeout 10 2>/dev/null || true
        tart delete "$vm"
    fi
    rm -rf -- "$stage"
}
trap cleanup EXIT
trap 'exit 1' INT TERM
export COPYFILE_DISABLE=1
tar -cf "$stage/desktop.tar" --exclude='.env*' -C /Applications ChatGPT.app
tar -cf "$stage/candidate.tar" --exclude='.env*' -C "$app" Contents
cp "$root/scripts/desktop-vm-smoke.py" "$stage/"
tart clone "$base" "$vm"
cloned=1
tart run "$vm" --net-host --no-graphics --no-clipboard --no-audio --dir="input:$stage:ro,tag=amtest" &
runner=$!
for i in {1..60}; do
    kill -0 "$runner" || exit 1
    if tart exec "$vm" /usr/bin/true 2>/dev/null; then break; fi
    sleep 1
done
tart exec -i "$vm" /bin/zsh -ls <<'GUEST'
set -eu
[[ ! -e /Applications/ChatGPT.app && ! -e /Applications/Codex.app ]]
[[ ! -e "$HOME/.codex" && ! -e "$HOME/Library/Application Support/Codex" ]]
[[ ! -e "$HOME/Library/Application Support/AuthManager" ]]
mkdir -m 700 "$HOME/am-input" "$HOME/candidate.app"
mount_virtiofs amtest "$HOME/am-input"
cd "$HOME/am-input/input"
sudo -n tar -xf desktop.tar -C /Applications
tar -xf candidate.tar -C "$HOME/candidate.app"
codesign --verify --strict /Applications/ChatGPT.app
codesign --verify --strict "$HOME/candidate.app"
exec /usr/bin/python3 -I -B -u desktop-vm-smoke.py
GUEST

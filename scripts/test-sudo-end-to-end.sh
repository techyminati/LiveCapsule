#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Run the sudo module in the real sudo, with a fake app and a user made for it.
# Changes the system's PAM setup, so it is for a throwaway GitHub runner only.
#
# Usage: scripts/test-sudo-end-to-end.sh
set -euo pipefail

if [ "${CI:-}" != true ] || [ "${GITHUB_ACTIONS:-}" != true ]; then
    echo "this changes how sudo works, so it only runs on a GitHub runner" >&2
    exit 1
fi

root=$(cd "$(dirname "$0")/.." && pwd)
setup=$(cat "$root/packaging/macos/sudo/setup.sh")
user=lcsudotest
password=$(uuidgen)
sudoers=/etc/sudoers.d/zz_livecapsule_test
file=/etc/pam.d/sudo_local
# Readable by the new user, which the runner's own folders are not.
work=$(mktemp -d /tmp/lce.XXXXXX)
chmod 1777 "$work"
cd "$work"
# The one in /usr/bin only looks for this one, and that can take a new user
# longer than the test waits.
python=$(/usr/bin/python3 -I -c 'import sys; print(sys.executable)')
app=''

fail() {
    echo "FAILED: $1" >&2
    exit 1
}

# The runner is thrown away afterwards, but leave it as it was anyway.
cleanup() {
    [ -z "$app" ] || sudo kill "$app" 2>/dev/null || true
    sudo /bin/sh -c "$setup" livecapsule remove || true
    sudo rm -f /etc/sudoers.d/zz_livecapsule_test
    sudo sysadminctl -deleteUser "$user" >/dev/null 2>&1 || true
}
trap cleanup EXIT

had_file=''
if [ -f "$file" ]; then
    had_file=yes
    sudo cat "$file" >"$work/before"
fi

"$root/scripts/build-sudo-module.sh" "$work/module.so"
cp "$root/scripts/test-sudo-end-to-end.py" "$work/driver.py"

sudo sysadminctl -addUser "$user" -password "$password" -admin
id "$user" >/dev/null || fail "no test user"
sudo createhomedir -c -u "$user" >/dev/null || true
home=$(dscl . -read "/Users/$user" NFSHomeDirectory | awk '{print $2}')
[ -d "$home" ] || fail "no home folder for the test user"
# Runners let administrators sudo without a password, which would prove nothing.
echo "$user ALL=(ALL) PASSWD: ALL" | sudo tee "$sudoers" >/dev/null
sudo chmod 440 "$sudoers"
sudo visudo -cf "$sudoers"

as_user() {
    sudo -u "$user" /usr/bin/env -i HOME="$home" PATH=/usr/bin:/bin "$@"
}

# Starts the fake app, which hands out the password it is given. Its markers go
# to a folder of its own for each start.
start_app() {
    [ -z "$app" ] || sudo kill "$app" 2>/dev/null || true
    marks=$(mktemp -d "$work/marks.XXXXXX")
    chmod 1777 "$marks"
    as_user "$python" -I "$work/driver.py" app "$1" "$marks" &
    app=$!
    for _ in $(seq 600); do
        [ -f "$marks/ready" ] && return
        sleep 0.1
    done
    ps -axo pid,etime,user,command | grep -F "$work" >&2 || true
    ls -la "$marks" >&2
    fail "the fake app did not start"
}

sudo /bin/sh -c "$setup" livecapsule install "$work/module.so" "$user"

echo "the right password from the app"
start_app "$password"
as_user "$python" -I "$work/driver.py" sudo ||
    fail "sudo did not take the password of the app"
[ -f "$marks/asked" ] || fail "the module did not ask the app"

echo "a wrong password from the app"
start_app "not-$password"
as_user "$python" -I "$work/driver.py" sudo "$password" ||
    fail "sudo did not fall back to its own prompt"
[ -f "$marks/asked" ] || fail "the module did not ask the app"

sudo /bin/sh -c "$setup" livecapsule remove
if [ -n "$had_file" ]; then
    sudo cmp "$file" "$work/before" || fail "sudo_local differs from before"
else
    [ ! -e "$file" ] || fail "sudo_local was left behind"
fi
echo "all passed"

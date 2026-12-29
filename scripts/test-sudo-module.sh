#!/usr/bin/env bash
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Test the sudo module and its installer. Needs no root, changes nothing
# outside a folder of its own, and never runs sudo.
#
# Usage: scripts/test-sudo-module.sh
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
source=$root/packaging/macos/sudo
# Under /tmp, as the path of a socket has to be short.
work=$(mktemp -d /tmp/lcs.XXXXXX)
trap 'rm -rf "${work:?}"' EXIT
unset SSH_CONNECTION SSH_TTY

fail() {
    echo "FAILED: $1" >&2
    exit 1
}

echo "installer"
tree=$work/tree
pam=$tree/etc/pam.d
file=$pam/sudo_local
installed=$tree/Library/PrivilegedHelperTools/com.techyminati.livecapsule.pam.so
mkdir -p "$pam" "$tree/usr/bin"
printf 'auth       include        sudo_local\nauth       required       pam_opendirectory.so\n' >"$pam/sudo"
# Stands in for su and sudo. The files next to it say how it goes wrong.
cat >"$tree/usr/bin/su" <<'FAKE'
#!/bin/sh
tree=${0%/usr/bin/su}
if [ -f "$tree/no-su" ]; then echo "su: Sorry"; exit 1; fi
if grep -q "LiveCapsule begin" "$tree/etc/pam.d/sudo_local" 2>/dev/null; then
    if [ -f "$tree/broken" ]; then echo "sudo: unable to initialize PAM: nope"; exit 1; fi
    if [ -f "$tree/differs" ]; then echo "sudo: something else"; exit 1; fi
fi
echo "sudo: a password is required"
exit 1
FAKE
chmod +x "$tree/usr/bin/su"
echo module >"$work/module"
me=$(id -un)

run() { /bin/sh -c "$(cat "$source/setup.sh")" livecapsule "$@"; }
install_it() { run install "$work/module" "$me" "$tree"; }
remove_it() { run remove "$tree"; }
tidy() {
    [ -z "$(find "$tree" -name '.livecapsule.*')" ] || fail "temporary files left: $1"
}
block='# LiveCapsule begin
auth       optional       /Library/PrivilegedHelperTools/com.techyminati.livecapsule.pam.so
auth       sufficient     pam_opendirectory.so use_first_pass
# LiveCapsule end'

remove_it || fail "remove with nothing installed"
install_it || fail "install without a file"
[ "$(cat "$file")" = "$block" ] || fail "block"
[ "$(stat -f %Lp "$file")" = 444 ] || fail "mode of a new file"
[ "$(stat -f %Lp "$installed")" = 444 ] || fail "mode of the module"
cmp -s "$work/module" "$installed" || fail "module"
tidy install
remove_it || fail "remove"
[ ! -e "$file" ] && [ ! -e "$installed" ] || fail "remove left something"
remove_it || fail "remove twice"

# No newline at the end, to see that the bytes stay as they are.
printf '# mine\nauth       sufficient     pam_tid.so\n\n# last' >"$work/original"
cp "$work/original" "$file"
chmod 640 "$file"
install_it || fail "install over a file"
install_it || fail "install twice"
[ "$(grep -c 'LiveCapsule begin' "$file")" = 1 ] || fail "two blocks"
[ "$(head -n 4 "$file")" = "$block" ] || fail "block not at the top"
tail -n +5 "$file" | cmp -s - "$work/original" || fail "other lines changed"
[ "$(stat -f %Lp "$file")" = 640 ] || fail "mode changed"
tidy "install twice"
remove_it || fail "remove from a file"
cmp -s "$file" "$work/original" || fail "file differs after remove"
[ "$(stat -f %Lp "$file")" = 640 ] || fail "mode changed by remove"
[ ! -e "$installed" ] || fail "module left"
tidy remove

for flag in broken differs no-su; do
    touch "$tree/$flag"
    cp "$work/original" "$file"
    ! install_it 2>/dev/null || fail "$flag: no error"
    cmp -s "$file" "$work/original" || fail "$flag: file not put back"
    [ ! -e "$installed" ] || fail "$flag: module left"
    tidy "$flag"
    rm -f "${file:?}"
    ! install_it 2>/dev/null || fail "$flag, no file: no error"
    [ ! -e "$file" ] && [ ! -e "$installed" ] || fail "$flag, no file: left something"
    tidy "$flag, no file"
    rm -f "${tree:?}/${flag:?}"
done
cp "$work/original" "$file"
install_it || fail "install before an update"
touch "$tree/broken"
! install_it 2>/dev/null || fail "broken update: no error"
cmp -s "$file" "$work/original" || fail "broken update: file not put back"
[ ! -e "$installed" ] || fail "broken update: module left"
rm -f "${tree:?}/broken"

printf '# LiveCapsule begin\nauth required pam_x.so\n' >"$file"
cp "$file" "$work/damaged"
! install_it 2>/dev/null && ! remove_it 2>/dev/null || fail "damaged block accepted"
cmp -s "$file" "$work/damaged" || fail "damaged block changed"
tidy damaged

rm -f "${file:?}"
ln -s "$work/original" "$file"
! install_it 2>/dev/null && ! remove_it 2>/dev/null || fail "link accepted"
[ -L "$file" ] && [ ! -e "$installed" ] || fail "link changed"
rm -f "${file:?}"
echo 'auth required pam_opendirectory.so' >"$pam/sudo"
! install_it 2>/dev/null && [ ! -e "$file" ] || fail "a sudo without sudo_local accepted"

echo "module"
"$root/scripts/build-sudo-module.sh" "$work/shipped.so"
! grep -q -a -F "$work" "$work/shipped.so" || fail "shipped build names the test folder"
home=$work/home
mkdir -p "$home/Library/Application Support/LiveCapsule"
xcrun clang -bundle -Wall -Wextra -Werror -fstack-protector-strong \
    "-DLIVECAPSULE_TEST_HOME=\"$home\"" -DLIVECAPSULE_TEST_WAIT_MS=1500 \
    -o "$work/test.so" "$source/pam_livecapsule.c" -lpam
xcrun clang -Wall -Wextra -Werror -o "$work/harness" "$root/scripts/test-sudo-harness.c" -lpam
python3 -I "$root/scripts/test-sudo-module.py" "$work/harness" "$work/test.so" "$home"
echo "all passed"

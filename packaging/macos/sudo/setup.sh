#!/bin/sh
# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# Turns face unlock for sudo on or off. The app runs it as root:
#
#   /bin/sh -c "$(cat setup.sh)" livecapsule install MODULE USER
#   /bin/sh -c "$(cat setup.sh)" livecapsule remove
#
# A last argument PREFIX puts everything under that folder, for the tests.
# A module that does not load can keep sudo from starting at all, so the module
# is in place before the PAM file names it, and leaves only after.
set -eu
umask 022

case "${1-}" in
    install) module=${2-} user=${3-} prefix=${4-} ;;
    remove) prefix=${2-} ;;
    *) echo "usage: livecapsule install MODULE USER | remove" >&2; exit 2 ;;
esac

pam=$prefix/etc/pam.d
local_file=$pam/sudo_local
tools=$prefix/Library/PrivilegedHelperTools
installed=$tools/com.techyminati.livecapsule.pam.so
sudo=$prefix/usr/bin/sudo
begin='# LiveCapsule begin'
end='# LiveCapsule end'
new='' staged='' backup='' changing=''

die() {
    echo "$1" >&2
    exit 1
}

own() {
    [ -n "$prefix" ] || /usr/sbin/chown root:wheel "$1"
}

# An empty file next to sudo_local with its owner and mode, or those of a new one.
like_local() {
    copy=$(/usr/bin/mktemp "$pam/.livecapsule.XXXXXX")
    if [ -f "$local_file" ]; then
        /bin/cp -p "$local_file" "$copy"
        /bin/chmod u+w "$copy"
    else
        own "$copy"
        /bin/chmod 644 "$copy"
    fi
}

local_mode() {
    if [ -f "$local_file" ]; then
        /usr/bin/stat -f %Lp "$local_file"
    else
        echo 444
    fi
}

line_of() {
    /usr/bin/grep -n -x -F "$1" "$2" | /usr/bin/head -n 1 | /usr/bin/cut -d : -f 1
}

# Takes our block out of sudo_local and leaves every other byte as it is.
take_out() {
    [ -f "$local_file" ] || return 0
    /usr/bin/grep -q -x -F "$begin" "$local_file" || return 0
    mode=$(local_mode)
    like_local
    new=$copy
    /bin/cat "$local_file" > "$new"
    while /usr/bin/grep -q -x -F "$begin" "$new"; do
        first=$(line_of "$begin" "$new")
        last=$(line_of "$end" "$new")
        if [ -z "$last" ] || [ "$last" -lt "$first" ]; then
            die "The LiveCapsule lines in /etc/pam.d/sudo_local are damaged. Please take them out by hand."
        fi
        like_local
        staged=$copy
        {
            [ "$first" -eq 1 ] || /usr/bin/head -n $((first - 1)) "$new"
            /usr/bin/tail -n +$((last + 1)) "$new"
        } > "$staged"
        /bin/mv -f "$staged" "$new"
        staged=''
    done
    if /usr/bin/grep -q . "$new"; then
        /bin/chmod "$mode" "$new"
        /bin/mv -f "$new" "$local_file"
    else
        /bin/rm -f "$new" "$local_file"
    fi
    new=''
}

# What sudo says to the person when it may not ask anything. `-k -n` with a
# command only leaves the remembered password out for this one run, changes
# nothing and prompts for nothing. sudoers starts PAM even when it will not ask
# ("required for proper PAM session support"), and OpenPAM loads every module
# right there, so a module that does not load shows up as an error. The module
# itself does nothing under -n. The outer sudo becomes the person, for which root
# needs no password. Their shell stays out of it, as its settings may print things.
probe() {
    /usr/bin/env -i LC_ALL=C "$sudo" -n -u "$user" \
        /usr/bin/sudo -k -n /usr/bin/true 2>&1 || true
}

finish() {
    status=$?
    trap - EXIT
    if [ -n "$changing" ]; then
        # Back to sudo without us: first the file, then the module.
        if [ -n "$backup" ]; then
            /bin/mv -f "$backup" "$local_file"
        else
            /bin/rm -f "$local_file"
        fi
        /bin/rm -f "$installed"
        backup=''
    fi
    for left in "$new" "$staged" "$backup"; do
        [ -z "$left" ] || /bin/rm -f "$left"
    done
    exit "$status"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM

if [ -L "$local_file" ] || { [ -e "$local_file" ] && [ ! -f "$local_file" ]; }; then
    die "/etc/pam.d/sudo_local is not a plain file, so LiveCapsule leaves it alone."
fi

if [ "$1" = remove ]; then
    take_out
    /bin/rm -f "$installed"
    exit 0
fi

case "$user" in
    "" | -* | *[!A-Za-z0-9._-]*) die "That is not a user name LiveCapsule can use." ;;
esac
/usr/bin/id -u "$user" >/dev/null 2>&1 || die "There is no user named $user."
[ -f "$module" ] || die "The sudo module is missing from the app."
/usr/bin/grep -q '^auth[[:space:]][[:space:]]*include[[:space:]][[:space:]]*sudo_local' \
    "$pam/sudo" 2>/dev/null ||
    die "This version of macOS cannot use face unlock for sudo."

# An earlier block goes first, so that the check below compares with sudo as it
# is without us, and going back never leaves a line that names no module.
take_out

if [ -L "$tools" ]; then
    die "/Library/PrivilegedHelperTools is a link, so nothing was changed."
fi
if [ ! -d "$tools" ]; then
    /bin/mkdir -p "$tools"
    own "$tools"
    /bin/chmod 1755 "$tools"
fi
new=$(/usr/bin/mktemp "$tools/.livecapsule.XXXXXX")
/bin/cat "$module" > "$new"
own "$new"
/bin/chmod 444 "$new"
/bin/mv -f "$new" "$installed"
new=''

before=$(probe)
case "$before" in
    "" | sudo:*) ;;
    *)
        /bin/rm -f "$installed"
        die "LiveCapsule could not check sudo, so nothing was changed."
        ;;
esac

mode=$(local_mode)
if [ -f "$local_file" ]; then
    like_local
    backup=$copy
    /bin/cat "$local_file" > "$backup"
    /bin/chmod "$mode" "$backup"
fi
like_local
new=$copy
{
    echo "$begin"
    echo "auth       optional       /Library/PrivilegedHelperTools/com.techyminati.livecapsule.pam.so"
    echo "auth       sufficient     pam_opendirectory.so use_first_pass"
    echo "$end"
    [ ! -f "$local_file" ] || /bin/cat "$local_file"
} > "$new"
/bin/chmod "$mode" "$new"
changing=yes
/bin/mv -f "$new" "$local_file"
new=''

after=$(probe)
case "$after" in
    *PAM* | *pam_*) broken=yes ;;
    *) broken='' ;;
esac
if [ -n "$broken" ] || [ "$after" != "$before" ]; then
    die "sudo did not work with face unlock, so everything was put back as it was."
fi
changing=''

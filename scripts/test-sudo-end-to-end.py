# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# The two halves of scripts/test-sudo-end-to-end.sh that run as its test user:
# `app PASSWORD FOLDER` is the fake app, `sudo [PASSWORD]` the person at a
# terminal, who types PASSWORD at sudo's own prompt if there is one.

import os
import pty
import select
import socket
import struct
import sys
import time


def app(password, folder):
    directory = os.path.expanduser("~/Library/Application Support/LiveCapsule")
    os.makedirs(directory, exist_ok=True)
    path = directory + "/sudo.sock"
    if os.path.exists(path):
        os.remove(path)
    server = socket.socket(socket.AF_UNIX)
    server.bind(path)
    os.chmod(path, 0o600)
    server.listen()
    open(folder + "/ready", "w").close()
    while True:
        connection, _ = server.accept()
        request = b""
        while part := connection.recv(4096):
            request += part
        if request.startswith(b"LCS1\n"):
            open(folder + "/asked", "w").close()
            data = password.encode()
            connection.sendall(struct.pack(">H", len(data)) + data)
        connection.close()


def person(password):
    """True if sudo ran as root, with a prompt only when one was expected."""
    pid, master = pty.fork()
    if pid == 0:
        command = "/usr/bin/sudo -k; /usr/bin/sudo /usr/bin/id -u"
        os.execv("/bin/sh", ["sh", "-c", command])
    output = b""
    prompted = False
    closed = False
    end = time.time() + 60
    while not closed and time.time() < end:
        if select.select([master], [], [], 0.1)[0]:
            try:
                part = os.read(master, 4096)
            except OSError:
                part = b""
            closed = not part
            output += part
        # The module's own message says "password:" in lower case.
        if b"Password:" in output and not prompted:
            prompted = True
            if password is None:
                break
            os.write(master, password.encode() + b"\n")
    os.close(master)
    _, status = os.waitpid(pid, 0)
    lines = output.decode(errors="replace").replace("\r", "").split("\n")
    print("\n".join(lines))
    return status == 0 and "0" in lines and prompted == (password is not None)


if sys.argv[1] == "app":
    app(sys.argv[2], sys.argv[3])
else:
    sys.exit(0 if person(sys.argv[2] if len(sys.argv) > 2 else None) else 1)

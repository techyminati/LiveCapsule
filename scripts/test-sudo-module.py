# SPDX-License-Identifier: LicenseRef-CipherOS-2.0
# © 2019 – 2026 The CipherOS Project. All Rights Reserved.
# Licensed under the CipherOS License 2.0. See the LICENSE file.

# A fake app on the socket, and sometimes a terminal, for the sudo module.
# Run by scripts/test-sudo-module.sh.

import os
import pty
import pwd
import re
import select
import socket
import struct
import subprocess
import sys
import threading
import time

harness, module, home = sys.argv[1:]
path = home + "/Library/Application Support/LiveCapsule/sudo.sock"
me = pwd.getpwuid(os.getuid()).pw_name
secret = "pa ss-wörd".encode()
environment = {"PATH": "/usr/bin:/bin"}
failed = []


def framed(data, length=None):
    return struct.pack(">H", len(data) if length is None else length) + data


class App:
    """Takes one connection, reads the request, then does `answer`."""

    def __init__(self, answer):
        self.request = None
        if os.path.exists(path):
            os.remove(path)
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(path)
        os.chmod(path, 0o600)
        self.server.listen()
        self.server.settimeout(5)
        threading.Thread(target=self.serve, args=(answer,), daemon=True).start()

    def serve(self, answer):
        try:
            connection, _ = self.server.accept()
            connection.settimeout(5)
            request = b""
            while part := connection.recv(4096):
                request += part
            self.request = request
            answer(connection)
            connection.close()
        except OSError:
            pass


def send(data):
    return lambda connection: connection.sendall(data)


def later(data, seconds=0.5):
    def answer(connection):
        time.sleep(seconds)
        connection.sendall(data)

    return answer


def silent(connection):
    time.sleep(3)


def call(flags=(), user=me, extra=None):
    done = subprocess.run(
        [harness, *flags, user, module],
        env={**environment, **(extra or {})},
        capture_output=True,
        start_new_session=True,  # no terminal
        timeout=20,
    )
    return done.stdout.decode()


def terminal(typed):
    """Runs the harness on a terminal and types once it has asked."""
    pid, master = pty.fork()
    if pid == 0:
        os.execve(harness, [harness, me, module], environment)
    output = b""
    end = time.time() + 20
    while time.time() < end:
        if select.select([master], [], [], 0.1)[0]:
            try:
                part = os.read(master, 4096)
            except OSError:
                break
            if not part:
                break
            output += part
        if typed is not None and b"type your password:" in output:
            os.write(master, typed)
            typed = None
    os.close(master)
    os.waitpid(pid, 0)
    return output.decode(errors="replace").replace("\r", "")


def passed(name, good, output=""):
    print(("ok   " if good else "FAIL ") + name)
    if not good:
        failed.append(name)
        print(output)


def check(name, output, result, token=b"", told=None, most=None, more=()):
    found = re.search(r"result=(\w+) ms=(\d+) token=(\w*)", output)
    good = bool(found) and found[1] == result and found[3] == token.hex()
    if good and told is not None:
        good = ("info: " in output) == told
    if good and most is not None:
        good = int(found[2]) < most
    passed(name, good and all(text in output for text in more), output)


app = App(later(framed(secret)))
check("password from the app", call(), "success", secret, told=True)
words = [harness.encode(), me.encode(), module.encode()]
passed("request", app.request == b"LCS1\n" + b"\0".join(words), app.request)

App(send(framed(b"x" * 1024)))
check("longest password, at once", call(), "success", b"x" * 1024, told=False)
App(send(b""))
check("closed at once", call(), "ignore", told=False, most=200)
os.remove(path)
check("no socket", call(), "ignore", told=False, most=200)
for name, reply in [
    ("truncated", framed(b"abc", 9)),
    ("length zero", framed(b"")),
    ("too long", framed(b"x" * 1025)),
    ("more than it says", framed(b"abcdef", 3)),
    ("NUL inside", framed(b"a\0b")),
]:
    App(send(reply))
    check(name, call(), "ignore")
App(silent)
check("no answer", call(), "ignore", told=True, most=2500)

# The socket is ours, so for root it is somebody else's.
App(send(framed(secret)))
check("socket of another user", call(user="root"), "ignore", told=False)
App(send(framed(secret)))
check("over SSH", call(extra={"SSH_TTY": "/dev/ttys000"}), "ignore", told=False)
App(send(framed(secret)))
check("sudo -n", call(flags=["-n"]), "ignore", told=False, most=200)
App(send(framed(secret)))
check("password already there", call(extra={"PRESET": "1"}), "ignore", b"preset")

restored = ["echo=1 left=0"]
App(silent)
check("empty line", terminal(b"\n"), "ignore", most=1000, more=restored)
App(silent)
output = terminal(b"typed pass\n")
check("typed password", output, "success", b"typed pass", most=1000, more=restored)
passed("typed password not shown", "typed pass" not in output, output)
App(silent)
check("Ctrl-C", terminal(b"half\x03"), "ignore", most=1000, more=restored)
App(later(framed(secret)))
check("app answers, half typed", terminal(b"half"), "success", secret, more=restored)
App(silent)
check("time runs out, half typed", terminal(b"half"), "ignore", more=restored)

sys.exit(1 if failed else 0)

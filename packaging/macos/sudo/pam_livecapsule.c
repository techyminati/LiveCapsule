// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

// Face unlock for sudo. This runs as root inside sudo. It never says yes by
// itself: it asks the running app for the login password and puts that in
// PAM_AUTHTOK, for pam_opendirectory on the next line to check.

#define __STDC_WANT_LIB_EXT1__ 1

#include <crt_externs.h>
#include <errno.h>
#include <fcntl.h>
#include <pwd.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#include <security/pam_appl.h>
#include <security/pam_modules.h>

#define SECRET_MAX 1024
#define REQUEST_MAX 1024
#define CONNECT_MS 1000
#define QUIET_MS 250
// Only the test build sets this, see scripts/test-sudo-module.sh.
#ifndef LIVECAPSULE_TEST_WAIT_MS
#define LIVECAPSULE_TEST_WAIT_MS 30000
#endif

#define SOCKET_IN_HOME "/Library/Application Support/LiveCapsule/sudo.sock"

enum outcome { MORE, GOT_PASSWORD, GIVE_UP };

struct secrets {
    unsigned char reply[2 + SECRET_MAX + 1];
    size_t replied;
    char line[SECRET_MAX + 1];
    size_t typed;
    char password[SECRET_MAX + 1];
};

static const int ENDING[] = {SIGINT, SIGQUIT, SIGTERM, SIGHUP, SIGTSTP};
#define ENDINGS (sizeof(ENDING) / sizeof(ENDING[0]))

static volatile sig_atomic_t caught;

static void note_signal(int number) { caught = number; }

static int64_t now_ms(void) {
    return (int64_t)(clock_gettime_nsec_np(CLOCK_MONOTONIC) / 1000000);
}

// select, as poll on macOS does not work on /dev/tty. Waits for at most
// `ms` and returns what select does.
static int ready(int a, int b, int writing, int64_t ms, fd_set *set) {
    if (ms < 0) ms = 0;
    struct timeval left = {(time_t)(ms / 1000), (suseconds_t)(ms % 1000 * 1000)};
    FD_ZERO(set);
    FD_SET(a, set);
    if (b >= 0) FD_SET(b, set);
    return select((a > b ? a : b) + 1, writing ? NULL : set, writing ? set : NULL,
                  NULL, &left);
}

// `sudo -n` must never wait for anybody.
static int non_interactive(void) {
    int argc = *_NSGetArgc();
    char **argv = *_NSGetArgv();
    for (int i = 1; i < argc; i++) {
        const char *arg = argv[i];
        if (arg[0] != '-' || strcmp(arg, "--") == 0) break;
        if (arg[1] == '-') {
            if (strcmp(arg, "--non-interactive") == 0) return 1;
            continue;
        }
        for (const char *c = arg + 1; *c; c++) {
            if (*c == 'n') return 1;
            // The rest of the word, or the next one, belongs to this option.
            if (strchr("CDghpRrtTUu", *c)) {
                if (!c[1]) i++;
                break;
            }
        }
    }
    return 0;
}

// Connects to the app of the person with `uid`, or returns -1.
static int connect_app(const char *home, uid_t uid) {
    struct sockaddr_un address;
    memset(&address, 0, sizeof(address));
    address.sun_family = AF_UNIX;
    int length = snprintf(address.sun_path, sizeof(address.sun_path), "%s%s",
                          home, SOCKET_IN_HOME);
    if (length < 0 || (size_t)length >= sizeof(address.sun_path)) return -1;

    struct stat found;
    if (lstat(address.sun_path, &found) != 0 || !S_ISSOCK(found.st_mode) ||
        found.st_uid != uid)
        return -1;

    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    int on = 1;
    if (fd >= FD_SETSIZE || fcntl(fd, F_SETFD, FD_CLOEXEC) != 0 ||
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof(on)) != 0 ||
        fcntl(fd, F_SETFL, O_NONBLOCK) != 0)
        goto fail;

    if (connect(fd, (struct sockaddr *)&address, sizeof(address)) != 0) {
        if (errno != EINPROGRESS && errno != EINTR) goto fail;
        int64_t until = now_ms() + CONNECT_MS;
        fd_set set;
        int n;
        do {
            n = ready(fd, -1, 1, until - now_ms(), &set);
        } while (n < 0 && errno == EINTR && now_ms() < until);
        int error = 0;
        socklen_t size = sizeof(error);
        if (n <= 0 ||
            getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &size) != 0 || error)
            goto fail;
    }

    uid_t peer;
    gid_t group;
    if (getpeereid(fd, &peer, &group) != 0 || peer != uid) goto fail;
    return fd;
fail:
    close(fd);
    return -1;
}

// "LCS1\n" and then what sudo was asked to do.
static int send_request(int fd) {
    char request[REQUEST_MAX];
    size_t used = 5;
    memcpy(request, "LCS1\n", used);
    int argc = *_NSGetArgc();
    char **argv = *_NSGetArgv();
    for (int i = 0; i < argc && used < sizeof(request); i++) {
        if (i > 0) request[used++] = '\0';
        size_t size = strnlen(argv[i], sizeof(request) - used);
        memcpy(request + used, argv[i], size);
        used += size;
    }
    // Far less than the socket holds, so one write takes all of it or the app
    // is not to be waited for.
    ssize_t sent = write(fd, request, used);
    memset_s(request, sizeof(request), 0, sizeof(request));
    if (sent < 0 || (size_t)sent != used) return -1;
    shutdown(fd, SHUT_WR);
    return 0;
}

static enum outcome read_reply(int fd, struct secrets *s) {
    ssize_t n = read(fd, s->reply + s->replied, sizeof(s->reply) - s->replied);
    if (n < 0 && (errno == EINTR || errno == EAGAIN)) return MORE;
    if (n <= 0) return GIVE_UP;
    s->replied += (size_t)n;
    if (s->replied < 2) return MORE;
    size_t length = (size_t)s->reply[0] << 8 | s->reply[1];
    if (length < 1 || length > SECRET_MAX || s->replied > 2 + length)
        return GIVE_UP;
    if (s->replied < 2 + length) return MORE;
    if (memchr(s->reply + 2, 0, length)) return GIVE_UP;
    memcpy(s->password, s->reply + 2, length);
    s->password[length] = '\0';
    return GOT_PASSWORD;
}

// The terminal hands over a line at a time. `ended` is set once it did.
static enum outcome read_line(int tty, struct secrets *s, int *ended) {
    ssize_t n = read(tty, s->line + s->typed, sizeof(s->line) - s->typed);
    if (n < 0 && (errno == EINTR || errno == EAGAIN)) return MORE;
    if (n <= 0) return GIVE_UP;
    s->typed += (size_t)n;
    if (s->line[s->typed - 1] != '\n')
        return s->typed < sizeof(s->line) ? MORE : GIVE_UP;
    *ended = 1;
    size_t length = s->typed - 1;
    if (length == 0 || memchr(s->line, 0, length)) return GIVE_UP;
    memcpy(s->password, s->line, length);
    s->password[length] = '\0';
    return GOT_PASSWORD;
}

static void say(pam_handle_t *pamh, const char *text) {
    const void *item = NULL;
    if (pam_get_item(pamh, PAM_CONV, &item) != PAM_SUCCESS || !item) return;
    const struct pam_conv *conv = item;
    if (!conv->conv) return;
    struct pam_message message = {PAM_TEXT_INFO, (char *)text};
    const struct pam_message *messages = &message;
    struct pam_response *response = NULL;
    if (conv->conv(1, &messages, &response, conv->appdata_ptr) == PAM_SUCCESS &&
        response) {
        free(response->resp);
        free(response);
    }
}

// Waits for the app to answer, or for a line at the terminal.
static enum outcome ask(pam_handle_t *pamh, int flags, int fd,
                        struct secrets *s) {
    int64_t start = now_ms();
    int64_t until = start + LIVECAPSULE_TEST_WAIT_MS;
    fd_set set;

    // An app that cannot help closes at once. Then nothing is printed.
    for (;;) {
        int64_t left = start + QUIET_MS - now_ms();
        if (left <= 0) break;
        int n = ready(fd, -1, 0, left, &set);
        if (n < 0 && errno != EINTR) return GIVE_UP;
        if (n > 0) {
            enum outcome got = read_reply(fd, s);
            if (got != MORE) return got;
        }
    }

    // A signal must not leave the terminal without echo, so it only ends the
    // wait here and is raised again once everything is back.
    struct sigaction before[ENDINGS], note;
    memset(&note, 0, sizeof(note));
    sigemptyset(&note.sa_mask);
    note.sa_handler = note_signal;
    caught = 0;
    for (size_t i = 0; i < ENDINGS; i++) sigaction(ENDING[i], &note, &before[i]);

    struct termios old;
    int hidden = 0, ended = 0;
    int tty = open("/dev/tty", O_RDWR | O_NOCTTY | O_CLOEXEC);
    // In the background, touching the terminal would stop sudo.
    if (tty >= 0 && tty < FD_SETSIZE && tcgetpgrp(tty) == getpgrp() &&
        tcgetattr(tty, &old) == 0) {
        struct termios quiet = old;
        quiet.c_lflag &= ~(tcflag_t)(ECHO | ECHONL);
        quiet.c_lflag |= ICANON | ISIG;
        hidden = tcsetattr(tty, TCSADRAIN, &quiet) == 0;
    }

    if (!(flags & PAM_SILENT))
        say(pamh, "Allow it in LiveCapsule and look at the camera, or type your "
                  "password:");

    enum outcome got = MORE;
    while (got == MORE && !caught) {
        int64_t left = until - now_ms();
        if (left <= 0) break;
        // In short steps, as a signal can come just before select.
        int n = ready(fd, hidden ? tty : -1, 0, left < 200 ? left : 200, &set);
        if (n < 0 && errno != EINTR) break;
        if (n <= 0) continue;
        if (hidden && FD_ISSET(tty, &set)) got = read_line(tty, s, &ended);
        if (got == MORE && FD_ISSET(fd, &set)) got = read_reply(fd, s);
    }

    if (hidden) {
        // Half a password typed blind must not reach the shell.
        tcsetattr(tty, ended ? TCSADRAIN : TCSAFLUSH, &old);
        if (ended) (void)write(tty, "\n", 1);
    }
    if (tty >= 0) close(tty);
    for (size_t i = 0; i < ENDINGS; i++) sigaction(ENDING[i], &before[i], NULL);
    if (caught) {
        raise((int)caught);
        return GIVE_UP;
    }
    return got == GOT_PASSWORD ? GOT_PASSWORD : GIVE_UP;
}

// PAM_SUCCESS only with PAM_AUTHTOK set, PAM_IGNORE for all else: OpenPAM then
// leaves this `optional` line out of the result. PAM_AUTH_ERR would be kept as
// the error of the whole chain if nothing after it failed harder.
PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pamh, int flags, int argc,
                                   const char **argv) {
    (void)argc;
    (void)argv;

    const void *item = NULL;
    if (pam_get_item(pamh, PAM_AUTHTOK, &item) != PAM_SUCCESS || item)
        return PAM_IGNORE;
    // Nobody is at the screen.
    if (getenv("SSH_CONNECTION") || getenv("SSH_TTY") || non_interactive())
        return PAM_IGNORE;
    if (pam_get_item(pamh, PAM_USER, &item) != PAM_SUCCESS || !item)
        return PAM_IGNORE;

    struct passwd entry, *found = NULL;
    char strings[4096];
    if (getpwnam_r(item, &entry, strings, sizeof(strings), &found) != 0 || !found)
        return PAM_IGNORE;
    const char *home = entry.pw_dir;
#ifdef LIVECAPSULE_TEST_HOME
    home = LIVECAPSULE_TEST_HOME;
#endif

    int fd = connect_app(home, entry.pw_uid);
    if (fd < 0) return PAM_IGNORE;

    int result = PAM_IGNORE;
    struct secrets s;
    memset(&s, 0, sizeof(s));
    if (send_request(fd) == 0 && ask(pamh, flags, fd, &s) == GOT_PASSWORD &&
        pam_set_item(pamh, PAM_AUTHTOK, s.password) == PAM_SUCCESS)
        result = PAM_SUCCESS;
    memset_s(&s, sizeof(s), 0, sizeof(s));
    // The app sees the hang up and puts its question away.
    close(fd);
    return result;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pamh, int flags, int argc,
                              const char **argv) {
    (void)pamh;
    (void)flags;
    (void)argc;
    (void)argv;
    // There are no credentials of its own to set.
    return PAM_SUCCESS;
}

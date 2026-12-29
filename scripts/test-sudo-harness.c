// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

// Calls the sudo module as sudo would, for scripts/test-sudo-module.py.
//
// Usage: harness [-n] USER MODULE

#include <dlfcn.h>
#include <fcntl.h>
#include <security/pam_appl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

static int converse(int count, const struct pam_message **messages,
                    struct pam_response **response, void *data) {
    (void)data;
    if (count != 1) return PAM_CONV_ERR;
    printf("info: %s\n", messages[0]->msg);
    fflush(stdout);
    *response = calloc(1, sizeof(**response));
    return *response ? PAM_SUCCESS : PAM_BUF_ERR;
}

static void interrupted(int number) { (void)number; }

int main(int argc, char **argv) {
    int first = argc > 1 && strcmp(argv[1], "-n") == 0 ? 2 : 1;
    if (argc < first + 2) return 2;
    // As sudo does, so that Ctrl-C does not end the harness.
    signal(SIGINT, interrupted);

    struct pam_conv conv = {converse, NULL};
    pam_handle_t *pamh = NULL;
    if (pam_start("livecapsule-test", argv[first], &conv, &pamh) != PAM_SUCCESS)
        return 3;
    if (getenv("PRESET") && pam_set_item(pamh, PAM_AUTHTOK, "preset") != PAM_SUCCESS)
        return 3;
    void *module = dlopen(argv[first + 1], RTLD_NOW);
    if (!module) return 4;
    int (*authenticate)(pam_handle_t *, int, int, const char **) =
        (int (*)(pam_handle_t *, int, int, const char **))dlsym(module,
                                                               "pam_sm_authenticate");
    if (!authenticate) return 4;

    uint64_t start = clock_gettime_nsec_np(CLOCK_MONOTONIC);
    int result = authenticate(pamh, 0, 0, NULL);
    uint64_t ms = (clock_gettime_nsec_np(CLOCK_MONOTONIC) - start) / 1000000;

    const void *item = NULL;
    pam_get_item(pamh, PAM_AUTHTOK, &item);
    printf("result=%s ms=%llu token=",
           result == PAM_SUCCESS  ? "success"
           : result == PAM_IGNORE ? "ignore"
                                  : "other",
           (unsigned long long)ms);
    // As hex, so that an echo of what was typed cannot pass for it.
    for (const char *c = item; c && *c; c++) printf("%02x", (unsigned char)*c);
    printf("\n");

    int tty = open("/dev/tty", O_RDWR | O_NOCTTY);
    struct termios state;
    if (tty >= 0 && tcgetattr(tty, &state) == 0) {
        int echo = (state.c_lflag & ECHO) != 0;
        // What was typed and not read would go to the shell.
        state.c_lflag &= ~(tcflag_t)ICANON;
        state.c_cc[VMIN] = 0;
        state.c_cc[VTIME] = 0;
        tcsetattr(tty, TCSANOW, &state);
        char left[64];
        ssize_t n = read(tty, left, sizeof(left));
        printf("echo=%d left=%d\n", echo, n > 0 ? (int)n : 0);
    }
    pam_end(pamh, PAM_SUCCESS);
    return 0;
}

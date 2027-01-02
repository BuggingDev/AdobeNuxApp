// SPDX-License-Identifier: MIT
// nux-fonts EDITOR PID WINE: gives an open editor the fonts that appear in the
// system's font folders, however they got there.
//
// PremiereNux and NuxFX start it next to the editor (0 Premiere Pro, 1 After
// Effects) with WINEPREFIX set. It sleeps until the kernel reports a change in a
// font folder, hands new files to fonts.py and ends with the editor.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <limits.h>
#include <poll.h>
#include <search.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/inotify.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>

#define QUIET_MS 1500 // A copy or a package is complete after this long without a change.
#define BATCH 256
#define DEPTH 12      // Links between folders can form a loop.

static char *home;
static char script[PATH_MAX];
static int watch, known_ready;
static void *known;
static char *fresh[BATCH + 4];
static int fresh_count;

static int by_name(const void *a, const void *b) { return strcmp(a, b); }

static void hand_over(void)
{
    if (!fresh_count) return;
    char *args[BATCH + 5] = { "python3", "-IBu", script, "added" };
    memcpy(args + 4, fresh, fresh_count * sizeof(*fresh));
    args[4 + fresh_count] = NULL;
    fresh_count = 0;
    pid_t child = fork();
    if (!child) {
        execvp(args[0], args);
        perror("python3");
        _exit(127);
    }
    while (child > 0 && waitpid(child, NULL, 0) < 0 && errno == EINTR) {}
}

static int is_font(const char *name)
{
    const char *end = strrchr(name, '.');
    return end && (!strcasecmp(end, ".ttf") || !strcasecmp(end, ".otf") || !strcasecmp(end, ".ttc"));
}

// Watches a folder before reading it, so no file slips in between.
static void scan(const char *folder, int depth)
{
    if (inotify_add_watch(watch, folder, IN_CREATE | IN_MOVED_TO | IN_MODIFY | IN_CLOSE_WRITE | IN_ONLYDIR) < 0
        && errno != ENOENT && errno != ENOTDIR) perror(folder);
    DIR *dir = opendir(folder);
    if (!dir) return;
    for (struct dirent *entry; (entry = readdir(dir));) {
        // Fontconfig skips hidden names too.
        if (entry->d_name[0] == '.') continue;
        char path[PATH_MAX];
        struct stat info;
        if (snprintf(path, sizeof(path), "%s/%s", folder, entry->d_name) >= (int)sizeof(path)
            || stat(path, &info)) continue;
        if (S_ISDIR(info.st_mode)) {
            if (depth) scan(path, depth - 1);
        } else if (S_ISREG(info.st_mode) && info.st_size && is_font(path) && !tfind(path, &known, by_name)) {
            char *copy = strdup(path);
            if (!copy || !tsearch(copy, &known, by_name)) exit(1);
            if (!known_ready) continue;
            fresh[fresh_count++] = copy;
            if (fresh_count == BATCH) hand_over();
        }
    }
    closedir(dir);
}

static void scan_all(void)
{
    char path[PATH_MAX];
    const char *data = getenv("XDG_DATA_HOME");
    if (data && *data == '/') snprintf(path, sizeof(path), "%s/fonts", data);
    else snprintf(path, sizeof(path), "%s/.local/share/fonts", home);
    // The first font a user installs creates this folder. Make it, or nobody would notice.
    mkdir(path, 0755);
    scan(path, DEPTH);
    snprintf(path, sizeof(path), "%s/.fonts", home);
    scan(path, DEPTH);
    scan("/usr/share/fonts", DEPTH);
    if (access("/usr/local/share/fonts", F_OK))
        inotify_add_watch(watch, "/usr/local/share", IN_CREATE | IN_MOVED_TO | IN_ONLYDIR);
    scan("/usr/local/share/fonts", DEPTH);
}

int main(int argc, char **argv)
{
    const char *prefix = getenv("WINEPREFIX");
    home = getenv("HOME");
    if (argc != 4 || (strcmp(argv[1], "0") && strcmp(argv[1], "1")) || !prefix || !home) {
        fputs("usage: WINEPREFIX=DIR nux-fonts 0|1 PID WINE\n", stderr);
        return 2;
    }
    int editor = syscall(SYS_pidfd_open, atoi(argv[2]), 0);
    if (editor < 0) return 0; // It has already closed.
    watch = inotify_init1(IN_CLOEXEC | IN_NONBLOCK);
    if (watch < 0) { perror("inotify"); return 1; }

    // The other helpers are in this program's folder.
    ssize_t size = readlink("/proc/self/exe", script, sizeof(script) - 32);
    if (size < 0) return 1;
    script[size] = 0;
    char *name = strrchr(script, '/') + 1, variable[32];
    strcpy(name, "font-change.exe");
    setenv("NUX_FONT_NOTIFY", script, 1);
    strcpy(name, "fonts.py");
    snprintf(variable, sizeof(variable), "NUX_FONT_PREFIX_%s", argv[1]);
    setenv(variable, prefix, 1);
    snprintf(variable, sizeof(variable), "NUX_FONT_WINE_%s", argv[1]);
    setenv(variable, argv[3], 1);
    // The launcher has already applied the editor's network setting to us.
    unsetenv("NUX_FONT_RUN");
    unsetenv("LD_PRELOAD");

    scan_all();
    known_ready = 1;
    struct pollfd wait[2] = { { editor, POLLIN, 0 }, { watch, POLLIN, 0 } };
    for (int changed = 0;;) {
        int count = poll(wait, 2, changed ? QUIET_MS : -1);
        if (count < 0 && errno != EINTR) return 1;
        if (count > 0 && wait[0].revents) return 0;
        if (count > 0) {
            char events[16384];
            while (read(watch, events, sizeof(events)) > 0) {}
            changed = 1;
        } else if (!count) {
            changed = 0;
            scan_all();
            hand_over();
        }
    }
}

// SPDX-License-Identifier: MIT
// Checks the network policies of src/nux-run.c. Nothing is sent to the internet:
// the outside address is from the documentation range (RFC 5737).
//   cc -std=c11 -O2 -Wall -Wextra tests/nux-run-test.c -o nux-run-test && ./nux-run-test PATH_TO_NUX_RUN
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <netinet/in.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

static char helper[PATH_MAX], self[PATH_MAX], dir[] = "/tmp/nux-run-test-XXXXXX", prefix[PATH_MAX], record[PATH_MAX];
static int failures;

static int check(int ok, const char *what)
{
    printf("  %s  %s\n", ok ? "ok  " : "FAIL", what);
    fflush(stdout);
    if (!ok) ++failures;
    return ok;
}

static int listen_on(int family, unsigned short *port)
{
    int fd = socket(family, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_in a4 = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    struct sockaddr_in6 a6 = {.sin6_family = AF_INET6, .sin6_addr = IN6ADDR_LOOPBACK_INIT};
    struct sockaddr *addr = family == AF_INET ? (void *)&a4 : (void *)&a6;
    socklen_t len = family == AF_INET ? sizeof(a4) : sizeof(a6);
    if (fd < 0 || bind(fd, addr, len) || listen(fd, 64) || getsockname(fd, addr, &len)) return -1;
    *port = ntohs(family == AF_INET ? a4.sin_port : a6.sin6_port);
    return fd;
}

// 0, or the errno of the attempt.
static int dial(int family, int type, const char *host, unsigned short port)
{
    int fd = socket(family, type | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) return errno;
    struct sockaddr_in a4 = {.sin_family = AF_INET, .sin_port = htons(port)};
    struct sockaddr_in6 a6 = {.sin6_family = AF_INET6, .sin6_port = htons(port)};
    inet_pton(family, host, family == AF_INET ? (void *)&a4.sin_addr : (void *)&a6.sin6_addr);
    int rc = connect(fd, family == AF_INET ? (void *)&a4 : (void *)&a6, family == AF_INET ? sizeof(a4) : sizeof(a6));
    rc = rc ? errno : 0;
    if (rc == EINPROGRESS) {
        struct pollfd wait = {.fd = fd, .events = POLLOUT};
        socklen_t size = sizeof(rc);
        if (poll(&wait, 1, 1000) != 1) rc = ETIMEDOUT;
        else if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &rc, &size)) rc = errno;
    }
    close(fd);
    return rc;
}

static int blocked_socket(int family, int type)
{
    int fd = socket(family, type, 0);
    if (fd >= 0) close(fd);
    return fd < 0;
}

static int unix_client(void)
{
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    snprintf(addr.sun_path, sizeof(addr.sun_path), "%s/socket", dir);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    int rc = fd < 0 || connect(fd, (void *)&addr, sizeof(addr));
    if (fd >= 0) close(fd);
    return rc;
}

// Connects like an X client and checks that the socket is the server's and kept its flags.
static int screen_client(const char *path, int abstract)
{
    struct sockaddr_un addr = {.sun_family = AF_UNIX}, peer = {0};
    socklen_t size = sizeof(peer);
    size_t length = strlen(path);
    memcpy(addr.sun_path + abstract, path, length);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    int rc = fd < 0 || connect(fd, (void *)&addr, (socklen_t)(offsetof(struct sockaddr_un, sun_path) + length + 1)) ||
             getpeername(fd, (void *)&peer, &size) || peer.sun_path[0] || memcmp(peer.sun_path + 1, path, length) ||
             !(fcntl(fd, F_GETFD) & FD_CLOEXEC) || !(fcntl(fd, F_GETFL) & O_NONBLOCK);
    if (fd >= 0) close(fd);
    return rc;
}

// Runs below nux-run. ROLE is "loopback", "strict", "online", "serve FD" or "join PORT".
static int inside(int argc, char **argv)
{
    const char *role = argv[2];
    unsigned short host_port = (unsigned short)atoi(argv[3]), port = 0;
    snprintf(dir, sizeof(dir), "%s", argv[4]);
    int value = argc > 5 ? atoi(argv[5]) : 0;
    if (!strcmp(role, "online"))
        return !check(!dial(AF_INET, SOCK_STREAM, "127.0.0.1", host_port), "online: the host's loopback is reachable") |
               !check(!strcmp(getenv("NUX_NETWORK_MODE"), "online"), "online: the mode is exported");
    if (!strcmp(role, "serve")) {
        // Stands in for a running editor: tell the parent the port, wait for its end.
        int fd = listen_on(AF_INET, &port);
        if (fd < 0 || write(value, &port, sizeof(port)) != sizeof(port)) return 1;
        close(value);
        for (;;) pause();
    }
    if (!strcmp(role, "join"))
        return !check(!dial(AF_INET, SOCK_STREAM, "127.0.0.1", (unsigned short)value),
                      "offline: a second program reaches the first over loopback");
    int bad = 0;
    int outside4 = dial(AF_INET, SOCK_STREAM, "192.0.2.1", 443);
    bad |= !check(outside4 == ENETUNREACH, "offline: TCP to an outside IPv4 address is unreachable");
    bad |= !check(dial(AF_INET, SOCK_DGRAM, "192.0.2.1", 53) == ENETUNREACH, "offline: UDP to an outside address is unreachable");
    bad |= !check(dial(AF_INET6, SOCK_STREAM, "2001:db8::1", 443) != 0, "offline: IPv6 to an outside address is unreachable");
    bad |= !check(dial(AF_INET, SOCK_STREAM, "127.0.0.1", host_port) != 0,
                  "offline: services on the host's loopback are unreachable");
    bad |= !check(blocked_socket(AF_PACKET, SOCK_RAW) && blocked_socket(AF_VSOCK, SOCK_STREAM) &&
                  blocked_socket(AF_INET, SOCK_RAW), "offline: packet, vsock and raw sockets are blocked");
    bad |= !check(syscall(SYS_io_uring_setup, 4, NULL) < 0 && errno == ENOSYS, "offline: io_uring is blocked");
    bad |= !check(unshare(CLONE_NEWNET) < 0, "offline: the program has no network privileges");
    bad |= !check(!unix_client(), "offline: local sockets (display, audio, D-Bus) work");
    struct stat st;
    bad |= !check(getuid() == (uid_t)atoi(getenv("TEST_UID")) && !stat(dir, &st) && st.st_uid == getuid(),
                  "offline: user and file ownership are unchanged");
    int four = listen_on(AF_INET, &port);
    if (argc > 5) bad |= !check(!screen_client(argv[5], 0) && !screen_client(argv[5], 1), "offline: the screen is reachable without its socket file");
    if (!strcmp(role, "strict")) return bad | !check(four < 0, "fallback: every internet socket is blocked");
    bad |= !check(four >= 0 && !dial(AF_INET, SOCK_STREAM, "127.0.0.1", port), "offline: 127.0.0.1 works");
    if (!access("/proc/net/if_inet6", F_OK)) {
        int six = listen_on(AF_INET6, &port);
        bad |= !check(six >= 0 && !dial(AF_INET6, SOCK_STREAM, "::1", port), "offline: ::1 works");
    }
    return bad;
}

// A listening socket like an X server's: by file, or in the abstract namespace of the network namespace.
static int x_server(const char *path, int abstract)
{
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    size_t length = strlen(path);
    memcpy(addr.sun_path + abstract, path, length);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0 || bind(fd, (void *)&addr, (socklen_t)(offsetof(struct sockaddr_un, sun_path) + length + 1)) || listen(fd, 64)) return -1;
    return fd;
}

static int wineserver_running(void)
{
    DIR *proc = opendir("/proc");
    struct dirent *ent;
    int found = 0;
    while (proc && !found && (ent = readdir(proc))) {
        char path[300], name[32] = {0};
        snprintf(path, sizeof(path), "/proc/%s/comm", ent->d_name);
        int fd = ent->d_name[0] >= '1' && ent->d_name[0] <= '9' ? open(path, O_RDONLY | O_CLOEXEC) : -1;
        if (fd < 0) continue;
        found = read(fd, name, sizeof(name) - 1) > 0 && !strncmp(name, "wineserver", 10);
        close(fd);
    }
    if (proc) closedir(proc);
    return found;
}

static pid_t start(const char *mode, ...)
{
    char *args[12] = {helper, (char *)mode, self, "--inside"};
    int n = 4;
    va_list list;
    va_start(list, mode);
    while (n < 11 && (args[n] = va_arg(list, char *))) ++n;
    va_end(list);
    pid_t pid = fork();
    if (!pid) { execv(helper, args); _exit(127); }
    return pid;
}

static int result(pid_t pid)
{
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) return -1;
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}

static void stop(pid_t pid) { kill(pid, SIGKILL); result(pid); }

static int read_record(char *text, size_t size)
{
    int fd = open(record, O_RDONLY | O_CLOEXEC);
    ssize_t n = fd < 0 ? -1 : read(fd, text, size - 1);
    if (fd >= 0) close(fd);
    text[n > 0 ? n : 0] = 0;
    return (int)n;
}

int main(int argc, char **argv)
{
    if (argc > 4 && !strcmp(argv[1], "--inside")) return inside(argc, argv);
    if (argc != 2 || !realpath(argv[1], helper) || !realpath("/proc/self/exe", self) || !mkdtemp(dir)) {
        fprintf(stderr, "usage: %s PATH_TO_NUX_RUN\n", argv[0]);
        return 2;
    }
    char uid[16], port_text[8], text[64], again[64], number[8];
    snprintf(prefix, sizeof(prefix), "%s/prefix", dir);
    snprintf(record, sizeof(record), "%s/prefix.nux-network", dir);
    snprintf(uid, sizeof(uid), "%u", getuid());
    mkdir(prefix, 0700);
    setenv("WINEPREFIX", prefix, 1);
    setenv("TEST_UID", uid, 1);
    unsetenv("NUX_NETWORK_MODE");
    unsetenv("DISPLAY");
    unsigned short port = 0;
    int host = listen_on(AF_INET, &port);
    snprintf(port_text, sizeof(port_text), "%u", port);
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    snprintf(addr.sun_path, sizeof(addr.sun_path), "%s/socket", dir);
    int local = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (host < 0 || local < 0 || bind(local, (void *)&addr, sizeof(addr)) || listen(local, 256)) return 2;

    check(!result(start("online", "online", port_text, dir, NULL)), "online mode");
    check(!result(start("offline", "loopback", port_text, dir, NULL)), "offline mode");

    int channel[2];
    if (pipe(channel)) return 2;
    snprintf(number, sizeof(number), "%d", channel[1]);
    pid_t editor = start("offline", "serve", port_text, dir, number, NULL);
    close(channel[1]);
    unsigned short served = 0;
    check(read(channel[0], &served, sizeof(served)) == sizeof(served), "a first offline program is running");
    close(channel[0]);
    snprintf(number, sizeof(number), "%u", served);
    read_record(text, sizeof(text));
    check(!result(start("offline", "join", port_text, dir, number, NULL)), "a second program joins its session");
    read_record(again, sizeof(again));
    check(strlen(text) > 2 && !strcmp(text, again), "both use the recorded namespace");
    check(result(start("online", "online", port_text, dir, NULL)) == 125, "an online program is refused meanwhile");
    stop(editor);
    check(!result(start("online", "online", port_text, dir, NULL)), "online works again after the offline program ends");

    // A record of a session that is gone, and one that is damaged.
    int fd = open(record, O_WRONLY | O_TRUNC | O_CLOEXEC);
    if (fd < 0 || write(fd, "0 1 2\n", 6) != 6) return 2;
    close(fd);
    check(!result(start("offline", "loopback", port_text, dir, NULL)), "a stale record is replaced");
    fd = open(record, O_WRONLY | O_TRUNC | O_CLOEXEC);
    if (fd < 0 || write(fd, "0garbage", 8) != 8) return 2;
    close(fd);
    check(!result(start("offline", "loopback", port_text, dir, NULL)), "a damaged record is replaced");

    // Many launches at once, while earlier ones are ending.
    pid_t many[16];
    for (int i = 0; i < 16; ++i) many[i] = start("offline", "loopback", port_text, dir, NULL);
    int bad = 0;
    for (int i = 0; i < 16; ++i) bad |= result(many[i]);
    check(!bad, "16 launches at once");

    // A display whose socket file is gone is only reachable from the host's namespace.
    char display[16], x_path[64];
    unsigned screen = 20000 + (unsigned)getpid() % 30000;
    snprintf(display, sizeof(display), ":%u.0", screen);
    snprintf(x_path, sizeof(x_path), "/tmp/.X11-unix/X%u", screen);
    int x_abstract = x_server(x_path, 1);
    if (x_abstract >= 0) {
        setenv("DISPLAY", display, 1);
        check(!result(start("offline", "loopback", port_text, dir, x_path, NULL)), "a display without its socket file gets the private loopback");
        int x_file = x_server(x_path, 0);
        if (x_file >= 0) {
            check(!result(start("offline", "loopback", port_text, dir, NULL)), "a display with its socket file gets the private loopback");
            close(x_file);
            unlink(x_path);
        } else puts("  SKIP  a display with its socket file (/tmp/.X11-unix is not writable)");
        close(x_abstract);
    } else puts("  SKIP  a display without its socket file (no abstract socket)");
    unsetenv("DISPLAY");

    // Without user namespaces the old, stricter filter applies. The namespace made for this check cannot
    // look into a wineserver outside it, and nux-run then refuses to start.
    pid_t pid = fork();
    if (!pid) {
        unsigned user = getuid(), group = getgid();
        if (wineserver_running() || unshare(CLONE_NEWUSER)) _exit(77);
        char map[64];
        const char *files[] = {"/proc/self/setgroups", "/proc/self/uid_map", "/proc/self/gid_map", "/proc/sys/user/max_user_namespaces"};
        for (int i = 0; i < 4; ++i) {
            int out = open(files[i], O_WRONLY);
            unsigned id = i == 1 ? user : group;
            int n = i == 0 ? snprintf(map, sizeof(map), "deny") : i == 3 ? snprintf(map, sizeof(map), "0")
                  : snprintf(map, sizeof(map), "%u %u 1", id, id);
            if (out < 0 || write(out, map, (size_t)n) != n) _exit(77);
            close(out);
        }
        execl(helper, helper, "offline", self, "--inside", "strict", port_text, dir, (char *)NULL);
        _exit(127);
    }
    int rc = result(pid);
    if (rc == 77) puts("  SKIP  fallback without user namespaces (needs them, and no running Wine)");
    else check(!rc, "fallback without user namespaces");

    unlink(addr.sun_path);
    unlink(record);
    rmdir(prefix);
    check(!rmdir(dir), "nothing is left behind");
    printf("%s\n", failures ? "FAILED" : "PASSED");
    return failures ? 1 : 0;
}

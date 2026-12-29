// SPDX-License-Identifier: MIT
// Apply a network policy before starting a Wine client and its descendants.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <linux/seccomp.h>
#include <net/if.h>
#include <netinet/in.h>
#include <poll.h>
#include <sched.h>
#include <seccomp.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <ctype.h>
#include <time.h>
#include <unistd.h>

// Offline programs run in a network namespace whose only interface is its own
// loopback. They can reach each other (Dynamic Link needs 127.0.0.1) and nothing
// else, not even services on the host's loopback.
struct netns { unsigned long long user, net; };

static int write_file(const char *path, const char *format, ...)
{
    char text[64];
    va_list args;
    va_start(args, format);
    int n = vsnprintf(text, sizeof(text), format, args);
    va_end(args);
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    ssize_t written = write(fd, text, (size_t)n);
    close(fd);
    return written == n ? 0 : -1;
}

static int namespace_ids(int proc, const char *pid, struct netns *ns)
{
    char path[64];
    struct stat st;
    snprintf(path, sizeof(path), "%.20s/ns/user", pid);
    if (fstatat(proc, path, &st, 0)) return -1;
    ns->user = st.st_ino;
    snprintf(path, sizeof(path), "%.20s/ns/net", pid);
    if (fstatat(proc, path, &st, 0)) return -1;
    ns->net = st.st_ino;
    return 0;
}

// Tunnel modules can add idle devices to every namespace. Only a running
// interface other than loopback could carry traffic out.
static int isolated(void)
{
    struct if_nameindex *list = if_nameindex();
    int fd = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    int loopback = 0, other = 0;
    for (struct if_nameindex *i = list; list && fd >= 0 && i->if_index; ++i) {
        struct ifreq req = {0};
        snprintf(req.ifr_name, sizeof(req.ifr_name), "%s", i->if_name);
        if (ioctl(fd, SIOCGIFFLAGS, &req)) other = 1;
        else if (!(req.ifr_flags & IFF_UP)) continue;
        else if (req.ifr_flags & IFF_LOOPBACK) loopback = 1;
        else other = 1;
    }
    if (list) if_freenameindex(list);
    if (fd >= 0) close(fd);
    return loopback && !other;
}

static int create_namespace(void)
{
    uid_t uid = geteuid();
    gid_t gid = getegid();
    if (unshare(CLONE_NEWUSER | CLONE_NEWNET)) return -1;
    if (write_file("/proc/self/setgroups", "deny") ||
        write_file("/proc/self/uid_map", "%u %u 1", uid, uid) ||
        write_file("/proc/self/gid_map", "%u %u 1", gid, gid)) return -1;
    int fd = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    struct ifreq req = {.ifr_name = "lo", .ifr_flags = IFF_UP | IFF_RUNNING};
    int rc = ioctl(fd, SIOCSIFFLAGS, &req);
    close(fd);
    return rc;
}

// An open file keeps a namespace alive after its last process has gone.
struct handle { int user, net; };

static int find_namespace(const struct netns *wanted, struct handle *found)
{
    DIR *proc = opendir("/proc");
    if (!proc) return -1;
    struct netns ns;
    struct dirent *ent;
    int rc = -1;
    while (rc && (ent = readdir(proc))) {
        if (strspn(ent->d_name, "0123456789") != strlen(ent->d_name)) continue;
        if (namespace_ids(dirfd(proc), ent->d_name, &ns) ||
            ns.net != wanted->net || ns.user != wanted->user) continue;
        char path[64];
        snprintf(path, sizeof(path), "%.20s/ns/user", ent->d_name);
        found->user = openat(dirfd(proc), path, O_RDONLY | O_CLOEXEC);
        snprintf(path, sizeof(path), "%.20s/ns/net", ent->d_name);
        found->net = openat(dirfd(proc), path, O_RDONLY | O_CLOEXEC);
        struct stat u, n;
        // The process may have gone and its PID may be in use again.
        if (found->user >= 0 && found->net >= 0 && !fstat(found->user, &u) && !fstat(found->net, &n) &&
            u.st_ino == wanted->user && n.st_ino == wanted->net) rc = 0;
        else {
            if (found->user >= 0) close(found->user);
            if (found->net >= 0) close(found->net);
        }
    }
    closedir(proc);
    return rc;
}

static int enter_namespace(const struct handle *ns)
{
    struct stat own, wanted;
    if (stat("/proc/self/ns/net", &own) || fstat(ns->net, &wanted)) return -1;
    if (own.st_ino == wanted.st_ino) return 0;
    return setns(ns->user, CLONE_NEWUSER) || setns(ns->net, CLONE_NEWNET) ? -1 : 0;
}

static int unix_address(struct sockaddr_un *to, const char *path, int abstract, socklen_t *size)
{
    size_t length = strlen(path);
    memset(to, 0, sizeof(*to));
    to->sun_family = AF_UNIX;
    if (length + 2 > sizeof(to->sun_path)) return -1;
    memcpy(to->sun_path + !!abstract, path, length);
    *size = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + length + 1);
    return 0;
}

// The screen bridge. An abstract socket belongs to its network namespace, so an
// offline program cannot open the one of the X server. A small process that stays
// in the host's namespace opens it instead and puts the connected socket in place
// of the program's own. It handles connect() to that one display and nothing else;
// afterwards the program talks to the X server directly.
static int names_display(int pid, const struct seccomp_data *call, const char *path)
{
    struct sockaddr_un to = {0};
    size_t size = call->args[2] < sizeof(to) ? (size_t)call->args[2] : sizeof(to);
    struct iovec here = {&to, size}, there = {(void *)(uintptr_t)call->args[1], size};
    ssize_t n = process_vm_readv(pid, &here, 1, &there, 1, 0);
    size_t head = offsetof(struct sockaddr_un, sun_path), length = strlen(path);
    if (n <= (ssize_t)head || to.sun_family != AF_UNIX) return 0;
    size_t given = (size_t)n - head;
    const char *name = to.sun_path;
    if (!*name) { ++name; --given; }
    return given >= length && !memcmp(name, path, length) && (given == length || !name[length]);
}

// The new socket takes over the close-on-exec and non-blocking flags of the old one.
static unsigned long socket_flags(int pid, int fd)
{
    char path[64], line[128];
    unsigned long flags = O_CLOEXEC;
    snprintf(path, sizeof(path), "/proc/%d/fdinfo/%d", pid, fd);
    FILE *info = fopen(path, "re");
    while (info && fgets(line, sizeof(line), info)) if (sscanf(line, "flags: %lo", &flags) == 1) break;
    if (info) fclose(info);
    return flags;
}

static int open_display(int listener, const struct seccomp_notif *call, const char *path)
{
    struct sockaddr_un to;
    socklen_t size;
    int target = (int)call->data.args[0];
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return errno;
    // A hung X server must not hold up the other programs for ever.
    struct timeval limit = {.tv_sec = 5}, none = {0};
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &limit, sizeof(limit));
    int rc = unix_address(&to, path, 1, &size) || connect(fd, (struct sockaddr *)&to, size) ? errno : 0;
    if (!rc) {
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &none, sizeof(none));
        unsigned long flags = socket_flags((int)call->pid, target);
        if (flags & O_NONBLOCK) fcntl(fd, F_SETFL, O_NONBLOCK);
        struct seccomp_notif_addfd add = {
            .id = call->id, .flags = SECCOMP_ADDFD_FLAG_SETFD, .srcfd = (unsigned)fd,
            .newfd = (unsigned)target, .newfd_flags = flags & O_CLOEXEC ? O_CLOEXEC : 0,
        };
        if (ioctl(listener, SECCOMP_IOCTL_NOTIF_ADDFD, &add) < 0) rc = errno;
    }
    close(fd);
    return rc;
}

static int pass_fd(int channel, int *fd, int sending)
{
    char byte = 0;
    union { struct cmsghdr head; char bytes[CMSG_SPACE(sizeof(int))]; } control = {0};
    struct iovec data = {&byte, 1};
    struct msghdr msg = {.msg_iov = &data, .msg_iovlen = 1, .msg_control = &control, .msg_controllen = sizeof(control)};
    if (sending) {
        control.head = (struct cmsghdr){.cmsg_len = CMSG_LEN(sizeof(int)), .cmsg_level = SOL_SOCKET, .cmsg_type = SCM_RIGHTS};
        memcpy(CMSG_DATA(&control.head), fd, sizeof(int));
        return sendmsg(channel, &msg, MSG_NOSIGNAL) == 1 ? 0 : -1;
    }
    if (recvmsg(channel, &msg, MSG_CMSG_CLOEXEC) != 1) return -1;
    struct cmsghdr *head = CMSG_FIRSTHDR(&msg);
    if (!head || head->cmsg_type != SCM_RIGHTS) return -1;
    memcpy(fd, CMSG_DATA(head), sizeof(int));
    return 0;
}

static void serve_display(int channel, const char *path)
{
    // Keep no file of the caller open: its locks and pipes would outlive it.
    int listener;
    if (dup2(channel, 0) || close_range(1, ~0U, 0) || pass_fd(0, &listener, 0)) return;
    // Hangs up when the last offline program has ended.
    for (struct pollfd ready = {.fd = listener, .events = POLLIN};;) {
        if (poll(&ready, 1, -1) < 0) { if (errno == EINTR) continue; return; }
        if (!(ready.revents & POLLIN)) return;
        struct seccomp_notif call = {0};
        if (ioctl(listener, SECCOMP_IOCTL_NOTIF_RECV, &call)) {
            if (errno == EINTR || errno == ENOENT) continue;
            return;
        }
        struct seccomp_notif_resp answer = {.id = call.id};
        if (names_display((int)call.pid, &call.data, path)) answer.error = -open_display(listener, &call, path);
        else answer.flags = SECCOMP_USER_NOTIF_FLAG_CONTINUE;
        ioctl(listener, SECCOMP_IOCTL_NOTIF_SEND, &answer);
    }
}

// Returns the channel for the filter's listener, or -1. Call it in the host's namespace.
static int start_bridge(const char *path)
{
    int pair[2];
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair)) return -1;
    pid_t child = fork();
    if (!child) {
        // Not a child of the editor's launcher, which may wait for all of its own.
        setsid();
        pid_t server = fork();
        if (!server) serve_display(pair[1], path);
        _exit(server < 0);
    }
    close(pair[1]);
    int status = 1;
    while (child > 0 && waitpid(child, &status, 0) < 0 && errno == EINTR) {}
    if (child > 0 && !status) return pair[0];
    close(pair[0]);
    return -1;
}

// Block what a network namespace does not cover. Without a namespace, block
// every internet socket instead: loopback is lost, but nothing gets out.
static int filter(int namespaced, int bridge)
{
    scmp_filter_ctx ctx = seccomp_init(SCMP_ACT_ALLOW);
    if (!ctx) return -1;
    int rc = -1;
    // Keep local IPC, X11, Wayland, audio, and device enumeration available.
    const int domains[] = { AF_PACKET, AF_VSOCK, AF_INET, AF_INET6 };
    size_t count = namespaced ? 2 : 4;
    for (size_t i = 0; i < count; ++i) {
        if (seccomp_rule_add(ctx, SCMP_ACT_ERRNO(ENETUNREACH), SCMP_SYS(socket), 1,
                             SCMP_A0(SCMP_CMP_EQ, domains[i])) < 0) goto out;
    }
    // Async socket creation does not go through the socket syscall.
    if (seccomp_rule_add(ctx, SCMP_ACT_ERRNO(ENOSYS), SCMP_SYS(io_uring_setup), 0) < 0) goto out;
    // The address is longer than an IPv4 one, so 127.0.0.1 does not take the detour.
    if (bridge >= 0 && seccomp_rule_add(ctx, SCMP_ACT_NOTIFY, SCMP_SYS(connect), 1,
                                        SCMP_A2(SCMP_CMP_GT, sizeof(struct sockaddr_in), 0)) < 0) goto out;
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) goto out;
    if (seccomp_load(ctx) == 0) rc = 0;
    if (!rc && bridge >= 0) {
        int listener = seccomp_notify_fd(ctx);
        rc = listener < 0 ? -1 : pass_fd(bridge, &listener, 1);
        if (listener >= 0) close(listener);
    }
out:
    seccomp_release(ctx);
    return rc;
}

static int reachable(const char *path, int abstract)
{
    struct sockaddr_un to;
    socklen_t size;
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    int rc = fd < 0 || unix_address(&to, path, abstract, &size) || connect(fd, (struct sockaddr *)&to, size);
    if (fd >= 0) close(fd);
    return !rc;
}

// An abstract socket belongs to its network namespace, a socket file does not.
// The file of a running X server can be gone: a second X server or a cleanup of
// /tmp removes it. A namespace would then cut the editor off from its screen.
static int display_needs_host(char *path, size_t size)
{
    const char *display = getenv("DISPLAY");
    if (!display) return 0;
    if (!strncmp(display, "unix:", 5)) display += 4;
    if (*display != ':' || !isdigit((unsigned char)display[1])) return 0;
    snprintf(path, size, "/tmp/.X11-unix/X%lu", strtoul(display + 1, NULL, 10));
    return !reachable(path, 0) && reachable(path, 1);
}

// A namespace cannot be left again, and some systems allow creating one but not
// configuring it. Try in a child first, so a refusal leaves this process as it was.
static int isolate(const struct handle *existing)
{
    pid_t child = fork();
    if (child < 0) return -1;
    if (child) {
        int status;
        while (waitpid(child, &status, 0) < 0) if (errno != EINTR) return -1;
        if (!WIFEXITED(status) || WEXITSTATUS(status)) return -1;
    }
    int rc = existing ? enter_namespace(existing) : create_namespace();
    rc = !rc && isolated() ? 0 : -1;
    if (!child) _exit(rc ? 1 : 0);
    return rc ? -2 : 0;
}

// Try the bridge in a child: a filter cannot be removed, and kernels before 5.9 lack the calls.
static int bridge_works(const char *path)
{
    pid_t child = fork();
    if (!child) {
        int bridge = start_bridge(path);
        _exit(bridge < 0 || create_namespace() || filter(1, bridge) || !reachable(path, 0));
    }
    int status = 1;
    while (child > 0 && waitpid(child, &status, 0) < 0 && errno == EINTR) {}
    return child > 0 && !status;
}

// The session file keeps the namespace of the running offline session, so a
// second editor in the same prefix shares its loopback. The caller holds the gate.
static int offline(int session)
{
    char text[64] = {0}, screen[64];
    struct netns ns;
    struct handle found;
    int rc = -1, bridge = -1, host = display_needs_host(screen, sizeof(screen));
    if (host && bridge_works(screen) && (bridge = start_bridge(screen)) >= 0) host = 0;
    if (pread(session, text, sizeof(text) - 1, 1) > 0 &&
        sscanf(text, " %llu %llu", &ns.user, &ns.net) == 2 && !find_namespace(&ns, &found)) {
        rc = isolate(&found);
        close(found.user);
        close(found.net);
    }
    if (rc == -1 && !host) rc = isolate(NULL);
    if (rc == -2) return -1;
    // Without a namespace the screen is in reach anyway. Closing the channel ends the bridge.
    if (rc && bridge >= 0) { close(bridge); bridge = -1; }
    int n = 0;
    if (!rc) {
        int proc = open("/proc", O_DIRECTORY | O_RDONLY | O_CLOEXEC);
        if (proc < 0 || namespace_ids(proc, "self", &ns)) return -1;
        close(proc);
        n = snprintf(text, sizeof(text), " %llu %llu\n", ns.user, ns.net);
    } else {
        fprintf(stderr, "NuxApps: %s. Local connections are blocked too; After Effects can fail in Dynamic Link.\n",
                host ? "the X server's socket file in /tmp/.X11-unix is missing, so a private loopback would hide "
                       "the screen (logging in again restores it)"
                     : "this system does not allow a private loopback");
    }
    if (ftruncate(session, 1) || pwrite(session, text, (size_t)n, 1) != n) return -1;
    rc = filter(!rc, bridge);
    if (bridge >= 0) close(bridge);
    return rc;
}

// Wine can create sockets on behalf of a client in the prefix's existing
// wineserver. Do not mix an online and an offline server in one session.
static int compatible_server(const char *prefix, int blocked)
{
    DIR *proc = opendir("/proc");
    if (!proc) return 0;
    struct dirent *ent;
    int ok = 1;
    while (ok && (ent = readdir(proc))) {
        if (strspn(ent->d_name, "0123456789") != strlen(ent->d_name)) continue;
        int dir = openat(dirfd(proc), ent->d_name, O_DIRECTORY | O_RDONLY | O_CLOEXEC);
        if (dir < 0) continue;
        struct stat st;
        char name[32] = {0};
        if (!fstat(dir, &st) && st.st_uid == geteuid()) {
            int fd = openat(dir, "comm", O_RDONLY | O_CLOEXEC);
            if (fd >= 0) {
                if (read(fd, name, sizeof(name)-1) < 0) name[0] = 0;
                close(fd);
            }
        }
        if (!strncmp(name, "wineserver", 10)) {
            int fd = openat(dir, "environ", O_RDONLY | O_CLOEXEC);
            FILE *env = fd < 0 ? NULL : fdopen(fd, "r");
            if (env) {
                char *item = NULL;
                size_t n = 0;
                int same = 0, restricted = 0;
                while (getdelim(&item, &n, 0, env) > 0) {
                    if (!strncmp(item, "WINEPREFIX=", 11)) {
                        char *real = realpath(item + 11, NULL);
                        same = real && !strcmp(real, prefix);
                        free(real);
                    }
                    if (!strcmp(item, "NUX_NETWORK_MODE=offline")) restricted = 1;
                }
                free(item);
                fclose(env);
                if (same && restricted != blocked) ok = 0;
            } else {
                if (fd >= 0) close(fd);
                if (errno != ENOENT && errno != ESRCH) ok = 0;
            }
        }
        close(dir);
    }
    closedir(proc);
    return ok;
}

// Wine keeps services and device helpers alive while its server is running.
// They are not editor clients; an editor or any other Windows program is.
static int infrastructure(const char *name)
{
    static const char *const names[] = {
        "wineserver", "wine", "wine64", "wine-preloader", "wine64-preloader",
        "services.exe", "winedevice.exe", "plugplay.exe", "svchost.exe",
        "explorer.exe", "conhost.exe", "rpcss.exe", "wineboot.exe",
        "winemenubuilder.exe", "tabtip.exe", "nux-run", NULL
    };
    for (size_t i = 0; names[i]; ++i) if (!strcmp(name, names[i])) return 1;
    return 0;
}

static int wine_client(int dir)
{
    int fd = openat(dir, "cmdline", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return 0;
    char buf[2048];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n <= 0) return 0;
    buf[n] = 0;
    for (ssize_t i = 0; i < n; ++i) if (!buf[i]) buf[i] = ' ';
    for (char *p = buf; *p; ++p) *p = (char)tolower((unsigned char)*p);
    return strstr(buf, ".exe") != NULL;
}

static int editor_running(const char *prefix)
{
    DIR *proc = opendir("/proc");
    if (!proc) return 0;
    struct dirent *ent;
    int running = 0;
    pid_t self = getpid();
    while (!running && (ent = readdir(proc))) {
        if (strspn(ent->d_name, "0123456789") != strlen(ent->d_name)) continue;
        pid_t pid = (pid_t)atoi(ent->d_name);
        if (pid == self) continue;
        int dir = openat(dirfd(proc), ent->d_name, O_DIRECTORY | O_RDONLY | O_CLOEXEC);
        if (dir < 0) continue;
        struct stat st;
        char name[32] = {0};
        if (!fstat(dir, &st) && st.st_uid == geteuid()) {
            int fd = openat(dir, "comm", O_RDONLY | O_CLOEXEC);
            if (fd >= 0) {
                ssize_t n = read(fd, name, sizeof(name) - 1);
                if (n > 0) { name[n] = 0; name[strcspn(name, "\n")] = 0; }
                close(fd);
            }
            if (!infrastructure(name)) {
                int fd_env = openat(dir, "environ", O_RDONLY | O_CLOEXEC);
                FILE *env = fd_env < 0 ? NULL : fdopen(fd_env, "r");
                int same = 0;
                if (env) {
                    char *item = NULL;
                    size_t len = 0;
                    while (getdelim(&item, &len, 0, env) > 0) {
                        if (!strncmp(item, "WINEPREFIX=", 11)) {
                            char *real = realpath(item + 11, NULL);
                            same = real && !strcmp(real, prefix);
                            free(real);
                        }
                    }
                    free(item);
                    fclose(env);
                } else if (fd_env >= 0) close(fd_env);
                if (same && wine_client(dir)) running = 1;
            }
        }
        close(dir);
    }
    closedir(proc);
    return running;
}

// Returns the session file with the gate held, or -1. Closing the file
// releases both locks.
static int join_session(const char *prefix, int blocked)
{
    char path[PATH_MAX];
    if (snprintf(path, sizeof(path), "%s.nux-network", prefix) >= (int)sizeof(path)) return -1;
    int fd = open(path, O_RDWR | O_CREAT | O_NOFOLLOW, 0600);
    if (fd < 0) return -1;
    struct stat st;
    if (fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_uid != geteuid()) goto fail;
    // Serialize changes to the mode byte independently of the shared lifetime lock.
    struct flock gate = {.l_type = F_WRLCK, .l_whence = SEEK_SET, .l_len = 1};
    if (fcntl(fd, F_SETLKW, &gate)) goto fail;
    char wanted = blocked ? '0' : '1', current;
    if (!flock(fd, LOCK_EX | LOCK_NB)) {
        if (pwrite(fd, &wanted, 1, 0) != 1) goto fail;
    } else if (errno != EWOULDBLOCK || pread(fd, &current, 1, 0) != 1 || current != wanted) {
        goto fail;
    }
    if (flock(fd, LOCK_SH | LOCK_NB)) goto fail;
    return fd;
fail:
    close(fd);
    return -1;
}

static int open_gate(int fd)
{
    struct flock gate = {.l_type = F_UNLCK, .l_whence = SEEK_SET, .l_len = 1};
    return fcntl(fd, F_SETLK, &gate);
}

int main(int argc, char **argv)
{
    if (argc < 3 || (strcmp(argv[1], "online") && strcmp(argv[1], "offline"))) return 2;
    int blocked = !strcmp(argv[1], "offline");
    const char *raw = getenv("WINEPREFIX");
    char *prefix = raw && *raw ? realpath(raw, NULL) : NULL;
    if (!prefix) {
        fputs("NuxApps: the Wine prefix does not exist.\n", stderr);
        return 125;
    }
    // An idle wineserver keeps the previous network mode for about three
    // seconds after the editor exits. Wait for it instead of failing a launch
    // right after the user switches internet access. A running editor is a
    // real conflict and fails at once.
    int session = -1;
    for (int attempt = 0; attempt < 60; ++attempt) {
        if (compatible_server(prefix, blocked) && (session = join_session(prefix, blocked)) >= 0) break;
        if (editor_running(prefix)) break;
        struct timespec wait = {0, 100 * 1000 * 1000};
        nanosleep(&wait, NULL);
    }
    if (session < 0) {
        fputs("NuxApps: close the running editor before changing its internet setting, then retry.\n", stderr);
        free(prefix);
        return 125;
    }
    free(prefix);
    if ((blocked && offline(session)) || open_gate(session)) {
        fputs("NuxApps: unable to apply the internet setting. Launch cancelled.\n", stderr);
        return 125;
    }
    if (setenv("NUX_NETWORK_MODE", argv[1], 1)) return 125;
    execvp(argv[2], argv + 2);
    perror("NuxApps: launch");
    return 126;
}

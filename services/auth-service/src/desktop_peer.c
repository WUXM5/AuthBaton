// Darwin's socket_fdinfo includes SDK-specific unions. Keep their layout
// in the SDK and pass only process IDs and a pathname across the Rust ABI.
#include <libproc.h>
#include <stdbool.h>
#include <string.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <unistd.h>

static bool matches(pid_t pid, const char *path, pid_t server,
                    uint64_t expected, uint64_t remote) {
    struct proc_fdinfo fds[4096];
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, sizeof(fds));
    if (bytes <= 0 || bytes > (int)sizeof(fds)) return false;
    for (int i = 0; i < bytes / (int)sizeof(fds[0]); i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo fd = {0};
        if (proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO,
                           &fd, sizeof(fd)) != sizeof(fd)) continue;
        const struct socket_info *s = &fd.psi;
        if (s->soi_kind != SOCKINFO_UN || s->soi_type != SOCK_STREAM) continue;
        const struct un_sockinfo *u = &s->soi_proto.pri_un;
        if (!s->soi_so || !u->unsi_conn_so) continue;
        if (pid == server) {
            if (s->soi_so == expected && u->unsi_conn_so == remote &&
                strncmp(u->unsi_addr.ua_sun.sun_path, path, sizeof(u->unsi_addr.ua_sun.sun_path)) == 0)
                return true;
        } else if (strncmp(u->unsi_caddr.ua_sun.sun_path, path, sizeof(u->unsi_caddr.ua_sun.sun_path)) == 0 &&
                   matches(server, path, server, u->unsi_conn_so, s->soi_so)) {
            return true;
        }
    }
    return false;
}

// Only inspect children of the already verified desktop. Its network helper
// owns the Unix connection. Require both kernel socket handles to agree.
bool am_desktop_peer(pid_t desktop, pid_t server, const char *path) {
    pid_t children[512];
    int bytes = proc_listpids(PROC_PPID_ONLY, desktop, children, sizeof(children));
    if (bytes <= 0 || bytes > (int)sizeof(children)) return false;
    const char prefix[] = "/Applications/ChatGPT.app/Contents/Frameworks/";
    for (int i = 0; i < bytes / (int)sizeof(children[0]); i++) {
        const pid_t child = children[i];
        char exe[PROC_PIDPATHINFO_MAXSIZE];
        if (child <= 1 || child == server || proc_pidpath(child, exe, sizeof(exe)) <= 0 ||
            strncmp(exe, prefix, sizeof(prefix) - 1) != 0) continue;
        struct proc_bsdinfo info;
        if (proc_pidinfo(child, PROC_PIDTBSDINFO, 0, &info, sizeof(info)) != sizeof(info) ||
            info.pbi_ppid != (uint32_t)desktop || info.pbi_uid != geteuid()) continue;
        if (matches(child, path, server, 0, 0)) return true;
    }
    return false;
}

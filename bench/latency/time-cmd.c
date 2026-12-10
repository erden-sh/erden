/* Time one command with CLOCK_MONOTONIC and collect its resource use.
 *
 * Wall time is the child only: from just before fork to wait4's return.
 * Peak memory and CPU prefer a fresh cgroup (the command and its children):
 * memory.peak, and cpu.stat user_usec + system_usec. Without a cgroup,
 * ru_maxrss and ru_utime + ru_stime of the direct child are the fallback
 * (children the command spawns are not included).
 *
 * stdout is one line:
 *   wall_ns user_ns sys_ns maxrss_kb tree_user_ns tree_sys_ns tree_peak_bytes status
 * tree_* are -1 when cgroup accounting is unavailable.
 * status is the exit code, or 128+signal.
 */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static void die(const char *message) {
    fprintf(stderr, "time-cmd: %s: %s\n", message, strerror(errno));
    exit(125);
}

static long long now_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        die("clock_gettime");
    }
    return (long long)ts.tv_sec * 1000000000LL + (long long)ts.tv_nsec;
}

static long long timeval_ns(struct timeval tv) {
    return (long long)tv.tv_sec * 1000000000LL + (long long)tv.tv_usec * 1000LL;
}

static int read_file(const char *path, char *buf, size_t len) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    ssize_t n = read(fd, buf, len - 1);
    close(fd);
    if (n < 0) {
        return -1;
    }
    buf[n] = '\0';
    return 0;
}

static long long field_usec(const char *text, const char *key) {
    const char *line = text;
    size_t key_len = strlen(key);
    while (*line != '\0') {
        if (strncmp(line, key, key_len) == 0 && line[key_len] == ' ') {
            return atoll(line + key_len + 1);
        }
        const char *next = strchr(line, '\n');
        if (next == NULL) {
            break;
        }
        line = next + 1;
    }
    return -1;
}

static int make_cgroup(const char *parent, char *path, size_t path_len) {
    if (parent == NULL || parent[0] == '\0' || strcmp(parent, "-") == 0) {
        return 0;
    }
    if (snprintf(path, path_len, "%s/erden-latency-%d", parent, getpid()) >= (int)path_len) {
        return 0;
    }
    if (mkdir(path, 0755) != 0) {
        return 0;
    }
    char probe[4096];
    if (snprintf(probe, sizeof probe, "%s/memory.peak", path) >= (int)sizeof probe || access(probe, R_OK) != 0) {
        rmdir(path);
        path[0] = '\0';
        return 0;
    }
    return 1;
}

static void join_cgroup(const char *path) {
    char procs[4096];
    if (snprintf(procs, sizeof procs, "%s/cgroup.procs", path) >= (int)sizeof procs) {
        return;
    }
    int fd = open(procs, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        return;
    }
    char buf[32];
    int n = snprintf(buf, sizeof buf, "%d", getpid());
    if (n > 0) {
        (void)write(fd, buf, (size_t)n);
    }
    close(fd);
}

static void read_cgroup(const char *path, long long *user_ns, long long *sys_ns, long long *peak_bytes) {
    *user_ns = -1;
    *sys_ns = -1;
    *peak_bytes = -1;
    char buf[4096];
    char file[4096];
    if (snprintf(file, sizeof file, "%s/memory.peak", path) < (int)sizeof file && read_file(file, buf, sizeof buf) == 0) {
        *peak_bytes = atoll(buf);
    }
    if (snprintf(file, sizeof file, "%s/cpu.stat", path) < (int)sizeof file && read_file(file, buf, sizeof buf) == 0) {
        long long user = field_usec(buf, "user_usec");
        long long sys = field_usec(buf, "system_usec");
        if (user >= 0 && sys >= 0) {
            *user_ns = user * 1000LL;
            *sys_ns = sys * 1000LL;
        } else {
            long long usage = field_usec(buf, "usage_usec");
            if (usage >= 0) {
                *user_ns = usage * 1000LL;
                *sys_ns = 0;
            }
        }
    }
}

static void release_cgroup(const char *path) {
    if (path[0] == '\0') {
        return;
    }
    if (rmdir(path) == 0) {
        return;
    }
    /* A daemon the command forked may still be in the group. Leave it. */
}

int main(int argc, char **argv) {
    if (argc < 6 || strcmp(argv[4], "--") != 0) {
        fprintf(stderr, "usage: time-cmd <stdout> <stderr> <cgroup-parent|-> -- <cmd> [args...]\n");
        return 125;
    }
    const char *stdout_path = argv[1];
    const char *stderr_path = argv[2];
    const char *cgroup_parent = argv[3];
    char **cmd = &argv[5];

    int out_fd = open(stdout_path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    int err_fd = open(stderr_path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    if (out_fd < 0 || err_fd < 0) {
        die("open output");
    }

    char cgroup[4096];
    cgroup[0] = '\0';
    int have_cgroup = make_cgroup(cgroup_parent, cgroup, sizeof cgroup);

    long long start = now_ns();
    pid_t pid = fork();
    if (pid < 0) {
        die("fork");
    }
    if (pid == 0) {
        if (have_cgroup) {
            join_cgroup(cgroup);
        }
        if (dup2(out_fd, STDOUT_FILENO) < 0 || dup2(err_fd, STDERR_FILENO) < 0) {
            _exit(127);
        }
        int devnull = open("/dev/null", O_RDONLY);
        if (devnull >= 0) {
            (void)dup2(devnull, STDIN_FILENO);
            close(devnull);
        }
        execvp(cmd[0], cmd);
        _exit(127);
    }
    close(out_fd);
    close(err_fd);

    int wait_status = 0;
    struct rusage usage;
    memset(&usage, 0, sizeof usage);
    if (wait4(pid, &wait_status, 0, &usage) < 0) {
        die("wait4");
    }
    long long wall = now_ns() - start;

    long long tree_user = -1;
    long long tree_sys = -1;
    long long tree_peak = -1;
    if (have_cgroup) {
        read_cgroup(cgroup, &tree_user, &tree_sys, &tree_peak);
        release_cgroup(cgroup);
    }

    int status;
    if (WIFEXITED(wait_status)) {
        status = WEXITSTATUS(wait_status);
    } else if (WIFSIGNALED(wait_status)) {
        status = 128 + WTERMSIG(wait_status);
    } else {
        status = 255;
    }

    printf(
        "%lld %lld %lld %lld %lld %lld %lld %d\n",
        wall,
        timeval_ns(usage.ru_utime),
        timeval_ns(usage.ru_stime),
        (long long)usage.ru_maxrss,
        tree_user,
        tree_sys,
        tree_peak,
        status);
    return 0;
}

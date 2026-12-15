/* Time one command with CLOCK_MONOTONIC and collect its resource use.
 *
 * Same clock and cgroup accounting as bench/latency/time-cmd.c. This copy adds
 * a stdin file because a command hook receives its JSON on stdin. The latency
 * timer closes stdin, and this file does not change that timer.
 *
 * Wall time is the child only: from just before fork to wait4's return.
 * stdout is one line:
 *   wall_ns user_ns sys_ns maxrss_kb tree_user_ns tree_sys_ns tree_peak_bytes status
 * tree_* are -1 when cgroup accounting is unavailable.
 * status is the exit code, or 128+signal.
 *
 * A stdin path of "-" is /dev/null.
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
    ssize_t n;
    if (fd < 0) {
        return -1;
    }
    n = read(fd, buf, len - 1);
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
    char probe[4096];
    if (parent == NULL || parent[0] == '\0' || strcmp(parent, "-") == 0) {
        return 0;
    }
    if (snprintf(path, path_len, "%s/erden-hook-%d", parent, getpid()) >= (int)path_len) {
        return 0;
    }
    if (mkdir(path, 0755) != 0) {
        return 0;
    }
    if (snprintf(probe, sizeof probe, "%s/memory.peak", path) >= (int)sizeof probe || access(probe, R_OK) != 0) {
        rmdir(path);
        path[0] = '\0';
        return 0;
    }
    return 1;
}

static void join_cgroup(const char *path) {
    char procs[4096];
    char buf[32];
    int fd;
    int n;
    if (snprintf(procs, sizeof procs, "%s/cgroup.procs", path) >= (int)sizeof procs) {
        return;
    }
    fd = open(procs, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        return;
    }
    n = snprintf(buf, sizeof buf, "%d", getpid());
    if (n > 0) {
        (void)write(fd, buf, (size_t)n);
    }
    close(fd);
}

static void read_cgroup(const char *path, long long *user_ns, long long *sys_ns, long long *peak_bytes) {
    char buf[4096];
    char file[4096];
    *user_ns = -1;
    *sys_ns = -1;
    *peak_bytes = -1;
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
}

int main(int argc, char **argv) {
    const char *stdin_path;
    const char *stdout_path;
    const char *stderr_path;
    const char *cgroup_parent;
    char **cmd;
    int in_fd;
    int out_fd;
    int err_fd;
    char cgroup[4096];
    int have_cgroup;
    long long start;
    pid_t pid;
    int wait_status = 0;
    struct rusage usage;
    long long wall;
    long long tree_user = -1;
    long long tree_sys = -1;
    long long tree_peak = -1;
    int status;
    if (argc < 7 || strcmp(argv[5], "--") != 0) {
        fprintf(stderr, "usage: time-cmd <stdin> <stdout> <stderr> <cgroup-parent|-> -- <cmd> [args...]\n");
        return 125;
    }
    stdin_path = argv[1];
    stdout_path = argv[2];
    stderr_path = argv[3];
    cgroup_parent = argv[4];
    cmd = &argv[6];
    if (strcmp(stdin_path, "-") == 0) {
        in_fd = open("/dev/null", O_RDONLY | O_CLOEXEC);
    } else {
        in_fd = open(stdin_path, O_RDONLY | O_CLOEXEC);
    }
    out_fd = open(stdout_path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    err_fd = open(stderr_path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    if (in_fd < 0 || out_fd < 0 || err_fd < 0) {
        die("open output");
    }
    cgroup[0] = '\0';
    have_cgroup = make_cgroup(cgroup_parent, cgroup, sizeof cgroup);
    start = now_ns();
    pid = fork();
    if (pid < 0) {
        die("fork");
    }
    if (pid == 0) {
        if (have_cgroup) {
            join_cgroup(cgroup);
        }
        if (dup2(in_fd, STDIN_FILENO) < 0 || dup2(out_fd, STDOUT_FILENO) < 0 || dup2(err_fd, STDERR_FILENO) < 0) {
            _exit(127);
        }
        execvp(cmd[0], cmd);
        _exit(127);
    }
    close(in_fd);
    close(out_fd);
    close(err_fd);
    memset(&usage, 0, sizeof usage);
    if (wait4(pid, &wait_status, 0, &usage) < 0) {
        die("wait4");
    }
    wall = now_ns() - start;
    if (have_cgroup) {
        read_cgroup(cgroup, &tree_user, &tree_sys, &tree_peak);
        release_cgroup(cgroup);
    }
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

/* Minimal MCP stdio server and the client that times it.
 *
 * Documented MCP stdio (spec 2025-06-18) is newline-delimited JSON-RPC: one
 * message per line, no embedded newlines. This file implements that framing.
 * It is not a general MCP SDK.
 *
 *   erden-mcp serve -- <artifact> [args...]
 *   erden-mcp bench --project <dir> --mutate none|comment|literal --warmup N --count N -- <artifact> [args...]
 *
 * serve appends: check <project> --offline --json
 * bench prints "startup_ns <n>" and one "call_ns <n>" per measured call.
 */
#define _GNU_SOURCE

#include "json.h"

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static long long now_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (long long)ts.tv_sec * 1000000000LL + (long long)ts.tv_nsec;
}

static int write_all(int fd, const char *buf, size_t n) {
    size_t off = 0;
    while (off < n) {
        ssize_t wrote = write(fd, buf + off, n - off);
        if (wrote < 0) {
            if (errno == EINTR) {
                continue;
            }
            return -1;
        }
        off += (size_t)wrote;
    }
    return 0;
}

struct lines {
    int fd;
    char *buf;
    size_t len;
    size_t cap;
};

static int read_line(struct lines *in, char **line, size_t *line_len) {
    for (;;) {
        char *nl = memchr(in->buf, '\n', in->len);
        if (nl != NULL) {
            size_t n = (size_t)(nl - in->buf);
            *line = in->buf;
            *line_len = n;
            return 1;
        }
        if (in->len + 4096 > in->cap) {
            size_t cap = in->cap == 0 ? 8192 : in->cap * 2;
            char *next;
            if (cap > 8 * 1024 * 1024) {
                return -1;
            }
            next = realloc(in->buf, cap);
            if (next == NULL) {
                return -1;
            }
            in->buf = next;
            in->cap = cap;
        }
        ssize_t got = read(in->fd, in->buf + in->len, in->cap - in->len);
        if (got == 0) {
            return 0;
        }
        if (got < 0) {
            if (errno == EINTR) {
                continue;
            }
            return -1;
        }
        in->len += (size_t)got;
    }
}

static void consume_line(struct lines *in, size_t n) {
    size_t drop = n + 1;
    memmove(in->buf, in->buf + drop, in->len - drop);
    in->len -= drop;
}

static int append_bytes(char **buf, size_t *len, size_t *cap, const char *text, size_t n) {
    if (*len + n + 1 > *cap) {
        size_t next_cap = *cap == 0 ? 1024 : *cap;
        char *next;
        while (*len + n + 1 > next_cap) {
            next_cap *= 2;
        }
        next = realloc(*buf, next_cap);
        if (next == NULL) {
            return -1;
        }
        *buf = next;
        *cap = next_cap;
    }
    memcpy(*buf + *len, text, n);
    *len += n;
    (*buf)[*len] = '\0';
    return 0;
}

static int append_escaped(char **buf, size_t *len, size_t *cap, const char *text, size_t n) {
    size_t i;
    for (i = 0; i < n; i += 1) {
        unsigned char ch = (unsigned char)text[i];
        char tmp[8];
        size_t tn = 0;
        if (ch == '"' || ch == '\\') {
            tmp[0] = '\\';
            tmp[1] = (char)ch;
            tn = 2;
        } else if (ch == '\n') {
            tmp[0] = '\\';
            tmp[1] = 'n';
            tn = 2;
        } else if (ch == '\r') {
            tmp[0] = '\\';
            tmp[1] = 'r';
            tn = 2;
        } else if (ch == '\t') {
            tmp[0] = '\\';
            tmp[1] = 't';
            tn = 2;
        } else if (ch < 0x20) {
            tn = (size_t)snprintf(tmp, sizeof tmp, "\\u%04x", ch);
        } else {
            tmp[0] = (char)ch;
            tn = 1;
        }
        if (append_bytes(buf, len, cap, tmp, tn) != 0) {
            return -1;
        }
    }
    return 0;
}

static int read_file_max(const char *path, char **out, size_t *out_len) {
    FILE *file = fopen(path, "rb");
    char *buf;
    size_t cap = 4096;
    size_t n = 0;
    if (file == NULL) {
        return -1;
    }
    buf = malloc(cap);
    if (buf == NULL) {
        fclose(file);
        return -1;
    }
    for (;;) {
        size_t got;
        if (n + 2048 > cap) {
            char *next;
            cap *= 2;
            if (cap > 4 * 1024 * 1024) {
                free(buf);
                fclose(file);
                return -1;
            }
            next = realloc(buf, cap);
            if (next == NULL) {
                free(buf);
                fclose(file);
                return -1;
            }
            buf = next;
        }
        got = fread(buf + n, 1, cap - n, file);
        n += got;
        if (got == 0) {
            break;
        }
    }
    fclose(file);
    *out = buf;
    *out_len = n;
    return 0;
}

static int run_check(char *const artifact[], const char *project, int *status, char **stdout_buf, size_t *stdout_len) {
    char out_path[] = "/tmp/erden-mcp-out-XXXXXX";
    char err_path[] = "/tmp/erden-mcp-err-XXXXXX";
    int out_fd = mkstemp(out_path);
    int err_fd = mkstemp(err_path);
    size_t prefix = 0;
    char **argv;
    pid_t pid;
    int wait_status = 0;
    size_t i;
    if (out_fd < 0 || err_fd < 0) {
        return -1;
    }
    while (artifact[prefix] != NULL) {
        prefix += 1;
    }
    argv = calloc(prefix + 5, sizeof *argv);
    if (argv == NULL) {
        return -1;
    }
    for (i = 0; i < prefix; i += 1) {
        argv[i] = artifact[i];
    }
    argv[prefix] = "check";
    argv[prefix + 1] = (char *)project;
    argv[prefix + 2] = "--offline";
    argv[prefix + 3] = "--json";
    argv[prefix + 4] = NULL;
    pid = fork();
    if (pid < 0) {
        free(argv);
        return -1;
    }
    if (pid == 0) {
        if (dup2(out_fd, STDOUT_FILENO) < 0 || dup2(err_fd, STDERR_FILENO) < 0) {
            _exit(127);
        }
        int devnull = open("/dev/null", O_RDONLY);
        if (devnull >= 0) {
            (void)dup2(devnull, STDIN_FILENO);
        }
        execvp(argv[0], argv);
        _exit(127);
    }
    close(out_fd);
    close(err_fd);
    if (waitpid(pid, &wait_status, 0) < 0) {
        free(argv);
        return -1;
    }
    free(argv);
    if (WIFEXITED(wait_status)) {
        *status = WEXITSTATUS(wait_status);
    } else if (WIFSIGNALED(wait_status)) {
        *status = 128 + WTERMSIG(wait_status);
    } else {
        *status = 255;
    }
    if (read_file_max(out_path, stdout_buf, stdout_len) != 0) {
        unlink(out_path);
        unlink(err_path);
        return -1;
    }
    unlink(out_path);
    unlink(err_path);
    return 0;
}

static int respond(int fd, const char *body) {
    if (write_all(fd, body, strlen(body)) != 0) {
        return -1;
    }
    return write_all(fd, "\n", 1);
}

static int serve(char *const artifact[]) {
    struct lines in;
    memset(&in, 0, sizeof in);
    in.fd = STDIN_FILENO;
    signal(SIGPIPE, SIG_IGN);
    for (;;) {
        char *line = NULL;
        size_t line_len = 0;
        int got = read_line(&in, &line, &line_len);
        JsonFields fields;
        char saved;
        if (got == 0) {
            return 0;
        }
        if (got < 0) {
            fprintf(stderr, "erden-mcp: failed reading a message\n");
            return 1;
        }
        saved = line[line_len];
        line[line_len] = '\0';
        if (line_len == 0) {
            line[line_len] = saved;
            consume_line(&in, line_len);
            continue;
        }
        if (json_fields_parse(line, line_len, &fields) != 0) {
            if (respond(STDOUT_FILENO, "{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32700,\"message\":\"parse error\"}}") != 0) {
                return 1;
            }
        } else if (strcmp(fields.method, "initialize") == 0 && fields.has_id) {
            char body[512];
            snprintf(
                body,
                sizeof body,
                "{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{\"tools\":{}},\"serverInfo\":{\"name\":\"erden-hook-e2e\",\"version\":\"0\"}}}",
                fields.id_raw);
            if (respond(STDOUT_FILENO, body) != 0) {
                return 1;
            }
        } else if (strcmp(fields.method, "notifications/initialized") == 0) {
            /* no response */
        } else if (strcmp(fields.method, "tools/list") == 0 && fields.has_id) {
            char body[640];
            snprintf(
                body,
                sizeof body,
                "{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"tools\":[{\"name\":\"erden_check\",\"description\":\"Run erden check --offline --json\",\"inputSchema\":{\"type\":\"object\",\"properties\":{\"project\":{\"type\":\"string\"}},\"required\":[\"project\"]}}]}}",
                fields.id_raw);
            if (respond(STDOUT_FILENO, body) != 0) {
                return 1;
            }
        } else if (strcmp(fields.method, "tools/call") == 0 && fields.has_id) {
            int status = 0;
            char *report = NULL;
            size_t report_len = 0;
            char *body = NULL;
            size_t body_len = 0;
            size_t body_cap = 0;
            const char *is_error = "false";
            int failed = 0;
            if (strcmp(fields.tool, "erden_check") != 0 || fields.project[0] == '\0') {
                failed = 1;
            } else if (run_check(artifact, fields.project, &status, &report, &report_len) != 0) {
                failed = 1;
            }
            if (failed) {
                status = 3;
                free(report);
                report = NULL;
                report_len = 0;
            }
            if (status != 0) {
                is_error = "true";
            }
            {
                const char *head = "{\"jsonrpc\":\"2.0\",\"id\":";
                const char *mid = ",\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"";
                if (append_bytes(&body, &body_len, &body_cap, head, strlen(head)) != 0 ||
                    append_bytes(&body, &body_len, &body_cap, fields.id_raw, strlen(fields.id_raw)) != 0 ||
                    append_bytes(&body, &body_len, &body_cap, mid, strlen(mid)) != 0 ||
                    append_escaped(&body, &body_len, &body_cap, report == NULL ? "" : report, report_len) != 0) {
                free(report);
                free(body);
                return 1;
            }
            {
                char tail[64];
                snprintf(tail, sizeof tail, "\"}],\"isError\":%s}}", is_error);
                if (append_bytes(&body, &body_len, &body_cap, tail, strlen(tail)) != 0 || respond(STDOUT_FILENO, body) != 0) {
                    free(report);
                    free(body);
                    return 1;
                }
            }
            free(report);
            free(body);
            }
        } else if (fields.has_id) {
            char body[256];
            snprintf(
                body,
                sizeof body,
                "{\"jsonrpc\":\"2.0\",\"id\":%s,\"error\":{\"code\":-32601,\"message\":\"method not found\"}}",
                fields.id_raw);
            if (respond(STDOUT_FILENO, body) != 0) {
                return 1;
            }
        }
        line[line_len] = saved;
        consume_line(&in, line_len);
    }
}

static int send_line(int fd, const char *text) {
    if (write_all(fd, text, strlen(text)) != 0) {
        return -1;
    }
    return write_all(fd, "\n", 1);
}

static int call_ok(const char *line, size_t n) {
    const char *error = "\"isError\":true";
    const char *passed_a = "\"outcome\":\"passed\"";
    const char *passed_b = "\\\"outcome\\\":\\\"passed\\\"";
    if (n >= strlen(error) && memmem(line, n, error, strlen(error)) != NULL) {
        return 0;
    }
    if (memmem(line, n, passed_a, strlen(passed_a)) != NULL) {
        return 1;
    }
    if (memmem(line, n, passed_b, strlen(passed_b)) != NULL) {
        return 1;
    }
    return 0;
}

static int mutate_comment(const char *project, int index) {
    char path[4096];
    FILE *file;
    if (snprintf(path, sizeof path, "%s/ontology.ttl", project) >= (int)sizeof path) {
        return -1;
    }
    file = fopen(path, "ab");
    if (file == NULL) {
        return -1;
    }
    if (fprintf(file, "\n# comment %d\n", index) < 0) {
        fclose(file);
        return -1;
    }
    fclose(file);
    return 0;
}

static int mutate_literal(const char *project, int index, char *literal, size_t literal_cap) {
    char path[4096];
    char *text = NULL;
    size_t text_len = 0;
    char from[80];
    char to[80];
    char *found;
    FILE *file;
    if (snprintf(path, sizeof path, "%s/ontology.ttl", project) >= (int)sizeof path) {
        return -1;
    }
    if (snprintf(from, sizeof from, "\"%s\"", literal) >= (int)sizeof from) {
        return -1;
    }
    if (snprintf(to, sizeof to, "\"name%d\"", index) >= (int)sizeof to) {
        return -1;
    }
    if (read_file_max(path, &text, &text_len) != 0) {
        return -1;
    }
    found = memmem(text, text_len, from, strlen(from));
    if (found == NULL) {
        free(text);
        return -1;
    }
    file = fopen(path, "wb");
    if (file == NULL) {
        free(text);
        return -1;
    }
    if (fwrite(text, 1, (size_t)(found - text), file) != (size_t)(found - text) ||
        fwrite(to, 1, strlen(to), file) != strlen(to) ||
        fwrite(found + strlen(from), 1, text_len - (size_t)(found + strlen(from) - text), file) !=
            text_len - (size_t)(found + strlen(from) - text)) {
        fclose(file);
        free(text);
        return -1;
    }
    fclose(file);
    free(text);
    if (snprintf(literal, literal_cap, "name%d", index) >= (int)literal_cap) {
        return -1;
    }
    return 0;
}

static int bench(int argc, char **argv) {
    const char *project = NULL;
    const char *mutate = "none";
    int warmup = 0;
    int count = 1;
    int i;
    int sep = -1;
    char exe[4096];
    ssize_t exe_n;
    int to_child[2];
    int from_child[2];
    pid_t pid;
    struct lines in;
    long long t0;
    long long t1;
    int id = 1;
    char literal[64];
    memcpy(literal, "login", 6);
    for (i = 1; i < argc; i += 1) {
        if (strcmp(argv[i], "--") == 0) {
            sep = i;
            break;
        }
        if (strcmp(argv[i], "--project") == 0 && i + 1 < argc) {
            i += 1;
            project = argv[i];
        } else if (strcmp(argv[i], "--mutate") == 0 && i + 1 < argc) {
            i += 1;
            mutate = argv[i];
        } else if (strcmp(argv[i], "--warmup") == 0 && i + 1 < argc) {
            i += 1;
            warmup = atoi(argv[i]);
        } else if (strcmp(argv[i], "--count") == 0 && i + 1 < argc) {
            i += 1;
            count = atoi(argv[i]);
        } else {
            fprintf(stderr, "erden-mcp: unknown bench argument\n");
            return 1;
        }
    }
    if (project == NULL || sep < 0 || sep + 1 >= argc || count < 0 || warmup < 0) {
        fprintf(stderr, "erden-mcp: bench needs --project and a command after --\n");
        return 1;
    }
    exe_n = readlink("/proc/self/exe", exe, sizeof exe - 1);
    if (exe_n < 0) {
        fprintf(stderr, "erden-mcp: could not resolve its own path\n");
        return 1;
    }
    exe[exe_n] = '\0';
    if (pipe(to_child) != 0 || pipe(from_child) != 0) {
        fprintf(stderr, "erden-mcp: pipe failed\n");
        return 1;
    }
    t0 = now_ns();
    pid = fork();
    if (pid < 0) {
        return 1;
    }
    if (pid == 0) {
        char **child_argv;
        size_t n = 0;
        size_t k;
        while (argv[sep + 1 + n] != NULL) {
            n += 1;
        }
        child_argv = calloc(n + 4, sizeof *child_argv);
        if (child_argv == NULL) {
            _exit(127);
        }
        child_argv[0] = exe;
        child_argv[1] = "serve";
        child_argv[2] = "--";
        for (k = 0; k < n; k += 1) {
            child_argv[3 + k] = argv[sep + 1 + k];
        }
        close(to_child[1]);
        close(from_child[0]);
        if (dup2(to_child[0], STDIN_FILENO) < 0 || dup2(from_child[1], STDOUT_FILENO) < 0) {
            _exit(127);
        }
        execv(exe, child_argv);
        _exit(127);
    }
    close(to_child[0]);
    close(from_child[1]);
    memset(&in, 0, sizeof in);
    in.fd = from_child[0];
    {
        char init[256];
        char *line = NULL;
        size_t line_len = 0;
        snprintf(init, sizeof init, "{\"jsonrpc\":\"2.0\",\"id\":%d,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"clientInfo\":{\"name\":\"erden-hook-e2e\",\"version\":\"0\"}}}", id);
        id += 1;
        if (send_line(to_child[1], init) != 0 || read_line(&in, &line, &line_len) != 1) {
            fprintf(stderr, "erden-mcp: initialize failed\n");
            return 1;
        }
        t1 = now_ns();
        consume_line(&in, line_len);
        printf("startup_ns %lld\n", t1 - t0);
        fflush(stdout);
        if (send_line(to_child[1], "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}") != 0) {
            return 1;
        }
    }
    for (i = 0; i < warmup + count; i += 1) {
        char request[8192];
        char *line = NULL;
        size_t line_len = 0;
        long long c0;
        long long c1;
        int measured = i >= warmup;
        int index = i - warmup + 1;
        if (measured && strcmp(mutate, "comment") == 0 && mutate_comment(project, index) != 0) {
            fprintf(stderr, "erden-mcp: comment edit failed\n");
            return 1;
        }
        if (measured && strcmp(mutate, "literal") == 0 && mutate_literal(project, index, literal, sizeof literal) != 0) {
            fprintf(stderr, "erden-mcp: literal edit failed\n");
            return 1;
        }
        if (snprintf(
                request,
                sizeof request,
                "{\"jsonrpc\":\"2.0\",\"id\":%d,\"method\":\"tools/call\",\"params\":{\"name\":\"erden_check\",\"arguments\":{\"project\":\"%s\"}}}",
                id,
                project) >= (int)sizeof request) {
            fprintf(stderr, "erden-mcp: project path does not fit the request\n");
            return 1;
        }
        id += 1;
        c0 = now_ns();
        if (send_line(to_child[1], request) != 0 || read_line(&in, &line, &line_len) != 1) {
            fprintf(stderr, "erden-mcp: tools/call failed\n");
            return 1;
        }
        c1 = now_ns();
        if (!call_ok(line, line_len)) {
            fprintf(stderr, "erden-mcp: tools/call did not report a passing check\n");
            return 1;
        }
        consume_line(&in, line_len);
        if (measured) {
            printf("call_ns %lld\n", c1 - c0);
            fflush(stdout);
        }
    }
    close(to_child[1]);
    waitpid(pid, NULL, 0);
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: erden-mcp serve -- <artifact> | erden-mcp bench [options] -- <artifact>\n");
        return 1;
    }
    if (strcmp(argv[1], "serve") == 0) {
        int sep = -1;
        int i;
        for (i = 2; i < argc; i += 1) {
            if (strcmp(argv[i], "--") == 0) {
                sep = i;
                break;
            }
        }
        if (sep < 0 || sep + 1 >= argc) {
            fprintf(stderr, "erden-mcp: serve needs a command after --\n");
            return 1;
        }
        return serve(&argv[sep + 1]);
    }
    if (strcmp(argv[1], "bench") == 0) {
        return bench(argc - 1, argv + 1);
    }
    fprintf(stderr, "erden-mcp: unknown mode\n");
    return 1;
}

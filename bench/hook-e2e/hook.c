/* Hook wrapper. Reads the documented Claude Code hook JSON on stdin, runs the
 * artifact, and writes one decision object on stdout.
 *
 *   erden-hook --event <PreToolUse|PostToolUse|Stop> [--parse-only] [--report <file>] -- <artifact> [args...]
 *
 * Exit 0 and a decision object is the documented structured-control path.
 * Exit 2 is the documented blocking error when the input cannot be read or the
 * check cannot finish. A 60s alarm is this harness's hang cap, under the
 * documented 600s command-hook default.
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
#include <unistd.h>

static pid_t child_pid = -1;

static void on_alarm(int signo) {
    (void)signo;
    if (child_pid > 0) {
        kill(-child_pid, SIGKILL);
        kill(child_pid, SIGKILL);
    }
}

static int read_all(int fd, char **out, size_t *out_len) {
    size_t cap = 4096;
    size_t n = 0;
    char *buf = malloc(cap);
    if (buf == NULL) {
        return -1;
    }
    for (;;) {
        ssize_t got;
        if (n + 2048 > cap) {
            char *next;
            cap *= 2;
            if (cap > 1024 * 1024) {
                free(buf);
                return -1;
            }
            next = realloc(buf, cap);
            if (next == NULL) {
                free(buf);
                return -1;
            }
            buf = next;
        }
        got = read(fd, buf + n, cap - n);
        if (got == 0) {
            break;
        }
        if (got < 0) {
            if (errno == EINTR) {
                continue;
            }
            free(buf);
            return -1;
        }
        n += (size_t)got;
    }
    *out = buf;
    *out_len = n;
    return 0;
}

static void emit_allow(const char *event) {
    if (strcmp(event, "PreToolUse") == 0) {
        fputs(
            "{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"allow\",\"permissionDecisionReason\":\"erden check passed\"}}\n",
            stdout);
    } else if (strcmp(event, "PostToolUse") == 0) {
        fputs("{\"hookSpecificOutput\":{\"hookEventName\":\"PostToolUse\"}}\n", stdout);
    } else {
        fputs("{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\"}}\n", stdout);
    }
}

static void emit_deny(const char *event) {
    if (strcmp(event, "PreToolUse") == 0) {
        fputs(
            "{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"erden check failed\"}}\n",
            stdout);
    } else if (strcmp(event, "PostToolUse") == 0) {
        fputs(
            "{\"decision\":\"block\",\"reason\":\"erden check failed\",\"hookSpecificOutput\":{\"hookEventName\":\"PostToolUse\"}}\n",
            stdout);
    } else {
        fputs("{\"decision\":\"block\",\"reason\":\"erden check failed\"}\n", stdout);
    }
}

static int known_event(const char *event) {
    return strcmp(event, "PreToolUse") == 0 || strcmp(event, "PostToolUse") == 0 || strcmp(event, "Stop") == 0;
}

static int self_check(void) {
    static const char pre[] =
        "{\"hook_event_name\":\"PreToolUse\",\"tool_name\":\"Edit\",\"tool_input\":{\"file_path\":\"/tmp/a\"}}";
    static const char post[] = "{\"hook_event_name\":\"PostToolUse\",\"tool_name\":\"Write\",\"duration_ms\":1}";
    static const char stop[] = "{\"hook_event_name\":\"Stop\",\"stop_hook_active\":false,\"background_tasks\":[]}";
    static const char bad[] = "{\"hook_event_name\":";
    JsonFields fields;
    if (json_fields_parse(pre, sizeof pre - 1, &fields) != 0 || strcmp(fields.hook_event_name, "PreToolUse") != 0 ||
        strcmp(fields.tool_name, "Edit") != 0) {
        fprintf(stderr, "erden-hook: self-check failed on PreToolUse\n");
        return 1;
    }
    if (json_fields_parse(post, sizeof post - 1, &fields) != 0 || strcmp(fields.tool_name, "Write") != 0) {
        fprintf(stderr, "erden-hook: self-check failed on PostToolUse\n");
        return 1;
    }
    if (json_fields_parse(stop, sizeof stop - 1, &fields) != 0 || strcmp(fields.hook_event_name, "Stop") != 0 ||
        fields.tool_name[0] != '\0') {
        fprintf(stderr, "erden-hook: self-check failed on Stop\n");
        return 1;
    }
    if (json_fields_parse(bad, sizeof bad - 1, &fields) == 0) {
        fprintf(stderr, "erden-hook: self-check accepted truncated JSON\n");
        return 1;
    }
    return 0;
}

static int run_child(char *const argv[], const char *report_path, int *status) {
    int out_fd = -1;
    int err_fd = -1;
    char err_path[] = "/tmp/erden-hook-err-XXXXXX";
    pid_t pid;
    int wait_status = 0;
    if (report_path != NULL) {
        out_fd = open(report_path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    } else {
        out_fd = open("/dev/null", O_WRONLY | O_CLOEXEC);
    }
    err_fd = mkstemp(err_path);
    if (out_fd < 0 || err_fd < 0) {
        fprintf(stderr, "erden-hook: could not open output files\n");
        return -1;
    }
    pid = fork();
    if (pid < 0) {
        fprintf(stderr, "erden-hook: fork failed\n");
        return -1;
    }
    if (pid == 0) {
        if (setpgid(0, 0) != 0) {
            _exit(127);
        }
        if (dup2(out_fd, STDOUT_FILENO) < 0 || dup2(err_fd, STDERR_FILENO) < 0) {
            _exit(127);
        }
        execvp(argv[0], argv);
        _exit(127);
    }
    setpgid(pid, pid);
    child_pid = pid;
    signal(SIGALRM, on_alarm);
    alarm(60);
    for (;;) {
        if (waitpid(pid, &wait_status, 0) < 0) {
            if (errno == EINTR) {
                continue;
            }
            alarm(0);
            return -1;
        }
        break;
    }
    alarm(0);
    child_pid = -1;
    close(out_fd);
    if (WIFEXITED(wait_status)) {
        *status = WEXITSTATUS(wait_status);
    } else if (WIFSIGNALED(wait_status)) {
        *status = 128 + WTERMSIG(wait_status);
    } else {
        *status = 255;
    }
    if (*status != 0 && *status != 1) {
        char snippet[400];
        ssize_t n;
        lseek(err_fd, 0, SEEK_SET);
        n = read(err_fd, snippet, sizeof snippet - 1);
        if (n > 0) {
            snippet[n] = '\0';
            fprintf(stderr, "erden check could not finish\n%s", snippet);
            if (snippet[n - 1] != '\n') {
                fputc('\n', stderr);
            }
        } else {
            fprintf(stderr, "erden check could not finish\n");
        }
    }
    close(err_fd);
    unlink(err_path);
    return 0;
}

int main(int argc, char **argv) {
    const char *event = NULL;
    const char *report = NULL;
    int parse_only = 0;
    int sep = -1;
    int i;
    char *input = NULL;
    size_t input_len = 0;
    JsonFields fields;
    int status = 0;
    if (argc == 2 && strcmp(argv[1], "--self-check") == 0) {
        return self_check();
    }
    for (i = 1; i < argc; i += 1) {
        if (strcmp(argv[i], "--") == 0) {
            sep = i;
            break;
        }
        if (strcmp(argv[i], "--event") == 0 && i + 1 < argc) {
            i += 1;
            event = argv[i];
        } else if (strcmp(argv[i], "--report") == 0 && i + 1 < argc) {
            i += 1;
            report = argv[i];
        } else if (strcmp(argv[i], "--parse-only") == 0) {
            parse_only = 1;
        } else {
            fprintf(stderr, "erden-hook: unknown argument\n");
            return 2;
        }
    }
    if (event == NULL || !known_event(event) || (sep < 0 && !parse_only) || (sep >= 0 && sep + 1 >= argc && !parse_only)) {
        fprintf(stderr, "erden-hook: usage: erden-hook --event <event> [--parse-only] [--report file] -- <command>\n");
        return 2;
    }
    if (read_all(STDIN_FILENO, &input, &input_len) != 0) {
        fprintf(stderr, "erden-hook: could not read stdin\n");
        return 2;
    }
    if (json_fields_parse(input, input_len, &fields) != 0 || strcmp(fields.hook_event_name, event) != 0) {
        fprintf(stderr, "erden-hook: hook JSON is missing or has the wrong hook_event_name\n");
        free(input);
        return 2;
    }
    if (strcmp(event, "Stop") != 0 && fields.tool_name[0] == '\0') {
        fprintf(stderr, "erden-hook: hook JSON is missing tool_name\n");
        free(input);
        return 2;
    }
    free(input);
    if (parse_only) {
        emit_allow(event);
        return 0;
    }
    if (run_child(&argv[sep + 1], report, &status) != 0) {
        fprintf(stderr, "erden-hook: could not run the check\n");
        return 2;
    }
    if (status == 0) {
        emit_allow(event);
        return 0;
    }
    if (status == 1) {
        emit_deny(event);
        return 0;
    }
    return 2;
}

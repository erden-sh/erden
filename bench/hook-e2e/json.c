#include "json.h"

#include <stdio.h>
#include <string.h>

#define MAX_DEPTH 12
#define KEY_LEN 64

struct cur {
    const char *p;
    const char *end;
};

struct walk {
    char keys[MAX_DEPTH][KEY_LEN];
    int depth;
    JsonFields *out;
};

static void skip_ws(struct cur *c) {
    while (c->p < c->end) {
        char ch = *c->p;
        if (ch != ' ' && ch != '\t' && ch != '\n' && ch != '\r') {
            return;
        }
        c->p += 1;
    }
}

static int hex_digit(char ch) {
    if (ch >= '0' && ch <= '9') {
        return ch - '0';
    }
    if (ch >= 'a' && ch <= 'f') {
        return ch - 'a' + 10;
    }
    if (ch >= 'A' && ch <= 'F') {
        return ch - 'A' + 10;
    }
    return -1;
}

static int copy_text(char *dest, size_t dest_len, const char *src, size_t src_len) {
    if (src_len + 1 > dest_len) {
        return -1;
    }
    memcpy(dest, src, src_len);
    dest[src_len] = '\0';
    return 0;
}

static int parse_value(struct cur *c, struct walk *w);

static int take_string(struct cur *c, char *buf, size_t buf_len, int store) {
    char stack[4096];
    char *out = store ? buf : stack;
    size_t cap = store ? buf_len : sizeof stack;
    size_t n = 0;
    if (c->p >= c->end || *c->p != '"') {
        return -1;
    }
    c->p += 1;
    while (c->p < c->end) {
        unsigned char ch = (unsigned char)*c->p;
        c->p += 1;
        if (ch == '"') {
            if (n + 1 > cap) {
                return -1;
            }
            out[n] = '\0';
            return 0;
        }
        if (ch == '\\') {
            if (c->p >= c->end) {
                return -1;
            }
            char esc = *c->p;
            c->p += 1;
            if (esc == '"' || esc == '\\' || esc == '/') {
                ch = (unsigned char)esc;
            } else if (esc == 'b') {
                ch = '\b';
            } else if (esc == 'f') {
                ch = '\f';
            } else if (esc == 'n') {
                ch = '\n';
            } else if (esc == 'r') {
                ch = '\r';
            } else if (esc == 't') {
                ch = '\t';
            } else if (esc == 'u') {
                int value = 0;
                int i;
                for (i = 0; i < 4; i += 1) {
                    int digit;
                    if (c->p >= c->end) {
                        return -1;
                    }
                    digit = hex_digit(*c->p);
                    c->p += 1;
                    if (digit < 0) {
                        return -1;
                    }
                    value = (value << 4) | digit;
                }
                if (value < 0x80) {
                    ch = (unsigned char)value;
                } else if (value < 0x800) {
                    if (n + 2 >= cap) {
                        return -1;
                    }
                    out[n] = (char)(0xc0 | (value >> 6));
                    n += 1;
                    ch = (unsigned char)(0x80 | (value & 0x3f));
                } else {
                    if (n + 3 >= cap) {
                        return -1;
                    }
                    out[n] = (char)(0xe0 | (value >> 12));
                    n += 1;
                    out[n] = (char)(0x80 | ((value >> 6) & 0x3f));
                    n += 1;
                    ch = (unsigned char)(0x80 | (value & 0x3f));
                }
            } else {
                return -1;
            }
        } else if (ch < 0x20) {
            return -1;
        }
        if (n + 1 >= cap) {
            return -1;
        }
        out[n] = (char)ch;
        n += 1;
    }
    return -1;
}

static void consider(struct walk *w, const char *value) {
    const char *key;
    if (w->depth < 1) {
        return;
    }
    key = w->keys[w->depth - 1];
    if (w->depth == 1 && strcmp(key, "hook_event_name") == 0) {
        snprintf(w->out->hook_event_name, sizeof w->out->hook_event_name, "%s", value);
    } else if (w->depth == 1 && strcmp(key, "tool_name") == 0) {
        snprintf(w->out->tool_name, sizeof w->out->tool_name, "%s", value);
    } else if (w->depth == 1 && strcmp(key, "method") == 0) {
        snprintf(w->out->method, sizeof w->out->method, "%s", value);
    } else if (w->depth == 2 && strcmp(key, "name") == 0 && strcmp(w->keys[0], "params") == 0) {
        snprintf(w->out->tool, sizeof w->out->tool, "%s", value);
    } else if (w->depth == 3 && strcmp(key, "project") == 0 && strcmp(w->keys[1], "arguments") == 0 &&
               strcmp(w->keys[0], "params") == 0) {
        snprintf(w->out->project, sizeof w->out->project, "%s", value);
    }
}

static int parse_number(struct cur *c) {
    const char *start = c->p;
    if (c->p < c->end && *c->p == '-') {
        c->p += 1;
    }
    if (c->p >= c->end || *c->p < '0' || *c->p > '9') {
        return -1;
    }
    if (*c->p == '0') {
        c->p += 1;
    } else {
        while (c->p < c->end && *c->p >= '0' && *c->p <= '9') {
            c->p += 1;
        }
    }
    if (c->p < c->end && *c->p == '.') {
        c->p += 1;
        if (c->p >= c->end || *c->p < '0' || *c->p > '9') {
            return -1;
        }
        while (c->p < c->end && *c->p >= '0' && *c->p <= '9') {
            c->p += 1;
        }
    }
    if (c->p < c->end && (*c->p == 'e' || *c->p == 'E')) {
        c->p += 1;
        if (c->p < c->end && (*c->p == '+' || *c->p == '-')) {
            c->p += 1;
        }
        if (c->p >= c->end || *c->p < '0' || *c->p > '9') {
            return -1;
        }
        while (c->p < c->end && *c->p >= '0' && *c->p <= '9') {
            c->p += 1;
        }
    }
    if (c->p == start) {
        return -1;
    }
    return 0;
}

static int parse_literal(struct cur *c, const char *lit) {
    size_t n = strlen(lit);
    if ((size_t)(c->end - c->p) < n || memcmp(c->p, lit, n) != 0) {
        return -1;
    }
    c->p += n;
    return 0;
}

static int parse_array(struct cur *c, struct walk *w) {
    int first = 1;
    c->p += 1;
    if (w->depth + 1 >= MAX_DEPTH) {
        return -1;
    }
    w->depth += 1;
    w->keys[w->depth - 1][0] = '\0';
    for (;;) {
        skip_ws(c);
        if (c->p < c->end && *c->p == ']') {
            c->p += 1;
            w->depth -= 1;
            return 0;
        }
        if (!first) {
            if (c->p >= c->end || *c->p != ',') {
                return -1;
            }
            c->p += 1;
            skip_ws(c);
        }
        first = 0;
        if (parse_value(c, w) != 0) {
            return -1;
        }
    }
}

static int parse_object(struct cur *c, struct walk *w) {
    int first = 1;
    c->p += 1;
    if (w->depth + 1 >= MAX_DEPTH) {
        return -1;
    }
    w->depth += 1;
    for (;;) {
        skip_ws(c);
        if (c->p < c->end && *c->p == '}') {
            c->p += 1;
            w->depth -= 1;
            return 0;
        }
        if (!first) {
            if (c->p >= c->end || *c->p != ',') {
                return -1;
            }
            c->p += 1;
            skip_ws(c);
        }
        first = 0;
        if (take_string(c, w->keys[w->depth - 1], KEY_LEN, 1) != 0) {
            return -1;
        }
        skip_ws(c);
        if (c->p >= c->end || *c->p != ':') {
            return -1;
        }
        c->p += 1;
        if (parse_value(c, w) != 0) {
            return -1;
        }
    }
}

static int parse_value(struct cur *c, struct walk *w) {
    const char *start;
    skip_ws(c);
    if (c->p >= c->end) {
        return -1;
    }
    start = c->p;
    if (*c->p == '"') {
        char buf[4096];
        if (take_string(c, buf, sizeof buf, 1) != 0) {
            return -1;
        }
        consider(w, buf);
        return 0;
    }
    if (*c->p == '{') {
        return parse_object(c, w);
    }
    if (*c->p == '[') {
        return parse_array(c, w);
    }
    if (*c->p == 't') {
        return parse_literal(c, "true");
    }
    if (*c->p == 'f') {
        return parse_literal(c, "false");
    }
    if (*c->p == 'n') {
        return parse_literal(c, "null");
    }
    if (*c->p == '-' || (*c->p >= '0' && *c->p <= '9')) {
        if (parse_number(c) != 0) {
            return -1;
        }
        if (w->depth == 1 && strcmp(w->keys[0], "id") == 0) {
            size_t n = (size_t)(c->p - start);
            if (copy_text(w->out->id_raw, sizeof w->out->id_raw, start, n) != 0) {
                return -1;
            }
            w->out->has_id = 1;
        }
        return 0;
    }
    return -1;
}

int json_fields_parse(const char *text, size_t length, JsonFields *out) {
    struct cur c;
    struct walk w;
    memset(out, 0, sizeof *out);
    memset(&w, 0, sizeof w);
    w.out = out;
    c.p = text;
    c.end = text + length;
    skip_ws(&c);
    if (c.p >= c.end || *c.p != '{') {
        return -1;
    }
    if (parse_value(&c, &w) != 0) {
        return -1;
    }
    skip_ws(&c);
    if (c.p != c.end) {
        return -1;
    }
    return 0;
}

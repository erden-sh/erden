#ifndef ERDEN_HOOK_E2E_JSON_H
#define ERDEN_HOOK_E2E_JSON_H

#include <stddef.h>

/* Fields the hook wrapper and the MCP server read. Unused fields stay empty. */
typedef struct JsonFields {
    char hook_event_name[128];
    char tool_name[128];
    char method[64];
    char tool[64];
    char project[4096];
    char id_raw[128];
    int has_id;
} JsonFields;

/* Parses one JSON value. Returns 0 on success. The input may have trailing whitespace. */
int json_fields_parse(const char *text, size_t length, JsonFields *out);

#endif

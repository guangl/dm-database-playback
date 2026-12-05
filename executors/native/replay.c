#include "replay.h"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int digit(int ch) {
    if (ch >= '0' && ch <= '9') return ch - '0';
    if (ch >= 'A' && ch <= 'F') return ch - 'A' + 10;
    if (ch >= 'a' && ch <= 'f') return ch - 'a' + 10;
    return -1;
}

static int decode(char *field, size_t *length) {
    *length = 0;
    for (char *p = field; *p; p += 2) {
        int high = digit(p[0]), low = digit(p[1]);
        if (high < 0 || low < 0) return 1;
        field[(*length)++] = (char)((high << 4) | low);
    }
    field[*length] = 0;
    return 0;
}

static int dispatch(char *line, replay_execute execute, int (*set_auto)(int)) {
    int mode = 0;
    if (line[0] && line[1] == ':') {
        mode = line[0];
        if ((line[0] == 'A' || line[0] == 'M') && set_auto(line[0] == 'A')) return 1;
        line += 2;
    }
    size_t count = 0, length;
    for (char *p = line; *p; p++) if (*p == '\t') count++;
    if (count > UINT16_MAX) return 1;
    replay_param *params = count ? calloc(count, sizeof(*params)) : NULL;
    if (count && !params) return 1;
    char *next = strchr(line, '\t');
    if (next) *next++ = 0;
    int error = decode(line, &length) || !length || memchr(line, 0, length);
    for (size_t i = 0; !error && i < count; i++) {
        char *field = next;
        next = strchr(field, '\t');
        if (next) *next++ = 0;
        params[i].kind = *field;
        if (*field == 'N' && !field[1]) continue;
        params[i].data = field + 1;
        error = (*field != 'S' && *field != 'B') || decode(params[i].data, &params[i].length);
    }
    if (error) fputs("invalid SQL frame or parameter\n", stderr);
    else error = execute(mode, line, params, count);
    free(params);
    return error;
}

int replay_stream(replay_execute execute, int (*set_auto)(int)) {
    size_t capacity = 4096, length = 0;
    char *line = malloc(capacity);
    int ch, result = 1;
    if (!line) return 1;
    fflush(stdout);
    while ((ch = fgetc(stdin)) != EOF) {
        if (ch == '\n') {
            line[length] = 0;
            if (dispatch(line, execute, set_auto)) goto done;
            if (puts("OK") == EOF || fflush(stdout)) goto done;
            length = 0;
            continue;
        }
        if (ch == 0) goto done;
        if (length == capacity - 1) {
            if (capacity > SIZE_MAX / 2) goto done;
            capacity *= 2;
            char *larger = realloc(line, capacity);
            if (!larger) goto done;
            line = larger;
        }
        line[length++] = (char)ch;
    }
    result = ferror(stdin) || length != 0;
done:
    free(line);
    return result;
}

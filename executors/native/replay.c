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

static int decode_hex(char *field, size_t *length) {
    *length = 0;
    for (char *p = field; *p; p += 2) {
        int high = digit(p[0]), low = digit(p[1]);
        if (high < 0 || low < 0) return 1;
        field[(*length)++] = (char)((high << 4) | low);
    }
    field[*length] = 0;
    return 0;
}

/* Like a split on tabs, preserving empty fields so invalid frames are rejected. */
static char *take_field(char **cursor) {
    char *field = *cursor;
    char *tab = strchr(field, '\t');
    if (tab) *tab++ = '\0';
    *cursor = tab;
    return field;
}

static int decode_frame(char *line, replay_frame *frame) {
    if (line[0] && line[1] == ':') {
        frame->mode = line[0];
        line += 2;
    }
    frame->sql = take_field(&line);
    size_t length;
    if (decode_hex(frame->sql, &length) || !length || memchr(frame->sql, 0, length)) return 1;
    if (!line) return 0;

    /* Both drivers use 16-bit, one-based parameter indices. */
    frame->count = 1;
    for (char *p = line; *p; p++) {
        if (*p == '\t' && ++frame->count > UINT16_MAX) return 1;
    }
    frame->params = calloc(frame->count, sizeof(*frame->params));
    if (!frame->params) return 1;
    for (size_t i = 0; i < frame->count; i++) {
        replay_param *param = &frame->params[i];
        char *field = take_field(&line);
        param->kind = *field;
        param->data = field + 1;
        if (*field == 'N' && !field[1]) continue;
        if (*field != 'S' && *field != 'B') return 1;
        if (decode_hex(param->data, &param->length)) return 1;
    }
    return 0;
}

static int dispatch(char *line, replay_session *session) {
    replay_frame frame = {0};
    int error = decode_frame(line, &frame);
    if (error) {
        fputs("invalid SQL frame or parameter\n", stderr);
    } else if (frame.mode == 'A' || frame.mode == 'M') {
        /* Enabling auto-commit may commit prior work. Decode the whole frame first. */
        error = replay_set_auto(session, frame.mode == 'A');
    }
    if (!error) error = replay_execute(session, &frame);
    free(frame.params);
    return error;
}

int replay_stream(replay_session *session) {
    size_t capacity = 4096, length = 0;
    char *line = malloc(capacity);
    int ch, result = 1;
    if (!line) return 1;
    fflush(stdout);
    while ((ch = fgetc(stdin)) != EOF) {
        if (ch == '\n') {
            line[length] = 0;
            if (dispatch(line, session)) goto done;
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

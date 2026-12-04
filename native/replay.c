#include "replay.h"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static int digit(int ch) {
    if (ch >= '0' && ch <= '9') return ch - '0';
    if (ch >= 'A' && ch <= 'F') return ch - 'A' + 10;
    if (ch >= 'a' && ch <= 'f') return ch - 'a' + 10;
    return -1;
}

int replay_stream(int (*execute)(const char *sql)) {
    size_t capacity = 4096, length = 0;
    char *sql = malloc(capacity);
    int ch, result = 1;
    if (!sql) return 1;
    fflush(stdout);
    while ((ch = fgetc(stdin)) != EOF) {
        if (ch == '\n') {
            sql[length] = 0;
            if (!length || execute(sql)) goto done;
            if (puts("OK") == EOF || fflush(stdout)) goto done;
            length = 0;
            continue;
        }
        int high = digit(ch), low = digit(fgetc(stdin));
        if (high < 0 || low < 0 || (high == 0 && low == 0)) {
            fputs("invalid SQL frame or embedded NUL\n", stderr);
            goto done;
        }
        if (length == capacity - 1) {
            if (capacity > SIZE_MAX / 2) goto done;
            capacity *= 2;
            char *larger = realloc(sql, capacity);
            if (!larger) goto done;
            sql = larger;
        }
        sql[length++] = (char)((high << 4) | low);
    }
    result = ferror(stdin) || length != 0;
done:
    free(sql);
    return result;
}

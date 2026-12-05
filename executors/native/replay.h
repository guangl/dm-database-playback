#ifndef PLAYBACK_REPLAY_H
#define PLAYBACK_REPLAY_H
#include <stddef.h>
typedef struct {
    char kind;
    char *data;
    size_t length;
} replay_param;

typedef int (*replay_execute)(int mode, const char *sql, const replay_param *params, size_t count);
int replay_stream(replay_execute execute, int (*set_auto)(int));
#endif

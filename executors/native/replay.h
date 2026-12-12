#ifndef PLAYBACK_REPLAY_H
#define PLAYBACK_REPLAY_H

#include <stddef.h>

typedef struct {
    char kind;
    char *data;
    size_t length;
} replay_param;

/* SQL and parameter data borrow the input buffer until replay_execute returns. */
typedef struct {
    char mode;
    char *sql;
    replay_param *params;
    size_t count;
} replay_frame;

/* Each native driver supplies its own connection state and these two operations. */
typedef struct replay_session replay_session;
int replay_set_auto(replay_session *session, int on);
int replay_execute(replay_session *session, const replay_frame *frame);

int replay_stream(replay_session *session);
#endif

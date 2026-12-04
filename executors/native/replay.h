#ifndef PLAYBACK_REPLAY_H
#define PLAYBACK_REPLAY_H
/* Executors return zero after the driver finishes one statement. */
int replay_stream(int (*execute)(const char *sql));
#endif

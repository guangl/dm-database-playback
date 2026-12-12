#include "../native/replay.h"
#include <stdio.h>
#include <stdlib.h>
#include "DPIext.h"

#ifdef _WIN32
#include <windows.h>
static HMODULE library;
#define resolve(name) GetProcAddress(library, name)
#else
#include <dlfcn.h>
static void *library;
#define resolve(name) dlsym(library, name)
#endif

/* Derive every entry point's calling convention and types from the user's SDK. */
#define REQUIRED(X) X(alloc_env) X(alloc_con) X(set_con_attr) X(login) X(alloc_stmt) X(exec_direct) \
                    X(prepare) X(bind_param) X(exec) X(free_stmt) X(logout) X(free_con) X(free_env) X(get_diag_rec)
#define DECLARE(name) static __typeof__(&dpi_##name) fn_##name;
REQUIRED(DECLARE)
DECLARE(get_con_attr)

struct replay_session {
    dhcon connection;
};

static int load_library(const char *path) {
#ifdef _WIN32
    library = LoadLibraryW(_wgetenv(L"PLAYBACK_DRIVER"));
    if (!library) { fprintf(stderr, "LoadLibrary failed: %lu\n", GetLastError()); return 1; }
#else
    library = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!library) { fprintf(stderr, "%s\n", dlerror()); return 1; }
#endif
#define LOAD(name) fn_##name = (__typeof__(fn_##name))resolve("dpi_" #name); \
    if (!fn_##name) { fprintf(stderr, "missing dpi_%s in %s\n", #name, path); return 1; }
    REQUIRED(LOAD)
    fn_get_con_attr = (__typeof__(fn_get_con_attr))resolve("dpi_get_con_attr");
    return 0;
}

static int failed(DPIRETURN rc, sdint2 type, dhandle handle, const char *operation) {
    if (DSQL_SUCCEEDED(rc)) return 0;
    sdint4 code = 0;
    sdint2 len = 0;
    sdbyte message[1024] = {0};
    if (handle) fn_get_diag_rec(type, handle, 1, &code, message, sizeof(message)-1, &len);
    fprintf(stderr, "%s returned %d (DM %d): %s\n", operation, rc, code, (char *)message);
    return 1;
}

int replay_set_auto(replay_session *session, int on) {
    DPIRETURN rc = fn_set_con_attr(session->connection, DSQL_ATTR_AUTOCOMMIT,
        on ? (dpointer)DSQL_AUTOCOMMIT_ON : (dpointer)DSQL_AUTOCOMMIT_OFF, 0);
    return failed(rc, DSQL_HANDLE_DBC, session->connection, "dpi_set_con_attr");
}

static int prepare(dhstmt stmt, const replay_frame *frame, slength *lengths) {
    DPIRETURN rc = fn_prepare(stmt, (sdbyte *)frame->sql);
    if (failed(rc, DSQL_HANDLE_STMT, stmt, "dpi_prepare")) return 1;
    for (size_t i = 0; i < frame->count; i++) {
        const replay_param *p = &frame->params[i];
        int binary = p->kind == 'B';
        lengths[i] = p->kind == 'N' ? DSQL_NULL_DATA : (slength)p->length;
        rc = fn_bind_param(stmt, (udint2)(i + 1), DSQL_PARAM_INPUT,
            binary ? DSQL_C_BINARY : DSQL_C_NCHAR, binary ? DSQL_VARBINARY : DSQL_VARCHAR,
            p->length ? p->length : 1, 0, p->data, p->length, &lengths[i]);
        if (failed(rc, DSQL_HANDLE_STMT, stmt, "dpi_bind_param")) return 1;
    }
    return 0;
}

static int run_statement(dhstmt stmt, const replay_frame *frame, slength *lengths) {
    if (frame->count && (!lengths || prepare(stmt, frame, lengths))) return 1;
    DPIRETURN rc = frame->count ? fn_exec(stmt) : fn_exec_direct(stmt, (sdbyte *)frame->sql);
    return rc != DSQL_NO_DATA && failed(rc, DSQL_HANDLE_STMT, stmt,
                                        frame->count ? "dpi_exec" : "dpi_exec_direct");
}

int replay_execute(replay_session *session, const replay_frame *frame) {
    dhstmt stmt;
    if (failed(fn_alloc_stmt(session->connection, &stmt),
               DSQL_HANDLE_DBC, session->connection, "dpi_alloc_stmt")) return 1;
    /* Bound indicator pointers stay valid until the statement is released. */
    slength *lengths = frame->count ? calloc(frame->count, sizeof(*lengths)) : NULL;
    int error = run_statement(stmt, frame, lengths);
    DPIRETURN rc = fn_free_stmt(stmt);
    free(lengths);
    return error || !DSQL_SUCCEEDED(rc);
}

static int run_connected(replay_session *session, const char *path) {
    char version[128] = "";
#ifdef DSQL_ATTR_CLIENT_VERSION
    if (fn_get_con_attr) {
        sdint4 length = 0;
        DPIRETURN rc = fn_get_con_attr(session->connection, DSQL_ATTR_CLIENT_VERSION,
                                       version, sizeof(version) - 1, &length);
        if (!DSQL_SUCCEEDED(rc)) version[0] = 0;
    }
#endif
    printf("READY %s %s\n", path, version);
    int result = replay_stream(session);
    if (failed(fn_logout(session->connection), DSQL_HANDLE_DBC, session->connection, "dpi_logout"))
        result = 1;
    return result;
}

static int run(const char *path, sdbyte *server, sdbyte *user, sdbyte *password) {
    dhenv env = NULL;
    replay_session session = {0};
    int result = 1;
    DPIRETURN rc;
    if (failed(fn_alloc_env(&env), DSQL_HANDLE_ENV, NULL, "dpi_alloc_env")) return 1;
    if (failed(fn_alloc_con(env, &session.connection), DSQL_HANDLE_ENV, env, "dpi_alloc_con")) goto free_env;
    /* SQL and character parameters in the replay protocol are always UTF-8. */
    if (failed(fn_set_con_attr(session.connection, DSQL_ATTR_LOCAL_CODE, (dpointer)PG_UTF8, 0),
               DSQL_HANDLE_DBC, session.connection, "dpi_set_con_attr LOCAL_CODE")) goto free_con;
    if (failed(fn_login(session.connection, server, user, password),
               DSQL_HANDLE_DBC, session.connection, "dpi_login")) goto free_con;
    result = run_connected(&session, path);
free_con:
    rc = fn_free_con(session.connection);
    if (!DSQL_SUCCEEDED(rc)) result = 1;
free_env:
    rc = fn_free_env(env);
    if (!DSQL_SUCCEEDED(rc)) result = 1;
    return result;
}

int main(void) {
    const char *path = getenv("PLAYBACK_DRIVER");
    sdbyte *server = (sdbyte *)getenv("PLAYBACK_CONNECTION");
    sdbyte *user = (sdbyte *)getenv("PLAYBACK_USER");
    sdbyte *password = (sdbyte *)getenv("PLAYBACK_PASSWORD");
    if (!path || !server || !user || !password) return 1;
    int result = load_library(path) || run(path, server, user, password);
#ifdef _WIN32
    if (library) FreeLibrary(library);
#else
    if (library) dlclose(library);
#endif
    return result;
}

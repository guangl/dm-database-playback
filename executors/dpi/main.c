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
static dhcon connection;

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

static int set_auto(int on) {
    return failed(fn_set_con_attr(connection, DSQL_ATTR_AUTOCOMMIT,
        on ? (dpointer)DSQL_AUTOCOMMIT_ON : (dpointer)DSQL_AUTOCOMMIT_OFF, 0),
        DSQL_HANDLE_DBC, connection, "dpi_set_con_attr");
}

static int execute(int mode, const char *sql, const replay_param *params, size_t count) {
    (void)mode;
    dhstmt stmt;
    if (failed(fn_alloc_stmt(connection, &stmt), DSQL_HANDLE_DBC, connection, "dpi_alloc_stmt")) return 1;
    slength *lengths = count ? calloc(count, sizeof(*lengths)) : NULL;
    DPIRETURN rc = 0;
    int error = 0;
    if (count) {
        error = !lengths || failed(fn_prepare(stmt, (sdbyte *)sql), DSQL_HANDLE_STMT, stmt, "dpi_prepare");
        for (size_t i = 0; !error && i < count; i++) {
            const replay_param *p = &params[i];
            int binary = p->kind == 'B';
            lengths[i] = p->kind == 'N' ? DSQL_NULL_DATA : (slength)p->length;
            error = failed(fn_bind_param(stmt, (udint2)(i+1), DSQL_PARAM_INPUT,
                binary ? DSQL_C_BINARY : DSQL_C_NCHAR, binary ? DSQL_VARBINARY : DSQL_VARCHAR,
                p->length ? p->length : 1, 0, p->data ? p->data : "", p->length, &lengths[i]),
                DSQL_HANDLE_STMT, stmt, "dpi_bind_param");
        }
        if (!error) rc = fn_exec(stmt);
    } else rc = fn_exec_direct(stmt, (sdbyte *)sql);
    if (!error && rc != DSQL_NO_DATA) error = failed(rc, DSQL_HANDLE_STMT, stmt, count ? "dpi_exec" : "dpi_exec_direct");
    if (!DSQL_SUCCEEDED(fn_free_stmt(stmt))) error = 1;
    free(lengths);
    return error;
}

int main(void) {
    const char *path = getenv("PLAYBACK_DRIVER");
    sdbyte *server = (sdbyte *)getenv("PLAYBACK_CONNECTION");
    sdbyte *user = (sdbyte *)getenv("PLAYBACK_USER");
    sdbyte *password = (sdbyte *)getenv("PLAYBACK_PASSWORD");
    if (!path || !server || !user || !password || load_library(path)) return 1;
    dhenv env = NULL;
    int result = 1;
    if (failed(fn_alloc_env(&env), DSQL_HANDLE_ENV, NULL, "dpi_alloc_env")) return 1;
    if (failed(fn_alloc_con(env, &connection), DSQL_HANDLE_ENV, env, "dpi_alloc_con")) goto free_env;
    /* SQL and character parameters in the replay protocol are always UTF-8. */
    if (failed(fn_set_con_attr(connection, DSQL_ATTR_LOCAL_CODE, (dpointer)PG_UTF8, 0),
               DSQL_HANDLE_DBC, connection, "dpi_set_con_attr LOCAL_CODE")) goto free_con;
    if (failed(fn_login(connection, server, user, password), DSQL_HANDLE_DBC, connection, "dpi_login")) goto free_con;
    char version[128] = "";
#ifdef DSQL_ATTR_CLIENT_VERSION
    sdint4 length = 0;
    if (fn_get_con_attr && !DSQL_SUCCEEDED(fn_get_con_attr(connection, DSQL_ATTR_CLIENT_VERSION, version, sizeof(version)-1, &length)))
        version[0] = 0;
#endif
    printf("READY %s %s\n", path, version);
    result = replay_stream(execute, set_auto);
    if (failed(fn_logout(connection), DSQL_HANDLE_DBC, connection, "dpi_logout")) result = 1;
free_con:
    if (!DSQL_SUCCEEDED(fn_free_con(connection))) result = 1;
free_env:
    if (!DSQL_SUCCEEDED(fn_free_env(env))) result = 1;
#ifdef _WIN32
    FreeLibrary(library);
#else
    dlclose(library);
#endif
    return result;
}

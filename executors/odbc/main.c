#include "../native/replay.h"
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#endif
#include <sql.h>
#include <sqlext.h>

struct replay_session {
    SQLHDBC connection;
    int auto_commit;  /* -1 until the first explicit A: or M: frame. */
};

static int failed(SQLRETURN rc, SQLSMALLINT type, SQLHANDLE handle, const char *operation) {
    if (SQL_SUCCEEDED(rc)) return 0;
    SQLCHAR state[6], text[SQL_MAX_MESSAGE_LENGTH];
    SQLINTEGER code;
    fprintf(stderr, "%s returned %d\n", operation, (int)rc);
    for (SQLSMALLINT n = 1; SQL_SUCCEEDED(SQLGetDiagRecA(type, handle, n, state, &code, text, sizeof(text), NULL)); ++n)
        fprintf(stderr, "%s (%ld): %s\n", state, (long)code, text);
    return 1;
}

int replay_set_auto(replay_session *session, int on) {
    if (session->auto_commit == on) return 0;
    SQLRETURN rc = SQLSetConnectAttr(session->connection, SQL_ATTR_AUTOCOMMIT,
        on ? (SQLPOINTER)SQL_AUTOCOMMIT_ON : (SQLPOINTER)SQL_AUTOCOMMIT_OFF, 0);
    if (failed(rc, SQL_HANDLE_DBC, session->connection, "SQLSetConnectAttr AUTOCOMMIT")) return 1;
    session->auto_commit = on;
    return 0;
}

static int end_transaction(SQLHDBC connection, SQLSMALLINT action, const char *operation) {
    return failed(SQLEndTran(SQL_HANDLE_DBC, connection, action),
                  SQL_HANDLE_DBC, connection, operation);
}

static int prepare(SQLHSTMT stmt, const replay_frame *frame, SQLLEN *lengths) {
    SQLRETURN rc = SQLPrepareA(stmt, (SQLCHAR *)frame->sql, SQL_NTS);
    if (failed(rc, SQL_HANDLE_STMT, stmt, "SQLPrepare")) return 1;
    for (size_t i = 0; i < frame->count; i++) {
        const replay_param *p = &frame->params[i];
        int binary = p->kind == 'B';
        lengths[i] = p->kind == 'N' ? SQL_NULL_DATA : (SQLLEN)p->length;
        rc = SQLBindParameter(stmt, (SQLUSMALLINT)(i + 1), SQL_PARAM_INPUT,
            binary ? SQL_C_BINARY : SQL_C_CHAR, binary ? SQL_VARBINARY : SQL_VARCHAR,
            p->length ? p->length : 1, 0, p->data, p->length, &lengths[i]);
        if (failed(rc, SQL_HANDLE_STMT, stmt, "SQLBindParameter")) return 1;
    }
    return 0;
}

static int run_statement(SQLHSTMT stmt, const replay_frame *frame, SQLLEN *lengths) {
    if (frame->count && (!lengths || prepare(stmt, frame, lengths))) return 1;
    SQLRETURN rc = frame->count ? SQLExecute(stmt) : SQLExecDirectA(stmt, (SQLCHAR *)frame->sql, SQL_NTS);
    if (rc == SQL_NO_DATA) return 0;
    if (failed(rc, SQL_HANDLE_STMT, stmt, frame->count ? "SQLExecute" : "SQLExecDirect")) return 1;
    while (SQL_SUCCEEDED(rc = SQLMoreResults(stmt))) {}
    return rc != SQL_NO_DATA && failed(rc, SQL_HANDLE_STMT, stmt, "SQLMoreResults");
}

int replay_execute(replay_session *session, const replay_frame *frame) {
    SQLHDBC connection = session->connection;
    if (session->auto_commit == 0 && (frame->mode == 'C' || frame->mode == 'R'))
        return end_transaction(connection, frame->mode == 'C' ? SQL_COMMIT : SQL_ROLLBACK, "SQLEndTran");

    SQLHSTMT stmt;
    if (failed(SQLAllocHandle(SQL_HANDLE_STMT, connection, &stmt),
               SQL_HANDLE_DBC, connection, "SQLAllocHandle")) return 1;
    /* Bound indicator pointers stay valid until the statement is released. */
    SQLLEN *lengths = frame->count ? calloc(frame->count, sizeof(*lengths)) : NULL;
    int error = run_statement(stmt, frame, lengths);
    SQLFreeHandle(SQL_HANDLE_STMT, stmt);
    free(lengths);
    return error;
}

static int run_connected(replay_session *session) {
    SQLHDBC connection = session->connection;
    SQLCHAR name[512] = "unknown", version[128] = "";
    SQLGetInfoA(connection, SQL_DRIVER_NAME, name, sizeof(name), NULL);
    SQLGetInfoA(connection, SQL_DRIVER_VER, version, sizeof(version), NULL);
    const char *source = getenv("PLAYBACK_DRIVER");
    if (!source) source = getenv("PLAYBACK_DSN");
    printf("READY %s %s %s\n", name, version, source ? source : "");

    int result = replay_stream(session);
    if (session->auto_commit == 0 && end_transaction(connection, SQL_ROLLBACK, "SQLEndTran at close"))
        result = 1;
    if (failed(SQLDisconnect(connection), SQL_HANDLE_DBC, connection, "SQLDisconnect")) result = 1;
    return result;
}

int main(void) {
    SQLHENV env;
    replay_session session = {SQL_NULL_HDBC, -1};
    int result = 1;
    const char *target = getenv("PLAYBACK_CONNECTION");
    if (!target || !SQL_SUCCEEDED(SQLAllocHandle(SQL_HANDLE_ENV, SQL_NULL_HANDLE, &env))) return 1;
    if (failed(SQLSetEnvAttr(env, SQL_ATTR_ODBC_VERSION, (SQLPOINTER)SQL_OV_ODBC3, 0),
               SQL_HANDLE_ENV, env, "SQLSetEnvAttr")) goto done;
    if (failed(SQLAllocHandle(SQL_HANDLE_DBC, env, &session.connection),
               SQL_HANDLE_ENV, env, "SQLAllocHandle")) goto done;
    if (failed(SQLDriverConnectA(session.connection, NULL, (SQLCHAR *)target, SQL_NTS,
                                 NULL, 0, NULL, SQL_DRIVER_NOPROMPT),
               SQL_HANDLE_DBC, session.connection, "SQLDriverConnect")) goto done;
    result = run_connected(&session);
done:
    if (session.connection != SQL_NULL_HDBC) SQLFreeHandle(SQL_HANDLE_DBC, session.connection);
    SQLFreeHandle(SQL_HANDLE_ENV, env);
    return result;
}

#include "../native/replay.h"
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#endif
#include <sql.h>
#include <sqlext.h>

static SQLHDBC connection = SQL_NULL_HDBC;

static int failed(SQLRETURN rc, SQLSMALLINT type, SQLHANDLE handle, const char *operation) {
    if (SQL_SUCCEEDED(rc)) return 0;
    SQLCHAR state[6], text[SQL_MAX_MESSAGE_LENGTH];
    SQLINTEGER code;
    fprintf(stderr, "%s returned %d\n", operation, (int)rc);
    for (SQLSMALLINT n = 1; SQL_SUCCEEDED(SQLGetDiagRecA(type, handle, n, state, &code, text, sizeof(text), NULL)); ++n)
        fprintf(stderr, "%s (%ld): %s\n", state, (long)code, text);
    return 1;
}

static int auto_commit = -1;

static int set_auto(int on) {
    if (auto_commit == on) return 0;
    if (failed(SQLSetConnectAttr(connection, SQL_ATTR_AUTOCOMMIT,
        on ? (SQLPOINTER)SQL_AUTOCOMMIT_ON : (SQLPOINTER)SQL_AUTOCOMMIT_OFF, 0),
        SQL_HANDLE_DBC, connection, "SQLSetConnectAttr AUTOCOMMIT")) return 1;
    auto_commit = on;
    return 0;
}

static int execute(int mode, const char *sql, const replay_param *params, size_t count) {
    if (auto_commit == 0 && (mode == 'C' || mode == 'R'))
        return failed(SQLEndTran(SQL_HANDLE_DBC, connection, mode == 'C' ? SQL_COMMIT : SQL_ROLLBACK),
                      SQL_HANDLE_DBC, connection, "SQLEndTran");
    SQLHSTMT stmt;
    if (failed(SQLAllocHandle(SQL_HANDLE_STMT, connection, &stmt), SQL_HANDLE_DBC, connection, "SQLAllocHandle")) return 1;
    SQLLEN *lengths = count ? calloc(count, sizeof(*lengths)) : NULL;
    SQLRETURN rc = SQL_ERROR;
    int error = 0;
    if (count) {
        error = !lengths || failed(SQLPrepareA(stmt, (SQLCHAR *)sql, SQL_NTS), SQL_HANDLE_STMT, stmt, "SQLPrepare");
        for (size_t i = 0; !error && i < count; i++) {
            const replay_param *p = &params[i];
            int binary = p->kind == 'B';
            lengths[i] = p->kind == 'N' ? SQL_NULL_DATA : (SQLLEN)p->length;
            error = failed(SQLBindParameter(stmt, (SQLUSMALLINT)(i+1), SQL_PARAM_INPUT,
                binary ? SQL_C_BINARY : SQL_C_CHAR, binary ? SQL_VARBINARY : SQL_VARCHAR,
                p->length ? p->length : 1, 0, p->data ? p->data : "", p->length, &lengths[i]),
                SQL_HANDLE_STMT, stmt, "SQLBindParameter");
        }
        if (!error) rc = SQLExecute(stmt);
    } else rc = SQLExecDirectA(stmt, (SQLCHAR *)sql, SQL_NTS);
    if (!error && rc != SQL_NO_DATA) error = failed(rc, SQL_HANDLE_STMT, stmt, count ? "SQLExecute" : "SQLExecDirect");
    if (!error && rc != SQL_NO_DATA) {
        while (SQL_SUCCEEDED(rc = SQLMoreResults(stmt))) {}
        error = rc != SQL_NO_DATA && failed(rc, SQL_HANDLE_STMT, stmt, "SQLMoreResults");
    }
    SQLFreeHandle(SQL_HANDLE_STMT, stmt);
    free(lengths);
    return error;
}

int main(void) {
    SQLHENV env;
    int result = 1;
    const char *target = getenv("PLAYBACK_CONNECTION");
    if (!target || !SQL_SUCCEEDED(SQLAllocHandle(SQL_HANDLE_ENV, SQL_NULL_HANDLE, &env))) return 1;
    if (failed(SQLSetEnvAttr(env, SQL_ATTR_ODBC_VERSION, (SQLPOINTER)SQL_OV_ODBC3, 0), SQL_HANDLE_ENV, env, "SQLSetEnvAttr")) goto done;
    if (failed(SQLAllocHandle(SQL_HANDLE_DBC, env, &connection), SQL_HANDLE_ENV, env, "SQLAllocHandle")) goto done;
    if (failed(SQLDriverConnectA(connection, NULL, (SQLCHAR *)target, SQL_NTS, NULL, 0, NULL, SQL_DRIVER_NOPROMPT), SQL_HANDLE_DBC, connection, "SQLDriverConnect")) goto done;
    SQLCHAR name[512] = "unknown", version[128] = "";
    SQLGetInfoA(connection, SQL_DRIVER_NAME, name, sizeof(name), NULL);
    SQLGetInfoA(connection, SQL_DRIVER_VER, version, sizeof(version), NULL);
    const char *source = getenv("PLAYBACK_DRIVER");
    if (!source) source = getenv("PLAYBACK_DSN");
    printf("READY %s %s %s\n", name, version, source ? source : "");
    result = replay_stream(execute, set_auto);
    if (auto_commit == 0 && failed(SQLEndTran(SQL_HANDLE_DBC, connection, SQL_ROLLBACK),
                                   SQL_HANDLE_DBC, connection, "SQLEndTran at close")) result = 1;
    if (failed(SQLDisconnect(connection), SQL_HANDLE_DBC, connection, "SQLDisconnect")) result = 1;
done:
    if (connection != SQL_NULL_HDBC) SQLFreeHandle(SQL_HANDLE_DBC, connection);
    SQLFreeHandle(SQL_HANDLE_ENV, env);
    return result;
}

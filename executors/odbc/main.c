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

static int execute(const char *sql) {
    SQLHSTMT stmt;
    if (failed(SQLAllocHandle(SQL_HANDLE_STMT, connection, &stmt), SQL_HANDLE_DBC, connection, "SQLAllocHandle")) return 1;
    SQLRETURN rc = SQLExecDirectA(stmt, (SQLCHAR *)sql, SQL_NTS);
    int error = rc != SQL_NO_DATA && failed(rc, SQL_HANDLE_STMT, stmt, "SQLExecDirect");
    if (!error && rc != SQL_NO_DATA) {
        while (SQL_SUCCEEDED(rc = SQLMoreResults(stmt))) {}
        error = rc != SQL_NO_DATA && failed(rc, SQL_HANDLE_STMT, stmt, "SQLMoreResults");
    }
    SQLFreeHandle(SQL_HANDLE_STMT, stmt);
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
    result = replay_stream(execute);
    if (failed(SQLDisconnect(connection), SQL_HANDLE_DBC, connection, "SQLDisconnect")) result = 1;
done:
    if (connection != SQL_NULL_HDBC) SQLFreeHandle(SQL_HANDLE_DBC, connection);
    SQLFreeHandle(SQL_HANDLE_ENV, env);
    return result;
}

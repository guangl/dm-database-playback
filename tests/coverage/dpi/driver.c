#include "DPIext.h"
#include <sqlite3.h>
#include <stdio.h>
#include <stdlib.h>
DPIRETURN dpi_alloc_env(dhenv *env) {
  *env = (void *)1;
  return 0;
}
DPIRETURN dpi_alloc_con(dhenv env, dhcon *conn) {
  return sqlite3_open(":memory:", (sqlite3 **)conn);
}
static int utf8_client;
DPIRETURN dpi_login(dhcon con, sdbyte *s, sdbyte *u, sdbyte *p) { return utf8_client ? 0 : -1; }
typedef struct {
  sqlite3 *db;
  sqlite3_stmt *prepared;
} fixture_stmt;
DPIRETURN dpi_alloc_stmt(dhcon con, dhstmt *stmt) {
  fixture_stmt *s = calloc(1, sizeof(*s));
  if (!s) return -1;
  s->db = con;
  *stmt = s;
  return 0;
}
DPIRETURN dpi_exec_direct(dhstmt stmt, sdbyte *sql) {
  return sqlite3_exec(((fixture_stmt *)stmt)->db, (char *)sql, 0, 0, 0) == SQLITE_OK ? 0 : -1;
}
DPIRETURN dpi_prepare(dhstmt stmt, sdbyte *sql) {
  fixture_stmt *s = stmt;
  return sqlite3_prepare_v2(s->db, (char *)sql, -1, &s->prepared, NULL) == SQLITE_OK ? 0 : -1;
}
DPIRETURN dpi_bind_param(dhstmt stmt, udint2 index, sdint2 dir, sdint2 ctype, sdint2 dtype,
                         ulength precision, sdint2 scale, dpointer data, slength size, slength *len) {
  sqlite3_stmt *s = ((fixture_stmt *)stmt)->prepared;
  int rc;
  if (*len == DSQL_NULL_DATA) rc = sqlite3_bind_null(s, index);
  else if (ctype == DSQL_C_BINARY) rc = sqlite3_bind_blob(s, index, data, *len, SQLITE_STATIC);
  else rc = sqlite3_bind_text(s, index, data, *len, SQLITE_STATIC);
  return rc == SQLITE_OK ? 0 : -1;
}
DPIRETURN dpi_exec(dhstmt stmt) {
  int rc = sqlite3_step(((fixture_stmt *)stmt)->prepared);
  return rc == SQLITE_DONE || rc == SQLITE_ROW ? 0 : -1;
}
DPIRETURN dpi_free_stmt(dhstmt stmt) {
  sqlite3_finalize(((fixture_stmt *)stmt)->prepared);
  free(stmt);
  return 0;
}
DPIRETURN dpi_logout(dhcon conn) { return 0; }
DPIRETURN dpi_free_con(dhcon conn) { return sqlite3_close(conn); }
DPIRETURN dpi_free_env(dhenv env) { return 0; }
DPIRETURN dpi_get_diag_rec(sdint2 t, dhandle h, sdint2 r, sdint4 *c, sdbyte *m,
                           sdint2 b, sdint2 *l) {
  return 100;
}
DPIRETURN dpi_get_con_attr(dhcon h, sdint4 a, dpointer v, sdint4 b, sdint4 *l) {
  *l = snprintf(v, b, "fixture SQLite %s", sqlite3_libversion());
  return 0;
}

DPIRETURN dpi_set_con_attr(dhcon h, sdint4 a, dpointer v, sdint4 len) {
  if (a == DSQL_ATTR_LOCAL_CODE) {
    utf8_client = v == (dpointer)PG_UTF8;
    return utf8_client ? 0 : -1;
  }
  if (a != DSQL_ATTR_AUTOCOMMIT) return -1;
  if ((v != NULL) == sqlite3_get_autocommit(h)) return 0;
  return sqlite3_exec(h, v ? "COMMIT" : "BEGIN", 0, 0, 0);
}

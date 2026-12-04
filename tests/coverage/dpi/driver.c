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
DPIRETURN dpi_login(dhcon con, sdbyte *s, sdbyte *u, sdbyte *p) { return 0; }
DPIRETURN dpi_alloc_stmt(dhcon con, dhstmt *stmt) {
  *stmt = con;
  return 0;
}
DPIRETURN dpi_exec_direct(dhstmt stmt, sdbyte *sql) {
  return sqlite3_exec(stmt, (char *)sql, 0, 0, 0) == SQLITE_OK ? 0 : -1;
}
DPIRETURN dpi_free_stmt(dhstmt stmt) { return 0; }
DPIRETURN dpi_logout(dhcon conn) { return 0; }
DPIRETURN dpi_free_con(dhcon conn) { return sqlite3_close(conn); }
DPIRETURN dpi_free_env(dhenv env) { return 0; }
DPIRETURN dpi_get_diag_rec(sdint2 t, dhandle h, sdint2 r, sdint4 *c, sdbyte *m,
                           sdint2 b, sdint2 *l) {
  return 100;
}
DPIRETURN dpi_get_con_attr(dhcon h, sdint4 a, dpointer v, sdint4 b, sdint4 *l) {
  *l = snprintf(v, b, "fixture");
  return 0;
}

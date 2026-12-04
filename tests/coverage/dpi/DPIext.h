/* Test-only subset of the DPI ABI, for the local SQLite-backed fixture. */
#pragma once
typedef short DPIRETURN, sdint2;
typedef int sdint4;
typedef signed char sdbyte;
typedef void *dhandle, *dhenv, *dhcon, *dhstmt, *dpointer;
#define DSQL_SUCCEEDED(r) ((r) == 0 || (r) == 1)
#define DSQL_NO_DATA 100
#define DSQL_HANDLE_ENV 1
#define DSQL_HANDLE_DBC 2
#define DSQL_HANDLE_STMT 3
#define DSQL_ATTR_CLIENT_VERSION 12407
DPIRETURN dpi_alloc_env(dhenv *);
DPIRETURN dpi_alloc_con(dhenv, dhcon *);
DPIRETURN dpi_login(dhcon, sdbyte *, sdbyte *, sdbyte *);
DPIRETURN dpi_alloc_stmt(dhcon, dhstmt *);
DPIRETURN dpi_exec_direct(dhstmt, sdbyte *);
DPIRETURN dpi_free_stmt(dhstmt);
DPIRETURN dpi_logout(dhcon);
DPIRETURN dpi_free_con(dhcon);
DPIRETURN dpi_free_env(dhenv);
DPIRETURN dpi_get_diag_rec(sdint2, dhandle, sdint2, sdint4 *, sdbyte *, sdint2,
                           sdint2 *);
DPIRETURN dpi_get_con_attr(dhcon, sdint4, dpointer, sdint4, sdint4 *);

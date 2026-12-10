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

#include <stdint.h>
typedef intptr_t slength;
typedef uintptr_t ulength;
typedef unsigned short udint2;
#define DSQL_NULL_DATA (-1)
#define DSQL_PARAM_INPUT 1
#define DSQL_C_NCHAR 1
#define DSQL_C_BINARY (-2)
#define DSQL_VARCHAR 12
#define DSQL_VARBINARY (-3)
DPIRETURN dpi_prepare(dhstmt, sdbyte *);
DPIRETURN dpi_bind_param(dhstmt, udint2, sdint2, sdint2, sdint2, ulength, sdint2, dpointer, slength, slength *);
DPIRETURN dpi_exec(dhstmt);

#define DSQL_ATTR_LOCAL_CODE 12345
#define PG_UTF8 1
#define DSQL_ATTR_AUTOCOMMIT 102
#define DSQL_AUTOCOMMIT_ON 1
#define DSQL_AUTOCOMMIT_OFF 0
DPIRETURN dpi_set_con_attr(dhcon, sdint4, dpointer, sdint4);

import java.sql.*;
import java.util.HexFormat;
import java.util.Properties;

class Verify {
    public static void main(String[] args) throws SQLException {
        String table = args[1];
        if (!table.matches("PB_[A-F0-9]{16}")) throw new IllegalArgumentException("unexpected table name");
        var credentials = new Properties();
        credentials.setProperty("user", System.getenv("DM_REPLAY_USER"));
        credentials.setProperty("password", System.getenv("DM_REPLAY_PASSWORD"));
        try (var db = DriverManager.getConnection(System.getenv("DM_REPLAY_CONNECTION"), credentials);
             var statement = db.createStatement()) {
            switch (args[0]) {
                case "create" -> statement.execute("CREATE TABLE " + table + " (k INT, v VARCHAR(32), b VARBINARY(8), lb BLOB, lc CLOB)");
                case "drop" -> statement.execute("DROP TABLE " + table);
                case "verify" -> {
                    try (var rows = statement.executeQuery("SELECT k,v,b,lb,lc FROM " + table)) {
                        int count = 0, firstAuto = 0, lastAuto = 0, emptyLobs = 0, nullLobs = 0;
                        while (rows.next()) {
                            if (rows.getInt(1) == 5) {
                                Blob blob = rows.getBlob(4);
                                Clob clob = rows.getClob(5);
                                if (blob == null || blob.length() != 0 || clob == null || clob.length() != 0)
                                    throw new AssertionError("expected non-NULL zero-length BLOB and CLOB");
                                emptyLobs++;
                                continue;
                            }
                            if (rows.getInt(1) == 6) {
                                if (rows.getBlob(4) != null || rows.getClob(5) != null)
                                    throw new AssertionError("expected SQL NULL LOBs");
                                nullLobs++;
                                continue;
                            }
                            if (rows.getInt(1) == 0) { firstAuto++; continue; }
                            if (rows.getInt(1) == 4) { lastAuto++; continue; }
                            if (rows.getInt(1) != 2 || rows.getString(2) != null ||
                                !"00ff".equals(HexFormat.of().formatHex(rows.getBytes(3))))
                                throw new AssertionError("unexpected persisted row");
                            count++;
                        }
                        if (firstAuto != 1 || lastAuto != 1 || emptyLobs != 1 || nullLobs != 1 || count != 2) throw new AssertionError("expected two duplicate rows, got " + count);
                    }
                    System.out.println(db.getMetaData().getDriverVersion());
                }
                default -> throw new IllegalArgumentException(args[0]);
            }
        }
    }
}

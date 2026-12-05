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
                case "create" -> statement.execute("CREATE TABLE " + table + " (k INT, v VARCHAR(32), b VARBINARY(8))");
                case "drop" -> statement.execute("DROP TABLE " + table);
                case "verify" -> {
                    try (var rows = statement.executeQuery("SELECT k,v,b FROM " + table)) {
                        int count = 0, firstAuto = 0, lastAuto = 0;
                        while (rows.next()) {
                            if (rows.getInt(1) == 0) { firstAuto++; continue; }
                            if (rows.getInt(1) == 4) { lastAuto++; continue; }
                            if (rows.getInt(1) != 2 || rows.getString(2) != null ||
                                !"00ff".equals(HexFormat.of().formatHex(rows.getBytes(3))))
                                throw new AssertionError("unexpected persisted row");
                            count++;
                        }
                        if (firstAuto != 1 || lastAuto != 1 || count != 2) throw new AssertionError("expected two duplicate rows, got " + count);
                    }
                    System.out.println(db.getMetaData().getDriverVersion());
                }
                default -> throw new IllegalArgumentException(args[0]);
            }
        }
    }
}

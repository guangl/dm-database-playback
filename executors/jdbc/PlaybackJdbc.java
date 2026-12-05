import java.io.*;
import java.sql.*;
import java.nio.charset.StandardCharsets;
import java.util.HexFormat;

class PlaybackJdbc {
    public static void main(String[] args) throws Exception {
        String type = System.getenv("PLAYBACK_PROVIDER_TYPE");
        if (!type.isEmpty()) Class.forName(type);
        var properties = new java.util.Properties();
        if (System.getenv("PLAYBACK_USER") != null) properties.setProperty("user", System.getenv("PLAYBACK_USER"));
        if (System.getenv("PLAYBACK_PASSWORD") != null) properties.setProperty("password", System.getenv("PLAYBACK_PASSWORD"));
        try (Connection db = DriverManager.getConnection(System.getenv("PLAYBACK_CONNECTION"), properties);
             BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.US_ASCII))) {
            String autoCommit = System.getenv("PLAYBACK_AUTO_COMMIT");
            if (autoCommit != null) db.setAutoCommit(Boolean.parseBoolean(autoCommit));
            DatabaseMetaData meta = db.getMetaData();
            System.out.println("READY " + meta.getDriverName() + " " + meta.getDriverVersion() + " " + System.getenv("PLAYBACK_DRIVER"));
            String line;
            while ((line = in.readLine()) != null) {
                if (line.length() > 1 && line.charAt(1) == ':') {
                    char mode = line.charAt(0);
                    if ((mode == 'A' || mode == 'M') && db.getAutoCommit() != (mode == 'A'))
                        db.setAutoCommit(mode == 'A');
                    line = line.substring(2);
                }
                String[] fields = line.split("\\t", -1);
                String sql = new String(HexFormat.of().parseHex(fields[0]), StandardCharsets.UTF_8);
                try {
                    if (fields.length == 1) {
                        try (Statement statement = db.createStatement()) { statement.execute(sql); }
                    } else {
                        try (PreparedStatement statement = db.prepareStatement(sql)) {
                            for (int i = 1; i < fields.length; i++) {
                                String field = fields[i];
                                if (field.equals("N")) statement.setObject(i, null);
                                else {
                                    byte[] value = HexFormat.of().parseHex(field.substring(1));
                                    switch (field.charAt(0)) {
                                        case 'S' -> statement.setString(i, new String(value, StandardCharsets.UTF_8));
                                        case 'B' -> statement.setBytes(i, value);
                                        default -> throw new IOException("invalid parameter frame");
                                    }
                                }
                            }
                            statement.execute();
                        }
                    }
                } catch (SQLException failure) {
                    System.err.printf("JDBC execution failed (SQLState=%s, vendorCode=%d)%n",
                            failure.getSQLState(), failure.getErrorCode());
                    throw failure;
                }
                System.out.println("OK");
            }
        }
    }
}

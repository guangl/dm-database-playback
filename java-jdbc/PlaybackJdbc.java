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
            DatabaseMetaData meta = db.getMetaData();
            System.out.println("READY " + meta.getDriverName() + " " + meta.getDriverVersion() + " " + System.getenv("PLAYBACK_DRIVER"));
            String line;
            while ((line = in.readLine()) != null) {
                String sql = new String(HexFormat.of().parseHex(line), StandardCharsets.UTF_8);
                try (Statement statement = db.createStatement()) {
                    statement.execute(sql);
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

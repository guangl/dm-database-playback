import java.io.*;
import java.nio.charset.StandardCharsets;
import java.sql.*;
import java.util.HexFormat;
import java.util.Properties;

class PlaybackJdbc {
    private static Connection connect() throws SQLException, ClassNotFoundException {
        String type = System.getenv("PLAYBACK_PROVIDER_TYPE");
        if (!type.isEmpty()) Class.forName(type);
        Properties properties = new Properties();
        String user = System.getenv("PLAYBACK_USER");
        String password = System.getenv("PLAYBACK_PASSWORD");
        if (user != null) properties.setProperty("user", user);
        if (password != null) properties.setProperty("password", password);
        return DriverManager.getConnection(System.getenv("PLAYBACK_CONNECTION"), properties);
    }

    private record Request(char mode, String sql, Object[] parameters) {}

    private static Object parameter(String field) throws IOException {
        if (field.equals("N")) return null;
        if (field.isEmpty()) throw new IOException("invalid parameter frame");
        byte[] value = HexFormat.of().parseHex(field.substring(1));
        return switch (field.charAt(0)) {
            case 'S' -> new String(value, StandardCharsets.UTF_8);
            case 'B' -> value;
            default -> throw new IOException("invalid parameter frame");
        };
    }

    private static Request decode(String line) throws IOException {
        char mode = '\0';
        if (line.length() > 1 && line.charAt(1) == ':') {
            mode = line.charAt(0);
            line = line.substring(2);
        }
        String[] fields = line.split("\\t", -1);
        String sql = new String(HexFormat.of().parseHex(fields[0]), StandardCharsets.UTF_8);
        if (sql.isEmpty() || sql.indexOf('\0') >= 0) throw new IOException("invalid SQL frame");
        Object[] parameters = new Object[fields.length - 1];
        for (int i = 1; i < fields.length; i++) parameters[i - 1] = parameter(fields[i]);
        return new Request(mode, sql, parameters);
    }

    private static void execute(Connection db, Request request) throws SQLException {
        Object[] parameters = request.parameters();
        if (parameters.length == 0) {
            try (Statement statement = db.createStatement()) {
                statement.execute(request.sql());
            }
        } else {
            try (PreparedStatement statement = db.prepareStatement(request.sql())) {
                for (int i = 0; i < parameters.length; i++) {
                    Object value = parameters[i];
                    if (value == null) statement.setObject(i + 1, null);
                    else if (value instanceof byte[] bytes) statement.setBytes(i + 1, bytes);
                    else statement.setString(i + 1, (String) value);
                }
                statement.execute();
            }
        }
    }

    private static void replay(Connection db, BufferedReader in) throws SQLException, IOException {
        String line;
        while ((line = in.readLine()) != null) {
            // Enabling auto-commit may commit pending work. Decode the whole frame first.
            Request request = decode(line);
            char mode = request.mode();
            if ((mode == 'A' || mode == 'M') && db.getAutoCommit() != (mode == 'A')) {
                db.setAutoCommit(mode == 'A');
            }
            try {
                execute(db, request);
            } catch (SQLException failure) {
                System.err.printf("JDBC execution failed (SQLState=%s, vendorCode=%d)%n",
                        failure.getSQLState(), failure.getErrorCode());
                throw failure;
            }
            System.out.println("OK");
        }
    }

    public static void main(String[] args) throws Exception {
        try (Connection db = connect();
             BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.US_ASCII))) {
            String autoCommit = System.getenv("PLAYBACK_AUTO_COMMIT");
            if (autoCommit != null) db.setAutoCommit(Boolean.parseBoolean(autoCommit));
            DatabaseMetaData meta = db.getMetaData();
            System.out.println("READY " + meta.getDriverName() + " " + meta.getDriverVersion() + " "
                    + System.getenv("PLAYBACK_DRIVER"));
            replay(db, in);
        }
    }
}

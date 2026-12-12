using System.Data.Common;
using System.Reflection;
using System.Runtime.Loader;
using System.Text;

var path = Environment.GetEnvironmentVariable("PLAYBACK_DRIVER")!;
var assembly = new ProviderContext(path).LoadFromAssemblyPath(path);
var type = assembly.GetType(Environment.GetEnvironmentVariable("PLAYBACK_PROVIDER_TYPE")!, true)!;
using var connection = (DbConnection)Activator.CreateInstance(type)!;
connection.ConnectionString = Environment.GetEnvironmentVariable("PLAYBACK_CONNECTION")!;
connection.Open();
Console.WriteLine($"READY {assembly.GetName().Name} {assembly.GetName().Version} {assembly.Location}");
using var session = new ReplaySession(connection);
while (Console.ReadLine() is string line)
{
    session.Execute(line);
    Console.WriteLine("OK");
}

sealed class ReplaySession(DbConnection connection) : IDisposable
{
    private DbTransaction? transaction;
    private bool manual;

    public void Execute(string line)
    {
        char mode = line.Length > 1 && line[1] == ':' ? line[0] : '\0';
        if (mode != '\0') line = line[2..];

        // Validate the complete frame before a mode change can commit prior work.
        using var command = connection.CreateCommand();
        Bind(command, line);
        if (HandleMode(mode)) return;
        if (manual) transaction ??= connection.BeginTransaction();
        command.Transaction = transaction;
        command.ExecuteNonQuery();
    }

    // Return true when the transaction API consumed the entire request.
    private bool HandleMode(char mode)
    {
        if (mode == 'M') manual = true;
        if (!manual || mode is not ('R' or 'C' or 'A')) return false;

        if (mode == 'R') transaction?.Rollback();
        else transaction?.Commit();
        transaction?.Dispose();
        transaction = null;
        // After COMMIT or ROLLBACK the next unprefixed request is still manual.
        if (mode != 'A') return true;
        manual = false;
        return false;
    }

    private static void Bind(DbCommand command, string line)
    {
        var fields = line.Split('\t');
        command.CommandText = Encoding.UTF8.GetString(Convert.FromHexString(fields[0]));
        if (command.CommandText.Length == 0 || command.CommandText.Contains('\0'))
            throw new InvalidDataException("invalid SQL frame");
        for (int i = 1; i < fields.Length; i++)
        {
            var field = fields[i];
            var parameter = command.CreateParameter();
            parameter.ParameterName = $":p{i}";
            parameter.Value = field switch
            {
                "N" => DBNull.Value,
                ['S', ..] => Encoding.UTF8.GetString(Convert.FromHexString(field[1..])),
                ['B', ..] => Convert.FromHexString(field[1..]),
                _ => throw new InvalidDataException("invalid parameter frame")
            };
            command.Parameters.Add(parameter);
        }
    }

    public void Dispose() => transaction?.Dispose();
}

sealed class ProviderContext(string path) : AssemblyLoadContext
{
    private readonly AssemblyDependencyResolver resolver = new(path);
    protected override Assembly? Load(AssemblyName name)
    {
        var resolved = resolver.ResolveAssemblyToPath(name);
        return resolved == null ? null : LoadFromAssemblyPath(resolved);
    }

    protected override IntPtr LoadUnmanagedDll(string name)
    {
        var resolved = resolver.ResolveUnmanagedDllToPath(name);
        return resolved == null ? IntPtr.Zero : LoadUnmanagedDllFromPath(resolved);
    }
}

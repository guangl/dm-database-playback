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
DbTransaction? transaction = null;
try {
    while (Console.ReadLine() is string line)
    {
        char mode = line.Length > 1 && line[1] == ':' ? line[0] : '\0';
        if (mode != '\0') line = line[2..];
        if (transaction != null && (mode == 'R' || mode == 'C' || mode == 'A')) {
            if (mode == 'R') transaction.Rollback();
            else transaction.Commit();
            transaction.Dispose();
            transaction = null;
            if (mode != 'A') { Console.WriteLine("OK"); continue; }
        }
        if (mode == 'M' || mode == 'A') transaction ??= connection.BeginTransaction();
        using var command = connection.CreateCommand();
        command.Transaction = transaction;
        var fields = line.Split('\t');
        command.CommandText = Encoding.UTF8.GetString(Convert.FromHexString(fields[0]));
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
        command.ExecuteNonQuery();
        if (mode == 'A') {
            transaction!.Commit();
            transaction.Dispose();
            transaction = null;
        }
        Console.WriteLine("OK");
    }

} finally { transaction?.Dispose(); }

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

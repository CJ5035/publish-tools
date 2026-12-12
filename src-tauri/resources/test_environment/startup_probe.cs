using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;

// The .NET host invokes this before Main. Other assemblies launched by Visual Studio
// or MSBuild inherit the hook but are outside the scope of this check.
internal static class StartupHook
{
    public static void Initialize()
    {
        var probeDirectory = Path.GetDirectoryName(typeof(StartupHook).Assembly.Location);
        if (File.Exists(Path.Combine(probeDirectory, "retired")))
            return;

        var configuredTarget = AppContext.GetData("SmomPublish.StartupTarget") as string;
        var target = configuredTarget ?? Environment.GetEnvironmentVariable("SMOM_TEST_STARTUP_TARGET");
        var entry = Assembly.GetEntryAssembly();
        if (entry == null || String.IsNullOrEmpty(target) || !SamePath(entry.Location, target))
        {
            if (configuredTarget != null)
                throw new InvalidOperationException("SMOM runtime configuration was applied to an unexpected entry assembly.");
            return;
        }

        var specPath = configuredTarget == null
            ? Environment.GetEnvironmentVariable("SMOM_TEST_STARTUP_SPEC")
            : AppContext.GetData("SmomPublish.StartupSpec") as string;
        var spec = File.ReadAllLines(specPath);
        if (spec.Length != 8 || !SamePath(spec[1], target))
            throw new InvalidOperationException("SMOM startup evidence specification is invalid.");

        var environment = Environment.GetEnvironmentVariable("ASPNETCORE_ENVIRONMENT");
        var working = Path.GetFullPath(Directory.GetCurrentDirectory());
        var output = Path.GetDirectoryName(target);
        var basePath = AppDomain.CurrentDomain.BaseDirectory;
        var name = environment == "Production" ? "appsettings.json" : "appsettings." + environment + ".json";
        var selected = Path.Combine(basePath, name);
        var workingFile = Path.Combine(working, name);
        bool web = spec[2] == "WebClient";
        bool valid = environment == spec[3] && SamePath(working, spec[4])
            && SamePath(basePath, output) && SamePath(selected, spec[5])
            && HashMatches(selected, spec[6])
            && (!web || HashMatches(workingFile, spec[7]));

        using (var process = Process.GetCurrentProcess())
        using (var file = new FileStream(Path.Combine(Path.GetDirectoryName(specPath), "receipt.txt"),
            FileMode.CreateNew, FileAccess.Write, FileShare.Read))
        using (var writer = new StreamWriter(file, new UTF8Encoding(false)))
        {
            writer.WriteLine(spec[0]);
            writer.WriteLine(valid ? "verified" : "rejected");
            writer.WriteLine(process.Id.ToString(CultureInfo.InvariantCulture));
            writer.WriteLine(process.StartTime.ToFileTimeUtc().ToString(CultureInfo.InvariantCulture));
            writer.WriteLine(valid ? environment : String.Empty);
            writer.WriteLine(valid ? working : String.Empty);
            writer.WriteLine(valid ? selected : String.Empty);
            writer.WriteLine(valid ? spec[6] : String.Empty);
        }
        if (!valid)
            throw new InvalidOperationException("SMOM refused to start the host with an unverified configuration.");
    }

    private static bool SamePath(string a, string b)
    {
        if (String.IsNullOrEmpty(a) || String.IsNullOrEmpty(b))
            return false;
        return String.Equals(Path.GetFullPath(a).TrimEnd('\\', '/'),
            Path.GetFullPath(b).TrimEnd('\\', '/'), StringComparison.OrdinalIgnoreCase);
    }

    private static bool HashMatches(string path, string expected)
    {
        if (!File.Exists(path))
            return false;
        using (var hash = SHA256.Create())
        using (var file = File.OpenRead(path))
            return String.Equals(BitConverter.ToString(hash.ComputeHash(file)).Replace("-", ""),
                expected, StringComparison.OrdinalIgnoreCase);
    }
}

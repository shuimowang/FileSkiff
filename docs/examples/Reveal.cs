// .NET 8+ console application, UTF-8 source
using System;
using System.Diagnostics;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;

if (args.Length == 0 || !System.IO.Path.IsPathFullyQualified(args[0]))
    throw new ArgumentException("Pass an absolute file path");
string id = Guid.NewGuid().ToString("N");
var start = new ProcessStartInfo(args.Length > 1 ? args[1] : "fileskiff.exe") {
    UseShellExecute = false, CreateNoWindow = true,
    RedirectStandardOutput = true, StandardOutputEncoding = Encoding.UTF8,
    RedirectStandardError = true, StandardErrorEncoding = Encoding.UTF8
};
foreach (var arg in new[] {"--select", args[0], "--reuse", "--wait-ready", "--timeout-ms",
                          "5000", "--json", "--no-dialog", "--request-id", id})
    start.ArgumentList.Add(arg);
if (args.Length > 2) {
    start.ArgumentList.Add("--index-root");
    start.ArgumentList.Add(args[2]);
}
using var p = Process.Start(start) ?? throw new Exception("FileSkiff not started");
var stdout = p.StandardOutput.ReadToEndAsync();
var stderr = p.StandardError.ReadToEndAsync();
await Task.WhenAll(stdout, stderr, p.WaitForExitAsync()).WaitAsync(TimeSpan.FromSeconds(10));
using var doc = JsonDocument.Parse(await stdout);
var r = doc.RootElement;
if (r.GetProperty("requestId").GetString() != id)
    throw new Exception("Response ID mismatch");
if (p.ExitCode != 0 || !r.GetProperty("ok").GetBoolean() ||
    r.GetProperty("status").GetString() != "ready") {
    bool safe = p.ExitCode != 0 && !r.GetProperty("ok").GetBoolean() &&
                r.TryGetProperty("safeToRetry", out var flag) && flag.ValueKind == JsonValueKind.True;
    Console.Error.WriteLine($"Navigation failed, safeToRetry={safe}. {r}");
    return 1;
}
Console.OutputEncoding = new UTF8Encoding(false);
Console.WriteLine(r.GetRawText());
return 0;

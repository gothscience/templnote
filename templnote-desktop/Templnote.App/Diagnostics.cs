using System.Diagnostics;

namespace Templnote.App;

public static class Diagnostics
{
    private static readonly string LogPath = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "Templnote", "app-diagnostics.log");

    public static void Info(string message) => Write("INFO", message);

    public static void Error(string message, Exception? exception = null)
    {
        Write("ERROR", message + (exception is null ? string.Empty : "\n" + exception));
    }

    private static void Write(string level, string message)
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(LogPath)!);
            // Keep the log bounded; a verbose session must not grow without limit.
            if (File.Exists(LogPath) && new FileInfo(LogPath).Length > 1024 * 1024)
            {
                var rotated = LogPath + ".old";
                if (File.Exists(rotated)) File.Delete(rotated);
                File.Move(LogPath, rotated);
            }
            File.AppendAllText(LogPath,
                $"[{DateTime.Now:yyyy-MM-dd HH:mm:ss.fff}] [{level}] pid={Environment.ProcessId} {message}\n" +
                (level == "ERROR" ? new StackTrace().ToString() + "\n" : string.Empty));
        }
        catch { /* diagnostics must never crash the app */ }
    }

    public static string ReadLog() => File.Exists(LogPath) ? File.ReadAllText(LogPath) : string.Empty;
    public static void ClearLog() { try { File.Delete(LogPath); } catch { /* ignore */ } }
}

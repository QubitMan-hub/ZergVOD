using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;
using System.Threading;
using System.Windows.Forms;

namespace ZergVOD
{
    /// Looks for a newer release on GitHub (public API, honest User-Agent, nothing about the user is sent)
    /// and installs it on request: download, check its SHA-256, swap the exe, restart.
    /// Release signatures: RSA-3072, PKCS#1 v1.5 over SHA-256 of ZergVOD.exe, base64 in ZergVOD.exe.sig.
    /// The private key lives outside GitHub's release files (a secret used only by the release workflow),
    /// so a checksum from the same release is not enough: an update must be signed by this key.
    static class Signature
    {
        public const string PinnedKey = "<RSAKeyValue><Modulus>rxnoSU1DQgX8Sk+asaGjfsbITc6Zcn6OqRGRmH4xIpcanFTafa/pJ180353LkkpW/r3oxp6R2//6vz/De6Vd32IDlu/V7n1iYBFMCZU7D9Xy1UROfQh+eWfjdgzrWDWgTCER1e3AzSsxGLR2+5CnY4xD68x4gUlbQyMBv+1hHk21wgGBq5PZ33VzwHf9VJIdfE3u/F11OL3uh9x/ruMGt6vQHlXTJq5VGilQkKhEVaMQeDeqXo1b9BZAA38EXWrgChvRcf7cOnwCgH2Mio4oWF3gId8+uNFHkPMc1Z9zuvNrhVDvyM6jHky3zn8/N6J+++JEwyFr+1s+dJqTsZwVMKcvpxrX5Fh8KzOE7clYgEGPI5VA7Vo0Wq/aAq/ZgAwGCg5MXqPgzURPcVVnAQoHyFzTCNUMF78BsFi2y3WO81H78uLc1Z9sPIAvZIRc+vbv/rJz4QgWRflMgWc5gGeUPFGJZts0V+4ljbF0PONkcnlB2xb5FCa7Xf/6ykh9q9AF</Modulus><Exponent>AQAB</Exponent></RSAKeyValue>";

        public static bool Verify(byte[] data, string sigBase64, string publicKeyXml)
        {
            try
            {
                byte[] sig = Convert.FromBase64String((sigBase64 ?? "").Trim());
                using (var rsa = new RSACryptoServiceProvider())
                {
                    rsa.PersistKeyInCsp = false;
                    rsa.FromXmlString(publicKeyXml);
                    if (rsa.KeySize < 3072) return false;
                    using (var sha = SHA256.Create()) return rsa.VerifyData(data, sha, sig);
                }
            }
            catch { return false; }
        }

        public static bool VerifyFile(string file, string sigFile) { return Verify(File.ReadAllBytes(file), File.ReadAllText(sigFile), PinnedKey); }
    }

    static class Updater
    {
        static string Api
        {
            get
            {
                string test = Environment.GetEnvironmentVariable("ZERGVOD_UPDATE_API"); // test hook
                return string.IsNullOrEmpty(test) ? "https://api.github.com/repos/QubitMan-hub/ZergVOD/releases/latest" : test;
            }
        }

        static readonly object gate = new object();
        public static string Latest;   // newer version on GitHub, or null
        public static string Notes;    // short release notes shown in the Recordings update card
        public static string Status = ""; // "", "downloading", "error: ..."
        public static string LastError;
        static string exeUrl, shaUrl, sigUrl;
        static int installing, checking;
        static DateTime lastCheckUtc = DateTime.MinValue;

        public static void Start(Config cfg)
        {
            new Thread(() =>
            {
                Thread.Sleep(3000); // let the app settle first
                while (true)
                {
                    if (cfg.CheckUpdates && Interlocked.CompareExchange(ref checking, 1, 0) == 0)
                    {
                        try { Check(cfg); }
                        finally { Interlocked.Exchange(ref checking, 0); }
                    }
                    Thread.Sleep(TimeSpan.FromHours(1));
                }
            }) { IsBackground = true, Name = "updates", Priority = ThreadPriority.BelowNormal }.Start();
        }

        /// Triggers a non-blocking update check (e.g. when Recordings opens), throttled to once every 5 minutes
        /// unless force is true so GitHub's public API rate limit is respected.
        public static void CheckSoon(Config cfg, bool force)
        {
            if (cfg == null) return;
            if (!force && !cfg.CheckUpdates) return;
            if (Latest != null) return;
            if (!force && (DateTime.UtcNow - lastCheckUtc).TotalMinutes < 5) return;
            if (Interlocked.CompareExchange(ref checking, 1, 0) != 0) return;
            new Thread(() =>
            {
                try { Check(cfg); }
                finally { Interlocked.Exchange(ref checking, 0); }
            }) { IsBackground = true, Name = "update-check", Priority = ThreadPriority.BelowNormal }.Start();
        }

        /// Runs an immediate check (called by the manual "Updates" button / tray item).
        public static string CheckNow(Config cfg)
        {
            if (cfg == null) return "error: missing config";
            if (Latest != null) return "update:" + Latest;
            // If an automatic background check is already in flight, wait briefly for its result instead of falsely reporting "latest".
            for (int i = 0; i < 60 && Volatile.Read(ref checking) != 0; i++) Thread.Sleep(100);
            if (Latest != null) return "update:" + Latest;
            // Guard against rapid button mashing while still allowing a fresh check after 8 seconds
            if ((DateTime.UtcNow - lastCheckUtc).TotalSeconds >= 8 && Interlocked.CompareExchange(ref checking, 1, 0) == 0)
            {
                try { Check(cfg); }
                finally { Interlocked.Exchange(ref checking, 0); }
            }
            if (Latest != null) return "update:" + Latest;
            if (!string.IsNullOrEmpty(LastError)) return "error:" + LastError;
            return "latest";
        }

        static void Check(Config cfg)
        {
            lastCheckUtc = DateTime.UtcNow;
            LastError = null;
            try
            {
                var req = Http.Request(cfg, Api);
                req.Accept = "application/vnd.github+json";
                object j;
                using (var resp = req.GetResponse())
                using (var sr = new StreamReader(resp.GetResponseStream()))
                    j = Json.Parse(sr.ReadToEnd());
                var d = j as Dictionary<string, object>;
                if (d == null) return;
                string tag = (Json.Get(d, "tag_name") as string ?? "").TrimStart('v', 'V');
                Version remote, local;
                if (!Version.TryParse(tag, out remote) || !Version.TryParse(Program.Version, out local) || remote <= local) return;
                string exe = null, sha = null, sig = null;
                var assets = Json.Get(d, "assets") as System.Collections.IEnumerable; // object[] from the parser
                if (assets != null)
                    foreach (var a in assets)
                    {
                        string name = Json.Get(a, "name") as string, url = Json.Get(a, "browser_download_url") as string;
                        if (name == "ZergVOD.exe") exe = url;
                        else if (name == "ZergVOD.exe.sha256") sha = url;
                        else if (name == "ZergVOD.exe.sig") sig = url;
                    }
                if (exe == null || sha == null || sig == null) { Log.Info("update " + tag + " is missing ZergVOD.exe, its checksum or its signature: not offered"); return; }
                string notes = SummarizeNotes(Json.Get(d, "body") as string);
                lock (gate) { exeUrl = exe; shaUrl = sha; sigUrl = sig; Notes = notes; Latest = tag; }
                Log.Info("update available: " + tag);
            }
            catch (Exception e) { LastError = e.Message; Log.Info("update check: " + e.Message); }
        }

        internal static string SummarizeNotes(string body)
        {
            if (string.IsNullOrEmpty(body)) return "";
            var lines = new List<string>();
            foreach (var raw in body.Replace("\r", "").Split('\n'))
            {
                string l = raw.Trim();
                if (l.Length == 0) continue;
                if (l.StartsWith("SHA-256", StringComparison.OrdinalIgnoreCase)
                    || l.StartsWith("Check your copy", StringComparison.OrdinalIgnoreCase)
                    || l.StartsWith("Windows may show", StringComparison.OrdinalIgnoreCase)
                    || l.StartsWith("Click **More info**", StringComparison.OrdinalIgnoreCase)) break;
                lines.Add(l.Replace("**", "").Replace("`", ""));
                if (lines.Count >= 6) break;
            }
            string s = string.Join("\n", lines.ToArray());
            return s.Length > 360 ? s.Substring(0, 357) + "..." : s;
        }

        /// Downloads and installs in the background; quit is called on success so the new copy can take over.
        public static void Install(Config cfg, Action quit)
        {
            string snapVer, snapExe, snapSha, snapSig;
            lock (gate) { snapVer = Latest; snapExe = exeUrl; snapSha = shaUrl; snapSig = sigUrl; }
            if (snapVer == null || snapExe == null || snapSha == null || snapSig == null || Interlocked.Exchange(ref installing, 1) == 1) return;
            Status = "downloading";
            new Thread(() =>
            {
                string exe = Application.ExecutablePath, old = exe + ".old";
                try
                {
                    string dir = Path.Combine(Program.DataDir, "update");
                    Directory.CreateDirectory(dir);
                    string file = Path.Combine(dir, "ZergVOD.exe");
                    string want;
                    using (var resp = Http.Request(cfg, snapSha).GetResponse())
                    using (var sr = new StreamReader(resp.GetResponseStream()))
                        want = sr.ReadToEnd().Trim().Split(' ', '\t')[0].ToLowerInvariant();
                    using (var resp = Http.Request(cfg, snapExe).GetResponse())
                    using (var rs = resp.GetResponseStream())
                    using (var fs = File.Create(file))
                        rs.CopyTo(fs);
                    string got;
                    using (var sha = SHA256.Create()) using (var fs = File.OpenRead(file))
                        got = BitConverter.ToString(sha.ComputeHash(fs)).Replace("-", "").ToLowerInvariant();
                    if (got != want) throw new Exception("the download didn't match its checksum");
                    string signature;
                    using (var resp = Http.Request(cfg, snapSig).GetResponse())
                    using (var sr = new StreamReader(resp.GetResponseStream()))
                        signature = sr.ReadToEnd();
                    if (!Signature.Verify(File.ReadAllBytes(file), signature, Signature.PinnedKey))
                    {
                        try { File.Delete(file); } catch { }
                        throw new Exception("its signature isn't from ZergVOD's release key, so it was not installed");
                    }
                    if (AssemblyName.GetAssemblyName(file).Version < Version.Parse(snapVer)) throw new Exception("the download is an older version");

                    // a running exe can be renamed but not overwritten: move it aside, put the new one in its place
                    try { File.Delete(old); } catch { }
                    File.Move(exe, old);
                    try
                    {
                        File.Copy(file, exe, true);
                        Log.Info("updated to " + snapVer + ", restarting");
                        Process.Start(exe, "--after-update " + Process.GetCurrentProcess().Id);
                    }
                    catch
                    {
                        try { if (File.Exists(exe)) File.Delete(exe); } catch { }
                        try { if (File.Exists(old) && !File.Exists(exe)) File.Move(old, exe); } catch { }
                        throw;
                    }
                    try { File.Delete(file); } catch { }
                    quit();
                }
                catch (Exception e)
                {
                    Log.Info("update failed: " + e);
                    Status = "error: Couldn't update (" + e.Message + "). You can download it from GitHub instead.";
                    installing = 0;
                }
            }) { IsBackground = true, Name = "update" }.Start();
        }

        /// Called at startup: wait for the old copy to quit, then remove it.
        public static void AfterUpdate(string[] args)
        {
            int ai = Array.IndexOf(args, "--after-update"), pid;
            if (ai >= 0 && ai + 1 < args.Length && int.TryParse(args[ai + 1], out pid))
                try { using (var p = Process.GetProcessById(pid)) p.WaitForExit(320000); } catch { }
            try { File.Delete(Application.ExecutablePath + ".old"); } catch { }
        }
    }
}

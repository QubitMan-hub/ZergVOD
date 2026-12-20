using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Web.Script.Serialization;

namespace ZergVOD
{
    static class Log
    {
        static readonly object lk = new object();
        public static string FilePath;

        public static void Info(string msg)
        {
            lock (lk)
            {
                try
                {
                    if (FilePath == null) return;
                    var fi = new FileInfo(FilePath);
                    if (fi.Exists && fi.Length > 1024 * 1024 && File.Exists(FilePath + ".old")) File.Delete(FilePath + ".old");
                    if (fi.Exists && fi.Length > 1024 * 1024) File.Move(FilePath, FilePath + ".old");
                    File.AppendAllText(FilePath, DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss.fff") + "  " + msg + Environment.NewLine);
                }
                catch { }
            }
        }
    }

    /// Settings live in ZergVOD.json next to the exe. Unknown/missing keys fall back to defaults.
    class Config
    {
        public string FfmpegPath { get; set; }
        public string OutputDir { get; set; }
        public string BufferDir { get; set; }
        public int BufferSeconds { get; set; }
        public int SegmentSeconds { get; set; }
        public int Fps { get; set; }
        public string Encoder { get; set; }
        public int Quality { get; set; }
        public int AudioBitrateKbps { get; set; }
        public int SystemAudioAdvanceMs { get; set; }
        public int GameAudioAdvanceMs { get; set; }
        public string GameExe { get; set; }
        public string CaptureWindowExe { get; set; }
        public bool AutoArm { get; set; }
        public bool CheckUpdates { get; set; }
        public string HotkeySaveClip { get; set; }
        public string HotkeyToggleSession { get; set; }
        public string HotkeyMarker { get; set; }
        public string DiscordExe { get; set; }
        public string TeamSpeakExe { get; set; }
        public string OutputDeviceId { get; set; }
        public string MicDeviceId { get; set; }
        public bool MicInMix { get; set; }
        public int MicGainDb { get; set; }
        public int SystemGainDb { get; set; }
        public bool TrackGame { get; set; }
        public bool TrackDiscord { get; set; }
        public bool TrackTeamSpeak { get; set; }
        public bool TrackMic { get; set; }
        public bool ClipSound { get; set; }
        public bool ShowHud { get; set; }
        public string HudPosition { get; set; }
        public string PlayerName { get; set; }
        public string Server { get; set; }
        public bool AnalyzeAfterSession { get; set; }
        public int HighlightPreSeconds { get; set; }
        public int HighlightPostSeconds { get; set; }

        // ---- recording format ----
        public bool ScreenFallback { get; set; }      // exclusive fullscreen: record the screen instead (on by default)
        public string Codec { get; set; }            // auto (AV1 if the GPU has it, else H.264) | h264 | hevc | av1
        public bool RamBuffer { get; set; }          // hold the rolling replay ring in RAM (zero SSD wear while idle/buffering)
        public int RamBufferMaxMB { get; set; }      // RAM cap for the replay buffer (default 256 MB)
        // ---- storage ----
        public int StorageLimitGB { get; set; }      // 0 = not set yet (first run picks max(20, 10% of free space))
        public int SessionKeepDays { get; set; }     // sessions older than this go to the Recycle Bin (0 = keep)
        public int MinFreeGB { get; set; }           // stop a session below this much free space
        public bool ShrinkOldSessions { get; set; }
        public int ShrinkAfterDays { get; set; }
        // ---- optional Albion features (all off by default; an off feature costs nothing) ----
        public bool FeatReview { get; set; }
        public bool FeatDraw { get; set; }
        public bool FeatAutoClips { get; set; }
        public bool FeatSilver { get; set; }
        public bool FeatStats { get; set; }
        public bool FeatBattles { get; set; }
        public bool FeatWebhook { get; set; }
        public bool FeatComms { get; set; }
        public bool FeatActivities { get; set; }
        public string WebhookUrl { get; set; }
        public bool WebhookKills { get; set; }
        public bool WebhookDeaths { get; set; }
        public string Activity { get; set; }
        public bool FirstRunDone { get; set; }
        public int ConfigVersion { get; set; }

        public Config()
        {
            FfmpegPath = "";
            OutputDir = "";
            BufferDir = "";
            BufferSeconds = 120;
            SegmentSeconds = 10;
            Fps = 0; // automatic
            Encoder = "auto";
            Quality = 20;
            AudioBitrateKbps = 160;
            GameExe = "Albion-Online.exe";
            CaptureWindowExe = "";
            AutoArm = true; // keep the last 2 min in RAM while Albion is open (0 SSD writes, 0% CPU when closed) so Alt+F10 works anytime
            CheckUpdates = true;
            HotkeySaveClip = "Alt+F10";
            HotkeyToggleSession = "Alt+F9";
            HotkeyMarker = "Alt+F8";
            DiscordExe = "Discord*.exe";
            TeamSpeakExe = "ts3client_win64.exe;TeamSpeak.exe";
            OutputDeviceId = "";
            MicDeviceId = "";
            MicInMix = true;
            MicGainDb = 0;
            SystemGainDb = 0;
            TrackGame = true;
            TrackDiscord = true;
            TrackTeamSpeak = false; // off by default for new installs (saves ~15% audio CPU & ~40 MB/hr); 1-click toggle in Settings
            TrackMic = true;
            ClipSound = true;
            ShowHud = true;
            HudPosition = "top-center";
            PlayerName = "";
            Server = "americas";
            AnalyzeAfterSession = true;
            HighlightPreSeconds = 25;
            HighlightPostSeconds = 8;
            Codec = "auto";
            RamBuffer = true;
            RamBufferMaxMB = 256;
            StorageLimitGB = 0;
            SessionKeepDays = 14;
            MinFreeGB = 5;
            ShrinkAfterDays = 7;
            WebhookUrl = "";
            WebhookKills = true;
            WebhookDeaths = true;
            ScreenFallback = true; // exclusive fullscreen just works, like other recorders
            Activity = "open";
            FeatReview = true;   // essential: the review is what ZergVOD is for; only reads the public killboard
            FeatDraw = true;     // essential and free: drawing is plain UI with no background work
            ConfigVersion = 0;
        }

        public const int CurrentVersion = 11;

        /// Seconds the disk ring keeps: the clip length, or 10 minutes when automatic kill/death clips are on.
        [ScriptIgnore]
        public int RingSeconds { get { return FeatAutoClips ? Math.Max(BufferSeconds, 600) : BufferSeconds; } }

        [ScriptIgnore]
        public string UserAgent { get { return "ZergVOD/" + Program.Version + " (+https://github.com/QubitMan-hub/ZergVOD)"; } }

        [ScriptIgnore]
        public string ResolvedOutputDir
        {
            get
            {
                if (!string.IsNullOrEmpty(OutputDir)) return Environment.ExpandEnvironmentVariables(OutputDir);
                return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyVideos), "ZergVOD");
            }
        }

        [ScriptIgnore]
        public string ResolvedBufferDir
        {
            get
            {
                if (!string.IsNullOrEmpty(BufferDir)) return Environment.ExpandEnvironmentVariables(BufferDir);
                return Path.Combine(Path.GetTempPath(), "ZergVOD-buffer");
            }
        }

        public static Config Load(string path)
        {
            Config c;
            bool dirty = !File.Exists(path);
            if (!dirty)
            {
                try { c = new JavaScriptSerializer().Deserialize<Config>(File.ReadAllText(path)); if (c == null) { c = new Config { ConfigVersion = CurrentVersion }; dirty = true; } }
                catch (Exception e) { Log.Info("config parse error, using defaults: " + e.Message); c = new Config { ConfigVersion = CurrentVersion }; dirty = true; }
            }
            else { c = new Config(); c.ConfigVersion = CurrentVersion; }
            if (c.ConfigVersion < CurrentVersion) dirty = true;
            if (c.ConfigVersion < 2)
            {
                // settings from before features were optional: keep what this person already used
                c.FeatReview = c.AnalyzeAfterSession && !string.IsNullOrEmpty(c.PlayerName);
                c.FeatDraw = true;
                c.FirstRunDone = true;
                if (string.IsNullOrEmpty(c.Codec)) c.Codec = "auto";
                c.ConfigVersion = 2;
            }
            if (c.ConfigVersion < 3)
            {
                // 1.1 previews defaulted to HEVC; it needs the HEVC Video Extensions to play, so go back to Automatic
                if (c.Codec == "hevc") c.Codec = "auto";
                c.ConfigVersion = 3;
            }
            if (c.ConfigVersion < 4)
            {
                c.ScreenFallback = true; // new in 1.2: on unless the player turns it off
                c.ConfigVersion = 4;
            }
            if (c.ConfigVersion < 5)
            {
                // 1.2.1 and 1.2.2 defaulted to 30 fps; automatic now picks 60 on a graphics-card encoder
                if (c.Fps == 30) c.Fps = 0;
                c.ConfigVersion = 5;
            }
            if (c.ConfigVersion < 6)
            {
                c.AutoArm = false; // 1.5: recording starts and stops only with the hotkey (a setting turns automatic back on)
                c.ConfigVersion = 6;
            }
            if (c.ConfigVersion < 7)
            {
                // 1.9: isolated tracks are configurable; keep all on for existing installs
                c.TrackGame = c.TrackDiscord = c.TrackTeamSpeak = c.TrackMic = true;
                c.ConfigVersion = 7;
            }
            if (c.ConfigVersion < 8)
            {
                // 2.1: recording mic/system gain balance defaults to 0 dB (bit-identical)
                c.MicGainDb = 0; c.SystemGainDb = 0;
                c.ConfigVersion = 8;
            }
            if (c.ConfigVersion < 9)
            {
                // 2.1.3: lightweight on-screen recording pill (100% Fair Play desktop window) on by default
                c.ShowHud = true;
                c.ConfigVersion = 9;
            }
            if (c.ConfigVersion < 10)
            {
                // 3.0: in-RAM replay ring buffer (zero SSD wear) on by default
                c.RamBuffer = true;
                if (c.RamBufferMaxMB <= 0) c.RamBufferMaxMB = 256;
                c.ConfigVersion = 10;
            }
            if (c.ConfigVersion < 11)
            {
                // 4.0.2: ShadowPlay-style in-RAM 2-min replay while Albion is open (0 SSD writes, 0% CPU when closed)
                // so Alt+F10 works anytime out of the box without needing Alt+F9 first.
                c.AutoArm = true;
                c.ConfigVersion = CurrentVersion;
            }
            if (dirty) c.Save(path); // writes new/migrated keys back without clobbering on read-only second launch
            return c;
        }

        public void Save(string path)
        {
            string tmp = path + ".tmp." + System.Diagnostics.Process.GetCurrentProcess().Id + "." + System.Threading.Thread.CurrentThread.ManagedThreadId;
            try
            {
                string dir = Path.GetDirectoryName(path);
                if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                File.WriteAllText(tmp, Json.Pretty(new JavaScriptSerializer().Serialize(this)));
                if (File.Exists(path))
                {
                    try { File.Replace(tmp, path, null); }
                    catch { File.Copy(tmp, path, true); try { File.Delete(tmp); } catch { } }
                }
                else File.Move(tmp, path);
            }
            catch (Exception e) { Log.Info("config save failed: " + e.Message); try { File.Delete(tmp); } catch { } }
        }
    }

    static class Json
    {
        public static string Pretty(string json)
        {
            var sb = new StringBuilder();
            int ind = 0; bool inStr = false;
            for (int i = 0; i < json.Length; i++)
            {
                char ch = json[i];
                if (inStr)
                {
                    sb.Append(ch);
                    if (ch == '\\') { sb.Append(json[++i]); }
                    else if (ch == '"') inStr = false;
                    continue;
                }
                switch (ch)
                {
                    case '"': inStr = true; sb.Append(ch); break;
                    case '{': case '[': sb.Append(ch).Append('\n').Append(' ', ++ind * 2); break;
                    case '}': case ']': sb.Append('\n').Append(' ', --ind * 2).Append(ch); break;
                    case ',': sb.Append(ch).Append('\n').Append(' ', ind * 2); break;
                    case ':': sb.Append(": "); break;
                    default: sb.Append(ch); break;
                }
            }
            return sb.ToString();
        }

        public static object Parse(string s) { return new JavaScriptSerializer { MaxJsonLength = int.MaxValue }.DeserializeObject(s); }

        public static object Get(object o, params string[] path)
        {
            foreach (var p in path)
            {
                var d = o as Dictionary<string, object>;
                if (d == null || !d.TryGetValue(p, out o)) return null;
            }
            return o;
        }

        public static string Str(object o, params string[] path) { var v = Get(o, path); return v == null ? "" : Convert.ToString(v, System.Globalization.CultureInfo.InvariantCulture); }
        public static double Num(object o, params string[] path) { var v = Get(o, path); try { return v == null ? 0 : Convert.ToDouble(v, System.Globalization.CultureInfo.InvariantCulture); } catch { return 0; } }
    }

    static class ProcessScan
    {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct PROCESSENTRY32W
        {
            public int dwSize, cntUsage, th32ProcessID;
            public IntPtr th32DefaultHeapID;
            public int th32ModuleID, cntThreads, th32ParentProcessID, pcPriClassBase, dwFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string szExeFile;
        }

        [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateToolhelp32Snapshot(int flags, int pid);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32FirstW(IntPtr snap, ref PROCESSENTRY32W e);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32NextW(IntPtr snap, ref PROCESSENTRY32W e);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);

        static List<KeyValuePair<int, KeyValuePair<int, string>>> Snapshot()
        {
            var list = new List<KeyValuePair<int, KeyValuePair<int, string>>>();
            IntPtr snap = CreateToolhelp32Snapshot(2, 0);
            if (snap == new IntPtr(-1)) return list;
            try
            {
                var e = new PROCESSENTRY32W { dwSize = Marshal.SizeOf(typeof(PROCESSENTRY32W)) };
                for (bool ok = Process32FirstW(snap, ref e); ok; ok = Process32NextW(snap, ref e))
                    list.Add(new KeyValuePair<int, KeyValuePair<int, string>>(e.th32ProcessID, new KeyValuePair<int, string>(e.th32ParentProcessID, e.szExeFile)));
            }
            finally { CloseHandle(snap); }
            return list;
        }

        // Capture threads poll independently. Share the immutable process list for nearby
        // polls, but refresh it well before any one source polls again (every two seconds).
        static readonly object snapshotLock = new object();
        static List<KeyValuePair<int, KeyValuePair<int, string>>> recentSnapshot;
        static int snapshotAt;

        static List<KeyValuePair<int, KeyValuePair<int, string>>> CurrentSnapshot()
        {
            lock (snapshotLock)
            {
                int now = Environment.TickCount;
                if (recentSnapshot == null || unchecked((uint)(now - snapshotAt)) >= 1000)
                {
                    recentSnapshot = Snapshot();
                    snapshotAt = now;
                }
                return recentSnapshot;
            }
        }
        static readonly Dictionary<string, Regex> rxCache = new Dictionary<string, Regex>(StringComparer.Ordinal);
        static Regex Pattern(string patterns)
        {
            lock (snapshotLock)
            {
                Regex rx;
                if (rxCache.TryGetValue(patterns, out rx)) return rx;
                var parts = new List<string>();
                foreach (var p in patterns.Split(';'))
                    if (p.Trim().Length > 0) parts.Add("^" + Regex.Escape(p.Trim()).Replace("\\*", ".*").Replace("\\?", ".") + "$");
                rx = new Regex(parts.Count == 0 ? "(?!)" : string.Join("|", parts.ToArray()), RegexOptions.IgnoreCase | RegexOptions.Compiled);
                rxCache[patterns] = rx;
                return rx;
            }
        }

        /// True if an exe filename (e.g. "Albion-Online.exe") matches semicolon-separated wildcard patterns.
        public static bool Matches(string exeName, string patterns)
        {
            if (string.IsNullOrEmpty(exeName) || string.IsNullOrEmpty(patterns)) return false;
            return Pattern(patterns).IsMatch(exeName);
        }

        /// Returns all PIDs whose exe name matches the patterns (uses Toolhelp snapshot, zero OpenProcess on game).
        public static HashSet<int> FindMatchingPids(string patterns)
        {
            var pids = new HashSet<int>();
            if (string.IsNullOrEmpty(patterns)) return pids;
            var rx = Pattern(patterns);
            foreach (var e in CurrentSnapshot())
                if (rx.IsMatch(e.Value.Value)) pids.Add(e.Key);
            return pids;
        }

        /// Looks up a process's exe filename from the Toolhelp snapshot without opening a process handle.
        public static string GetExeName(int pid)
        {
            if (pid <= 0) return null;
            foreach (var e in CurrentSnapshot())
                if (e.Key == pid) return e.Value.Value;
            return null;
        }

        /// High-precision UTC timestamp (<1 us on Win8/10/11) so audio origin matches FFmpeg's wall clock accurately.
        [DllImport("kernel32.dll")] static extern void GetSystemTimePreciseAsFileTime(out long fileTime);
        public static DateTime PreciseUtcNow()
        {
            try { long ft; GetSystemTimePreciseAsFileTime(out ft); return DateTime.FromFileTimeUtc(ft); }
            catch { return DateTime.UtcNow; }
        }

        /// Returns the top-most process of the matching tree with the most matching descendants (0 = none).
        public static int FindRoot(string patterns)
        {
            if (string.IsNullOrEmpty(patterns)) return 0;
            var rx = Pattern(patterns);
            var snap = CurrentSnapshot();
            var match = new Dictionary<int, int>(); // pid -> parent
            foreach (var e in snap) if (rx.IsMatch(e.Value.Value)) match[e.Key] = e.Value.Key;
            int best = 0, bestCount = -1;
            foreach (var kv in match)
            {
                if (match.ContainsKey(kv.Value)) continue; // has matching parent: not a root
                int count = 0;
                foreach (var other in match)
                {
                    int p = other.Key;
                    for (int guard = 0; guard < 64; guard++)
                    {
                        if (p == kv.Key) { count++; break; }
                        if (!match.ContainsKey(p)) break;
                        p = match[p];
                    }
                }
                if (count > bestCount) { best = kv.Key; bestCount = count; }
            }
            return best;
        }
    }

    /// Kill ffmpeg automatically if ZergVOD dies.
    static class Job
    {
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateJobObject(IntPtr a, string name);
        [DllImport("kernel32.dll")] static extern bool SetInformationJobObject(IntPtr job, int cls, IntPtr info, int len);
        [DllImport("kernel32.dll")] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr proc);
        static readonly object jobLock = new object();
        static IntPtr job;

        public static void Assign(System.Diagnostics.Process p)
        {
            try
            {
                IntPtr h;
                lock (jobLock)
                {
                    if (job == IntPtr.Zero)
                    {
                        IntPtr created = CreateJobObject(IntPtr.Zero, null);
                        if (created == IntPtr.Zero) return;
                        // JOBOBJECT_EXTENDED_LIMIT_INFORMATION: LimitFlags lives at offset 16 on x64 (8 on x86)
                        int size = IntPtr.Size == 8 ? 144 : 112;
                        IntPtr info = Marshal.AllocHGlobal(size);
                        try
                        {
                            for (int i = 0; i < size; i++) Marshal.WriteByte(info, i, 0);
                            Marshal.WriteInt32(info, 16, 0x2000); // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                            SetInformationJobObject(created, 9, info, size);
                        }
                        finally { Marshal.FreeHGlobal(info); }
                        job = created;
                    }
                    h = job;
                }
                AssignProcessToJobObject(h, p.Handle);
            }
            catch (Exception e) { Log.Info("job object: " + e.Message); }
        }
    }
}

// Drives ffmpeg: a rolling segment ring on disk (clip buffer) + session recording by keeping segments.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;

namespace ZergVOD
{
    class Pipeline
    {
        public string Name, Chain, Encoder;
        public Pipeline(string name, string chain, string enc) { Name = name; Chain = chain; Encoder = enc; }
    }

    static class Ff
    {
        public static string Ffmpeg, Ffprobe;
        static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

        public static bool Locate(Config cfg)
        {
            var cands = new List<string>();
            if (!string.IsNullOrEmpty(cfg.FfmpegPath))
            {
                string p = Environment.ExpandEnvironmentVariables(cfg.FfmpegPath);
                cands.Add(Directory.Exists(p) ? Path.Combine(p, "ffmpeg.exe") : p);
            }
            cands.Add(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "ffmpeg.exe"));
            cands.Add(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "ffmpeg", "bin", "ffmpeg.exe"));
            foreach (var dir in (Environment.GetEnvironmentVariable("PATH") ?? "").Split(';'))
                if (dir.Trim().Length > 0) { try { cands.Add(Path.Combine(dir.Trim(), "ffmpeg.exe")); } catch { } }
            string winget = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Microsoft", "WinGet");
            try
            {
                cands.Add(Path.Combine(winget, "Links", "ffmpeg.exe"));
                var pk = Path.Combine(winget, "Packages");
                if (Directory.Exists(pk))
                    foreach (var d in Directory.GetDirectories(pk, "Gyan.FFmpeg*"))
                        foreach (var f in Directory.GetFiles(d, "ffmpeg.exe", SearchOption.AllDirectories)) cands.Add(f);
            }
            catch { }
            foreach (var c in cands)
            {
                if (!File.Exists(c)) continue;
                string probe = Path.Combine(Path.GetDirectoryName(c), "ffprobe.exe");
                // winget "Links" are symlinks; resolve siblings through the real package folder if needed
                if (!File.Exists(probe)) continue;
                Ffmpeg = c; Ffprobe = probe;
                return true;
            }
            Ffmpeg = Ffprobe = null;
            return false;
        }

        /// Runs a tool to completion, returns exit code; stdout/err collected.
        public static int Run(string exe, string args, out string output, int timeoutMs)
        {
            var psi = new ProcessStartInfo(exe, args)
            {
                UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardOutput = true, RedirectStandardError = true
            };
            var sb = new StringBuilder();
            using (var p = new Process { StartInfo = psi })
            {
                p.OutputDataReceived += delegate(object s, DataReceivedEventArgs e) { if (e.Data != null) lock (sb) sb.AppendLine(e.Data); };
                p.ErrorDataReceived += delegate(object s, DataReceivedEventArgs e) { if (e.Data != null) lock (sb) sb.AppendLine(e.Data); };
                p.Start();
                p.PriorityClass = ProcessPriorityClass.BelowNormal;
                p.BeginOutputReadLine(); p.BeginErrorReadLine();
                if (!p.WaitForExit(timeoutMs)) { try { p.Kill(); } catch { } output = sb.ToString(); return -1; }
                p.WaitForExit();
                output = sb.ToString();
                return p.ExitCode;
            }
        }

        public static double Duration(string file)
        {
            string o;
            Run(Ffprobe, "-v error -show_entries format=duration -of default=nw=1:nk=1 \"" + file + "\"", out o, 15000);
            double d;
            return double.TryParse(o.Trim(), NumberStyles.Float, Inv, out d) ? d : 0;
        }

        public static string F(double d) { return d.ToString("0.###", Inv); }

        /// The encoder quality value for a codec at a ZergVOD quality level (16 Ultra, 20 High, 25 Balanced).
        /// HEVC reaches the same picture at a higher QP than H.264 (see README, "Quality and storage").
        public static int QualityFor(string codec, int q)
        {
            if (codec == "hevc") return q + HevcOffset;
            if (codec == "av1") return q + HevcOffset + 2;
            return q;
        }
        public static int HevcOffset = 2;

        static List<Pipeline> Candidates(Config cfg)
        {
            string codec = (cfg.Codec ?? "auto").ToLowerInvariant();
            string nv12 = "hwdownload,format=bgra,format=nv12";
            var list = new List<Pipeline>();
            Action<string> add = c =>
            {
                int cq = QualityFor(c, cfg.Quality);
                string cap = c == "h264" ? "50M" : "40M";
                string nvenc = "-c:v " + c + "_nvenc -preset p5 -tune hq -rc vbr -cq " + cq + " -b:v 0 -maxrate " + cap + " -bufsize 80M -spatial-aq 1 -bf 0";
                string qsv = "-c:v " + c + "_qsv -preset medium -global_quality " + (c == "av1" ? cq * 4 : cq) + " -bf 0";
                int aq = c == "av1" ? cq * 4 : cq; // AV1 AMF/QSV quality is on a 0-255 scale
                string amf = c == "h264"
                    ? "-c:v h264_amf -quality quality -rc cqp -qp_i " + cq + " -qp_p " + (cq + 2) + " -bf 0"
                    : "-c:v " + c + "_amf -quality quality -rc cqp -qp_i " + aq + " -qp_p " + (aq + (c == "av1" ? 8 : 2));
                list.Add(new Pipeline(c + "-nvenc-zerocopy", "", nvenc));
                list.Add(new Pipeline(c + "-nvenc", "hwdownload,format=bgra", nvenc));
                list.Add(new Pipeline(c + "-qsv-zerocopy", "hwmap=derive_device=qsv,format=qsv", qsv));
                list.Add(new Pipeline(c + "-qsv", nv12, qsv));
                list.Add(new Pipeline(c + "-amf-zerocopy", "", amf));
                list.Add(new Pipeline(c + "-amf", nv12, amf));
                if (c == "h264")
                {
                    list.Add(new Pipeline("h264-mf", nv12, "-c:v h264_mf -hw_encoding 1 -b:v " + (cfg.Quality <= 18 ? 30 : cfg.Quality <= 22 ? 20 : 12) + "M"));
                    list.Add(new Pipeline("h264-x264", "hwdownload,format=bgra,format=yuv420p", "-c:v libx264 -preset veryfast -crf " + (cfg.Quality + 2)));
                }
            };
            // auto: AV1 where the GPU encodes it (plays everywhere, smallest), then HEVC if this PC can play it
            // (HEVC Video Extensions installed), then H.264. Share always makes H.264 for Discord.
            if (codec == "av1" || codec == "auto") add("av1");
            if (codec == "hevc" || (codec == "auto" && HevcPlayable())) add("hevc");
            add("h264"); // always the last resort
            return list;
        }

        static string CachePath { get { return Path.Combine(Program.DataDir, "encoder.txt"); } }

        /// Whether Windows can play HEVC: the HEVC Video Extensions (either package name, including the
        /// device-manufacturer edition) are installed for this user or for all users. ZERGVOD_HEVC_PLAYABLE=1/0 overrides (tests).
        public static bool HevcPlayable()
        {
            string o = Environment.GetEnvironmentVariable("ZERGVOD_HEVC_PLAYABLE");
            if (o == "1") return true;
            if (o == "0") return false;
            foreach (var path in new[] {
                @"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages" })
            {
                try
                {
                    using (var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(path))
                        if (k != null && k.GetSubKeyNames().Any(n => n.StartsWith("Microsoft.HEVCVideoExtension", StringComparison.OrdinalIgnoreCase))) return true;
                }
                catch { }
            }
            try
            {
                using (var k = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications"))
                    if (k != null && k.GetSubKeyNames().Any(n => n.StartsWith("Microsoft.HEVCVideoExtension", StringComparison.OrdinalIgnoreCase))) return true;
            }
            catch { }
            return false;
        }

        /// Cache key: the format setting, plus whether HEVC was playable (installing the extension re-picks).
        static string CacheKey(Config cfg, string want)
        {
            string c = (cfg.Codec ?? "auto").ToLowerInvariant();
            if (c == "auto" && HevcPlayable()) c = "auto+hevc";
            return c + "/" + want;
        }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        struct DisplayDevice
        {
            public int Size;
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.ByValTStr, SizeConst = 128)] public string Description;
            public int Flags;
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceId;
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.ByValTStr, SizeConst = 128)] public string Key;
        }

        [System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern bool EnumDisplayDevices(string device, uint index, ref DisplayDevice info, uint flags);

        static HashSet<string> DisplayEncoders()
        {
            var encoders = new HashSet<string>();
            var adapter = new DisplayDevice { Size = System.Runtime.InteropServices.Marshal.SizeOf(typeof(DisplayDevice)) };
            for (uint i = 0; EnumDisplayDevices(null, i, ref adapter, 0); i++)
            {
                string id = (adapter.DeviceId ?? "").ToUpperInvariant();
                if (id.Contains("VEN_8086")) encoders.Add("qsv");
                if (id.Contains("VEN_10DE")) encoders.Add("nvenc");
                if (id.Contains("VEN_1002")) encoders.Add("amf");
            }
            return encoders;
        }

        static List<Pipeline> ProbeOrder(List<Pipeline> all, HashSet<string> detected)
        {
            if (detected.Count == 0) return all;
            // Stable ordering preserves codec and zero-copy preferences inside each group.
            // Hybrid laptops can have encoders that do not drive a display. Still try them.
            return all.OrderBy(p =>
            {
                string encoder = p.Name.Split('-')[1];
                if (detected.Contains(encoder)) return 0;
                return encoder == "mf" || encoder == "x264" ? 2 : 1;
            }).ToList();
        }
        /// Picks the first pipeline that really encodes on this PC (tested against a short desktop capture).
        public static Pipeline PickEncoder(Config cfg, bool forceProbe)
        {
            var all = Candidates(cfg);
            string want = (cfg.Encoder ?? "auto").Trim().ToLowerInvariant();
            if (want != "auto" && want.Length > 0) all = all.Where(p => p.Name.Contains("-" + want)).ToList();
            if (!forceProbe && File.Exists(CachePath))
            {
                var cached = File.ReadAllLines(CachePath);
                // cache line: <codec setting>|<pipeline>; a pipeline that failed for HEVC stays failed
                foreach (var line in cached)
                {
                    var kv = line.Split('|');
                    if (kv.Length == 2 && kv[0] == CacheKey(cfg, want))
                    {
                        var hit = all.FirstOrDefault(p => p.Name == kv[1]);
                        if (hit != null) return hit;
                    }
                }
            }
            if (want == "auto" || want.Length == 0) all = ProbeOrder(all, DisplayEncoders());
            foreach (var p in all)
            {
                string chain = "gfxcapture=monitor_idx=0:max_framerate=30:width=-2:height=-2" + (p.Chain.Length > 0 ? "," + p.Chain : "");
                string o;
                int rc = Run(Ffmpeg, "-hide_banner -loglevel error -filter_complex \"" + chain + "\" -frames:v 3 " + p.Encoder + " -f null -", out o, 20000);
                Log.Info("encoder probe " + p.Name + ": " + (rc == 0 ? "ok" : "fail " + o.Trim().Replace(Environment.NewLine, " | ")));
                if (rc == 0)
                {
                    try
                    {
                        string key = CacheKey(cfg, want);
                        var keep = File.Exists(CachePath) ? File.ReadAllLines(CachePath).Where(l => !l.StartsWith(key + "|") && l.Contains("|")).ToList() : new List<string>();
                        keep.Add(key + "|" + p.Name);
                        File.WriteAllLines(CachePath, keep);
                    }
                    catch { }
                    return p;
                }
            }
            return null;
        }

        /// The codec a pipeline produces: "h264", "hevc" or "av1".
        public static string CodecOf(Pipeline p) { return p == null ? "h264" : p.Name.Split('-')[0]; }

        public static string Escape(string s)
        {
            var sb = new StringBuilder();
            foreach (char c in s) { if ("=;#\\\n".IndexOf(c) >= 0) sb.Append('\\'); sb.Append(c); }
            return sb.ToString();
        }

        /// Writes an FFMETADATA file with chapters (times in seconds from file start).
        public static void WriteChapters(string path, List<KeyValuePair<double, string>> marks, double total)
        {
            var sorted = marks.Where(m => m.Key >= 0 && m.Key < total).OrderBy(m => m.Key).ToList();
            if (sorted.Count == 0) { File.WriteAllText(path, ";FFMETADATA1\n"); return; }
            if (sorted[0].Key > 0.5) sorted.Insert(0, new KeyValuePair<double, string>(0, "Start"));
            var sb = new StringBuilder(";FFMETADATA1\n");
            for (int i = 0; i < sorted.Count; i++)
            {
                double end = i + 1 < sorted.Count ? sorted[i + 1].Key : total;
                sb.Append("[CHAPTER]\nTIMEBASE=1/1000\nSTART=" + (long)(sorted[i].Key * 1000) + "\nEND=" + (long)(Math.Max(end, sorted[i].Key + 0.001) * 1000) + "\ntitle=" + Escape(sorted[i].Value) + "\n");
            }
            File.WriteAllText(path, sb.ToString(), new UTF8Encoding(false));
        }

        public static string TrackTitles()
        {
            var sb = new StringBuilder();
            for (int i = 0; i < AudioEngine.Tracks; i++) sb.Append(" -metadata:s:a:" + i + " title=\"" + AudioEngine.TrackNames[i] + "\"");
            return sb.ToString();
        }

        /// Free space on the drive that holds a path, in bytes (0 if unknown).
        // File.Move claims the final name atomically, even when two exports finish together.
        public static string Publish(string staged, string preferred)
        {
            string target = preferred;
            for (int suffix = 2; ; suffix++)
            {
                try { File.Move(staged, target); return target; }
                catch (IOException) { if (!File.Exists(target) || !File.Exists(staged)) throw; }
                target = Path.Combine(Path.GetDirectoryName(preferred),
                    Path.GetFileNameWithoutExtension(preferred) + "_" + suffix + Path.GetExtension(preferred));
            }
        }

        public static long FreeBytes(string path)
        {
            try { return new DriveInfo(Path.GetPathRoot(Path.GetFullPath(path))).AvailableFreeSpace; } catch { return 0; }
        }
    }

    class SegEntry { public string File; public double Start, End; public bool Partial; }

    class Recorder
    {
        readonly Config cfg;
        Process ff;
        AudioEngine audio;
        Pipeline pipeline;
        DateTime armedUtc;
        string bufDir, listPath;
        int wrap;
        readonly List<SegEntry> segmentIndex = new List<SegEntry>();
        long indexOffset;
        readonly LinkedList<string> tail = new LinkedList<string>();
        public readonly List<KeyValuePair<DateTime, string>> Markers = new List<KeyValuePair<DateTime, string>>();
        public Action<string, bool> Notify = delegate { };
        /// Tests: treat the window picture as black / ask for a restart on every tick.
        public static bool FakeBlack = Environment.GetEnvironmentVariable("ZERGVOD_FAKE_BLACK") == "1";
        public static bool StressRestart = Environment.GetEnvironmentVariable("ZERGVOD_STRESS_RESTART") == "1";
        public void ClearRestart() { RestartWanted = false; ResumeSession = false; }

        public string LastError = "";
        public volatile string LastSaved; // newest clip/session, for "click the toast to watch it"
        readonly object lk = new object();

        // capture health
        System.Drawing.Size armedSize;
        int sizeChangedTicks, ticks, minimizedTicks;
        bool blackChecked;
        public bool RestartWanted { get; private set; }
        /// Set when a restart should carry on the session that was running (switching to screen capture).
        public bool ResumeSession;
        /// Recording the monitor instead of the window (exclusive fullscreen). Lasts until ZergVOD exits
        /// or Albion stops covering the screen.
        static bool toldScreen; // say it once per run, quietly
        public static bool ScreenMode = Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") == "1";
        Timer maskTimer;
        volatile bool masked;
        int notFullscreenTicks;
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr h, out int pid);

        /// Screen mode only: cover the picture whenever Albion is not the window in front, so alt-tabbed
        /// windows are masked after a focus change is detected.
        void UpdateMask()
        {
            try
            {
                var p = ff;
                if (p == null || !ScreenMode) return;
                int pid; GetWindowThreadProcessId(GetForegroundWindow(), out pid);
                bool front = false;
                if (pid > 0)
                {
                    try { using (var fp = Process.GetProcessById(pid)) front = string.Equals(fp.ProcessName, Path.GetFileNameWithoutExtension(cfg.GameExe), StringComparison.OrdinalIgnoreCase); }
                    catch { }
                }
                bool want = !front;
                lock (lk)
                {
                    if (ff != p || p.HasExited || want == masked) return;
                    p.StandardInput.Write("cdrawbox@mask -1 enable " + (want ? "1" : "0") + "\n");
                    p.StandardInput.Flush();
                    masked = want;
                }
            }
            catch { }
        }

        const int MaxSide = 4096;
        /// gfxcapture size options: native size rounded to even dimensions, or scaled to fit MaxSide.
        static string FitSize(System.Drawing.Size s)
        {
            if (s.IsEmpty || (s.Width <= MaxSide && s.Height <= MaxSide)) return ":width=-2:height=-2";
            double k = Math.Min(MaxSide / (double)s.Width, MaxSide / (double)s.Height);
            int w = (int)(s.Width * k) / 2 * 2, h = (int)(s.Height * k) / 2 * 2;
            Log.Info("capture " + s.Width + "x" + s.Height + " is larger than " + MaxSide + ", recording at " + w + "x" + h);
            return ":width=" + w + ":height=" + h;
        }

        System.Drawing.Size ScreenSizeOfGame()
        {
            try
            {
                foreach (var p in Process.GetProcessesByName(Path.GetFileNameWithoutExtension(cfg.GameExe)))
                    if (p.MainWindowHandle != IntPtr.Zero) return System.Windows.Forms.Screen.FromHandle(p.MainWindowHandle).Bounds.Size;
            }
            catch { }
            return System.Drawing.Size.Empty;
        }

        /// True when the game window fills its whole monitor (fullscreen of either kind).
        bool GameFillsScreen(System.Drawing.Size client)
        {
            if (client.IsEmpty) return true; // minimized: no evidence either way
            foreach (var sc in System.Windows.Forms.Screen.AllScreens)
                if (sc.Bounds.Width == client.Width && sc.Bounds.Height == client.Height) return true;
            return false;
        }

        // session state
        public bool InSession { get; private set; }
        DateTime sessionStartUtc;
        double sessionStartStream;
        string partsDir;
        int nextEntry;
        readonly List<SegEntry> parts = new List<SegEntry>();

        public Recorder(Config cfg) { this.cfg = cfg; }

        public bool Armed { get { return ff != null; } }
        public Process FfmpegProcess { get { return ff; } }
        public string EncoderName { get { return pipeline == null ? "?" : pipeline.Name; } }
        public string AudioStatus { get { return audio == null ? "" : audio.Describe(); } }
        public AudioEngine Audio { get { return audio; } }
        string Tag { get { return Ff.CodecOf(pipeline) == "hevc" ? " -tag:v hvc1" : ""; } }

        double StreamNow { get { return (DateTime.UtcNow - armedUtc).TotalSeconds; } }
        public double StreamTime(DateTime utc) { return (utc - armedUtc).TotalSeconds; }
        public DateTime UtcAt(double stream) { return armedUtc.AddSeconds(stream); }

        /// Frame rate in use. Automatic (0) is 60 fps on a graphics-card encoder, where it costs the game nothing,
        /// and 30 fps when only a CPU encoder works, so the game keeps its CPU.
        public int Fps { get; private set; }
        public static int EffectiveFps(Config cfg, Pipeline p)
        {
            if (cfg.Fps > 0) return cfg.Fps;
            return p != null && (p.Name.EndsWith("-x264") || p.Name.EndsWith("-mf")) ? 30 : 60;
        }

        internal static string VideoClock(DateTime origin)
        {
            string epoch = Ff.F((origin - new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc)).TotalSeconds);
            return ",select='gte(t,1)',setpts='if(eq(N,0),(time(0)-" + epoch + ")/TB,PREV_OUTPTS+PTS-PREV_INPTS)'";
        }
        public bool Arm()
        {
            lock (lk)
            {
                if (ff != null) return true;
                if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) { LastError = "FFmpeg not found"; return false; }
                if (pipeline == null) pipeline = Ff.PickEncoder(cfg, false);
                if (pipeline == null) { LastError = "No working video encoder"; return false; }
                Fps = EffectiveFps(cfg, pipeline);

                bufDir = cfg.ResolvedBufferDir;
                Directory.CreateDirectory(bufDir);
                foreach (var f in Directory.GetFiles(bufDir)) { try { File.Delete(f); } catch { } }
                listPath = Path.Combine(bufDir, "segments.csv");
                int seg = Math.Max(2, cfg.SegmentSeconds);
                wrap = (int)Math.Ceiling(cfg.RingSeconds / (double)seg) + 3;

                string exe = string.IsNullOrEmpty(cfg.CaptureWindowExe)
                    ? "(?i)" + cfg.GameExe : cfg.CaptureWindowExe; // regex; '.' matching any char is harmless here
                // scale_aspect: if the window is resized mid-recording the stream keeps its size (letterboxed) instead of breaking
                // very wide or very large screens: hardware H.264 stops at 4096 pixels, so record those scaled to fit
                // (5120x1440 becomes 4096x1152) instead of failing; everything up to 4K is recorded at full size
                string fit = FitSize(ScreenMode ? ScreenSizeOfGame() : GameWindowSize());
                string video;
                if (ScreenMode)
                {
                    // exclusive fullscreen hands window capture a black picture: record the monitor Albion is on instead,
                    // with a black cover (drawbox@mask) ZergVOD switches on whenever Albion is not in front
                    video = "gfxcapture=window_exe=" + exe + ":monitor_idx=window:max_framerate=" + Fps + fit + ":resize_mode=scale_aspect"
                        + ",hwdownload,format=bgra,drawbox@mask=c=black:t=fill:enable=1,format=" + (pipeline.Name.Contains("x264") ? "yuv420p" : "nv12");
                }
                else
                    video = "gfxcapture=window_exe=" + exe + ":max_framerate=" + Fps + fit + ":resize_mode=scale_aspect"
                        + (pipeline.Chain.Length > 0 ? "," + pipeline.Chain : "");

                audio = new AudioEngine(cfg, Fps);
                DateTime audioOrigin = audio.Start();
                video += VideoClock(audioOrigin) + "[v]";
                var a = new StringBuilder();
                a.Append("-hide_banner -nostats -loglevel warning -filter_complex \"" + video + "\"");
                // These pipes carry known raw PCM. Probing them sequentially delays video startup
                // while already-connected audio tracks accumulate samples from before the first frame.
                foreach (var p in audio.Pipes) a.Append(" -probesize 32 -analyzeduration 1 -f s16le -ar 48000 -ch_layout stereo -i \"" + p.Path + "\"");
                a.Append(" -map [v]");
                for (int i = 0; i < AudioEngine.Tracks; i++) a.Append(" -map " + i + ":a");
                a.Append(" " + pipeline.Encoder + " -g " + (Fps * 2) + " -force_key_frames \"expr:gte(t,n_forced*2)\"" + (pipeline.Name.Contains("qsv") ? " -forced_idr 1" : "") + " -fps_mode:v vfr");
                // mix and game in stereo; voice tracks (Discord, TeamSpeak, mic) in mono at speech bitrates
                a.Append(" -c:a aac -aac_coder fast -b:a:0 " + cfg.AudioBitrateKbps + "k -b:a:1 128k -ac:a:2 1 -b:a:2 80k -ac:a:3 1 -b:a:3 80k -ac:a:4 1 -b:a:4 80k");
                a.Append(" -max_interleave_delta 500000 -f segment -segment_time " + seg + " -segment_wrap " + wrap + " -segment_format mpegts");
                // segments keep the stream's own timestamps, so joined byte for byte they are the original stream:
                // a minimized game leaves a real gap in the video while audio stays continuous and in sync
                a.Append(" -segment_list \"" + listPath + "\" -segment_list_type csv -segment_list_size 0 -segment_list_flags +live");
                a.Append(" -y \"" + Path.Combine(bufDir, "seg_%03d.ts") + "\"");

                var psi = new ProcessStartInfo(Ff.Ffmpeg, a.ToString())
                {
                    UseShellExecute = false, CreateNoWindow = true,
                    RedirectStandardInput = true, RedirectStandardError = true
                };
                Log.Info("arm: " + pipeline.Name + " | ffmpeg " + a);
                try { ff = Process.Start(psi); }
                catch { audio.Stop(); audio = null; throw; }
                Job.Assign(ff);
                lock (tail) tail.Clear();
                ff.ErrorDataReceived += delegate(object s, DataReceivedEventArgs e)
                {
                    if (e.Data == null) return;
                    lock (tail) { tail.AddLast(e.Data); if (tail.Count > 30) tail.RemoveFirst(); }
                };
                armedUtc = audioOrigin;
                ff.BeginErrorReadLine();
                lock (Markers) Markers.Clear();
                nextEntry = 0;
                segmentIndex.Clear(); indexOffset = 0;
                armedSize = GameWindowSize();
                sizeChangedTicks = 0; ticks = 0; blackChecked = ScreenMode; blackStage = 0; RestartWanted = false; notFullscreenTicks = 0; // in screen mode the cover is black on purpose
                masked = true;
                if (ScreenMode) { if (maskTimer == null) maskTimer = new Timer(_ => UpdateMask(), null, 0, 200); }
                return true;
            }
        }

        public string Tail() { lock (tail) return string.Join(" | ", tail.ToArray()); }

        // ---------- capture health ----------
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
        struct RECT { public int L, T, R, B; }

        System.Drawing.Size GameWindowSize() { bool i; return GameWindow(out i); }

        /// One process lookup per tick: the game window's client size (empty if minimized) and whether it is minimized.
        System.Drawing.Size GameWindow(out bool minimized)
        {
            minimized = false;
            try
            {
                foreach (var p in Process.GetProcessesByName(Path.GetFileNameWithoutExtension(cfg.GameExe)))
                {
                    var h = p.MainWindowHandle;
                    if (h == IntPtr.Zero) continue;
                    if (IsIconic(h)) { minimized = true; continue; }
                    RECT r;
                    if (GetClientRect(h, out r) && r.R > 0 && r.B > 0) return new System.Drawing.Size(r.R, r.B);
                }
            }
            catch { }
            return System.Drawing.Size.Empty;
        }

        /// Exclusive fullscreen can give black frames: look at one finished segment and say so plainly.
        // black can come out at level 16 tagged full range (GPU colour conversion), hence pix_th 0.10 rather than 0.06
        int blackStage;
        void CheckBlack(string seg, bool final)
        {
            ThreadPool.QueueUserWorkItem(_ =>
            {
                string o;
                Ff.Run(Ff.Ffmpeg, "-hide_banner -nostats -i \"" + seg + "\" -map 0:v -vf \"fps=2,scale=160:-2,blackdetect=d=3:pix_th=0.10\" -f null -", out o, 30000);
                var m = System.Text.RegularExpressions.Regex.Matches(o, @"black_duration:([\d\.]+)");
                double black = 0; foreach (System.Text.RegularExpressions.Match x in m) black += double.Parse(x.Groups[1].Value, CultureInfo.InvariantCulture);
                if (FakeBlack && !ScreenMode) black = 10;
                if (black >= 9 && !final) { blackStage = 2; return; }
                if (black < 9) { blackChecked = true; return; }
                {
                    Log.Info("capture looks black (" + black + " s of " + seg + ")" + (ScreenMode ? " in screen mode" : cfg.ScreenFallback ? ", switching to screen capture" : ", screen recording is off"));
                    if (ScreenMode)
                        Notify("Albion's picture is still coming through black. In Albion set Display Mode to Windowed Fullscreen.", true);
                    else if (!GameFillsScreen(GameWindowSize()))
                        Log.Info("black, but Albion is not fullscreen (loading or covered?): leaving capture as it is");
                    else if (cfg.ScreenFallback)
                    {
                        ScreenMode = true;
                        ResumeSession = InSession;
                        RestartWanted = true;
                        if (!toldScreen) { toldScreen = true; Notify("Albion is in exclusive fullscreen, so ZergVOD is recording the screen. Other windows are blacked out when you alt-tab.", false); }
                    }
                    else if (!toldScreen) { toldScreen = true; Notify("Albion's picture is black in exclusive fullscreen. Turn on \"Record the screen in exclusive fullscreen\" in Settings, or use Windowed Fullscreen.", true); }
                }
            });
        }

        /// Called every ~2 s. Returns false if ffmpeg died (caller decides whether to re-arm).
        public bool Tick()
        {
            lock (lk)
            {
                if (ff == null) return true;
                ticks++;
                if (InSession) CopyNewParts(ReadList());
                if (!blackChecked)
                {
                    // two separate 10 s stretches must both be black, so a long loading screen is not mistaken for it
                    var l = ReadList();
                    if (blackStage == 0 && l.Count >= 2) { blackStage = 1; CheckBlack(l[1].File, false); }
                    else if (blackStage == 2 && l.Count >= 4) { blackStage = 3; blackChecked = true; CheckBlack(l[3].File, true); }
                }
                // window size changed: keep going letterboxed; restart for the new size once no session is running
                // minimized longer than the audio buffer holds: restart capture once it is back (never mid-session)
                bool iconic;
                var sz = GameWindow(out iconic);
                if (iconic) minimizedTicks++;
                else { if (minimizedTicks >= 40 && !InSession) { Log.Info("game was minimized for a long time, restarting capture"); RestartWanted = true; } minimizedTicks = 0; }
                // only restart when the window got clearly bigger: a restart empties the clip buffer, while a smaller
                // window is simply recorded scaled to the old size with nothing lost (screen mode records the monitor, so skip)
                if (!ScreenMode && !sz.IsEmpty && !armedSize.IsEmpty && (sz.Width > armedSize.Width * 1.1 || sz.Height > armedSize.Height * 1.1)) sizeChangedTicks++;
                else sizeChangedTicks = 0;
                if (armedSize.IsEmpty && !sz.IsEmpty) armedSize = sz;
                if (sizeChangedTicks >= 3 && !InSession) { Log.Info("window resized to " + sz + ", restarting capture"); RestartWanted = true; }
                if (StressRestart) RestartWanted = true;
                // screen recording switched off in Settings: back to the window (never mid-session)
                if (ScreenMode && !cfg.ScreenFallback && Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") != "1" && !InSession) { ScreenMode = false; RestartWanted = true; Log.Info("screen recording turned off, back to window capture"); }
                if (ScreenMode && Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") != "1")
                {
                    if (!GameFillsScreen(sz)) notFullscreenTicks++; else notFullscreenTicks = 0;
                    if (notFullscreenTicks >= 3 && !InSession) { Log.Info("game is windowed again, back to window capture"); ScreenMode = false; RestartWanted = true; }
                }
                // disk guard: never fill the drive
                if (InSession && ticks % 5 == 0)
                {
                    long free = Ff.FreeBytes(cfg.ResolvedOutputDir);
                    if (free > 0 && free < (long)cfg.MinFreeGB << 30)
                    {
                        Log.Info("low disk space (" + (free >> 20) + " MB), stopping session");
                        StopSessionLocked();
                        Notify("Disk almost full: session recording stopped.", true);
                    }
                }
                if (!ff.HasExited) return true;
                LastError = "ffmpeg exited (" + ff.ExitCode + "): " + Tail();
                Log.Info(LastError);
                Cleanup();
                return false;
            }
        }

        void Cleanup()
        {
            if (InSession) { if (CopyNewParts(ReadList())) FinishSession(); else KeepInterruptedSession("Could not save the final segments."); }
            if (maskTimer != null) { maskTimer.Dispose(); maskTimer = null; }
            if (audio != null) { audio.Stop(); audio = null; }
            if (ff != null) { ff.Dispose(); ff = null; }
        }

        public void Disarm()
        {
            lock (lk)
            {
                if (ff == null) return;
                try
                {
                    ff.StandardInput.Write("q");
                    ff.StandardInput.Flush();
                    if (!ff.WaitForExit(8000)) ff.Kill();
                }
                catch { try { ff.Kill(); } catch { } }
                Cleanup();
                Log.Info("disarmed; ffmpeg said: " + Tail());
            }
        }

        List<SegEntry> ReadList()
        {
            // FFmpeg appends completed rows for our unlimited CSV list. Keep partial writes
            // for the next read and reset the index whenever this recorder is re-armed.
            try
            {
                using (var fs = new FileStream(listPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                {
                    if (fs.Length < indexOffset) { segmentIndex.Clear(); indexOffset = 0; }
                    if (fs.Length == indexOffset) return segmentIndex;
                    fs.Position = indexOffset;
                    using (var sr = new StreamReader(fs, Encoding.UTF8, false))
                    {
                        string tail = sr.ReadToEnd();
                        int last = tail.LastIndexOf('\n');
                        if (last < 0) return segmentIndex;
                        string rows = tail.Substring(0, last + 1);
                        foreach (string line in rows.Split('\n'))
                        {
                            var c = line.Trim().Split(',');
                            double start, end;
                            if (c.Length < 3 || !double.TryParse(c[c.Length - 2], NumberStyles.Float, CultureInfo.InvariantCulture, out start)
                                || !double.TryParse(c[c.Length - 1], NumberStyles.Float, CultureInfo.InvariantCulture, out end)) continue;
                            string file = string.Join(",", c, 0, c.Length - 2).Trim('"');
                            segmentIndex.Add(new SegEntry { File = Path.Combine(bufDir, file), Start = start, End = end });
                        }
                        indexOffset += Encoding.UTF8.GetByteCount(rows);
                    }
                }
            }
            catch (FileNotFoundException) { }
            catch (Exception e) { Log.Info("segment list: " + e.Message); }
            return segmentIndex;
        }
        SegEntry InProgress(List<SegEntry> done)
        {
            int idx = 0;
            if (done.Count > 0)
            {
                string n = Path.GetFileNameWithoutExtension(done[done.Count - 1].File);
                int last; int.TryParse(n.Substring(n.LastIndexOf('_') + 1), out last);
                idx = (last + 1) % wrap;
            }
            var f = Path.Combine(bufDir, "seg_" + idx.ToString("000") + ".ts");
            double start = done.Count > 0 ? done[done.Count - 1].End : 0;
            double dur = File.Exists(f) ? Ff.Duration(f) : 0;
            return new SegEntry { File = f, Start = start, End = start + Math.Max(0, dur - 0.3), Partial = true };
        }

        public void AddMarker()
        {
            lock (Markers) Markers.Add(new KeyValuePair<DateTime, string>(DateTime.UtcNow, "Marker " + (Markers.Count + 1)));
            if (InSession) SaveSessionState();
        }

        List<KeyValuePair<double, string>> MarkersBetween(double s0, double s1)
        {
            var r = new List<KeyValuePair<double, string>>();
            lock (Markers)
                foreach (var m in Markers)
                {
                    double t = StreamTime(m.Key);
                    if (t >= s0 && t <= s1) r.Add(new KeyValuePair<double, string>(t - s0, m.Value));
                }
            return r;
        }

        /// Stitches the last `seconds` of the ring into an MP4 (stream copy, no re-encode).
        public string SaveClip(int seconds)
        {
            double now;
            lock (lk) { if (ff == null) { LastError = "Not recording"; return null; } now = double.MaxValue; }
            return SaveRange(double.NaN, now, null, null, seconds);
        }

        /// Saves [from, to] of the ring (stream seconds) as a clip; `from` before the buffer starts is clamped.
        /// With `from` = NaN it takes the last `lastSeconds` instead (the clip hotkey).
        /// Returns the file, or null. `name` and `label` are optional (used by automatic kill/death clips).
        public string SaveRange(double from, double to, string name, string label) { return SaveRange(from, to, name, label, 0); }

        string SaveRange(double from, double to, string name, string label, int lastSeconds)
        {
            List<SegEntry> chosen; SegEntry cur;
            lock (lk)
            {
                if (ff == null) { LastError = "Not recording"; return null; }
                var done = ReadList();
                if (done.Count > wrap - 1) done = done.GetRange(done.Count - (wrap - 1), wrap - 1);
                cur = InProgress(done);
                var all = new List<SegEntry>(done);
                if (cur.End > cur.Start) all.Add(cur);
                if (all.Count == 0) { LastError = "Nothing recorded yet. Try again in a few seconds."; return null; }
                double end = Math.Min(to, all[all.Count - 1].End);
                double start = double.IsNaN(from) ? end - lastSeconds : from;
                start = Math.Max(start, all[0].Start);
                if (end - start < 1) { LastError = "That moment is too long ago to save"; return null; }
                chosen = all.Where(s => s.End > start && s.Start < end).ToList();
                from = start; to = end;
            }
            string staged = null;
            // copy the files out first: the ring keeps rotating underneath us
            string tmp = Path.Combine(bufDir, "clip_" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmp);
            try
            {
                var files = new List<string>();
                for (int i = 0; i < chosen.Count; i++)
                {
                    string dst = Path.Combine(tmp, "p" + i + ".ts");
                    CopyShared(chosen[i].File, dst);
                    files.Add(dst);
                }
                double ss = from - chosen[0].Start, len = to - from;
                var marks = MarkersBetween(from, to);
                if (label != null) marks.Add(new KeyValuePair<double, string>(Math.Max(0, len - cfg.HighlightPostSeconds), label));
                string meta = Path.Combine(tmp, "meta.txt");
                Ff.WriteChapters(meta, marks, len);

                string dir = Path.Combine(cfg.ResolvedOutputDir, "Clips");
                Directory.CreateDirectory(dir);
                string outp = Path.Combine(dir, (name ?? "Albion_" + UtcAt(from).ToLocalTime().ToString("yyyy-MM-dd_HH-mm-ss")) + ".mp4");
                staged = Path.Combine(dir, "." + Guid.NewGuid().ToString("N") + ".partial");
                string o;
                int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(ss) + " -t " + Ff.F(len) + " -i \"concat:" + string.Join("|", files.ToArray()) + "\" -i \"" + meta
                    + "\" -map 0:v -map 0:a -map_chapters 1 -c copy -bsf:a aac_adtstoasc" + Tag + Ff.TrackTitles() + " -movflags +faststart -f mp4 \"" + staged + "\"", out o, 60000);
                if (rc != 0) { LastError = "clip failed: " + o; Log.Info(LastError); return null; }
                outp = Ff.Publish(staged, outp);
                Log.Info("clip saved " + outp);
                LastSaved = outp;
                return outp;
            }
            finally { try { if (staged != null) File.Delete(staged); } catch { } try { Directory.Delete(tmp, true); } catch { } }
        }

        static void CopyShared(string src, string dst)
        {
            using (var i = new FileStream(src, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
            using (var o = new FileStream(dst, FileMode.Create)) i.CopyTo(o);
        }

        // ---------- session recording ----------
        public bool StartSession()
        {
            lock (lk)
            {
                if (ff == null || ff.HasExited || InSession) return false;
                long free = Ff.FreeBytes(cfg.ResolvedOutputDir);
                if (free > 0 && free < (long)cfg.MinFreeGB << 30) { Notify("Not enough free disk space to record a session.", true); return false; }

                sessionStartUtc = DateTime.UtcNow;
                sessionStartStream = StreamNow;
                partsDir = Path.Combine(cfg.ResolvedOutputDir, "Sessions", ".parts_" + DateTime.Now.ToString("yyyyMMdd_HHmmss") + "_" + Guid.NewGuid().ToString("N"));
                try { Directory.CreateDirectory(partsDir); }
                catch (Exception e) { Notify("Cannot start session: " + e.Message, true); return false; }
                parts.Clear();
                nextEntry = ReadList().Count;
                if (audio != null) audio.ResetTalk();
                SaveSessionState();
                InSession = true;
                Log.Info("session started");
                return true;
            }
        }

        bool CopyNewParts(List<SegEntry> list)
        {
            while (nextEntry < list.Count)
            {
                if (nextEntry <= list.Count - wrap)
                {
                    KeepInterruptedSession("A segment expired from the recording buffer.");
                    return false;
                }
                var entry = list[nextEntry];
                if (entry.End > sessionStartStream)
                {
                    string dst = Path.Combine(partsDir, "part_" + nextEntry.ToString("000000") + ".ts");
                    try
                    {
                        CopyShared(entry.File, dst + ".tmp");
                        File.Move(dst + ".tmp", dst);
                        parts.Add(new SegEntry { File = dst, Start = entry.Start, End = entry.End });
                    }
                    catch (Exception e) { Log.Info("session copy: " + e.Message); return false; }
                }
                nextEntry++;
            }
            return true;
        }

        void KeepInterruptedSession(string reason)
        {
            if (!InSession) return;
            InSession = false;
            Notify(reason + " Completed session parts are in " + partsDir, true);
        }
        /// What a crash would need to rebuild the session: start time, markers, talk spans.
        void SaveSessionState()
        {
            try
            {
                var st = new Dictionary<string, object>();
                st["armedUtc"] = armedUtc.ToString("o");
                lock (Markers) st["markers"] = Markers.Select(m => new Dictionary<string, object> { { "utc", m.Key.ToString("o") }, { "label", m.Value } }).ToList();
                File.WriteAllText(Path.Combine(partsDir, "state.json"), new System.Web.Script.Serialization.JavaScriptSerializer().Serialize(st));
            }
            catch { }
        }

        /// Stops the session: grabs the last partial segment too, then builds the MP4 in the background.
        public void StopSession() { lock (lk) StopSessionLocked(); }

        void StopSessionLocked()
        {
            if (!InSession) return;
            var completed = ReadList();
            if (!CopyNewParts(completed)) { KeepInterruptedSession("Could not save the final segments."); return; }
            if (ff != null)
            {
                var cur = InProgress(completed);
                if (cur.End > cur.Start && File.Exists(cur.File))
                {
                    string dst = Path.Combine(partsDir, "part_999999.ts");
                    try { CopyShared(cur.File, dst + ".tmp"); File.Move(dst + ".tmp", dst); }
                    catch (Exception e) { KeepInterruptedSession("Could not save the final segment: " + e.Message); return; }
                    parts.Add(new SegEntry { File = dst, Start = cur.Start, End = cur.End, Partial = true });
                }
            }
            FinishSession();
        }

        void FinishSession()
        {
            InSession = false;
            var myParts = new List<SegEntry>(parts);
            string dir = partsDir;
            double first = myParts.Count > 0 ? myParts[0].Start : 0;
            var marks = MarkersBetween(first, double.MaxValue);
            DateTime fileStartUtc = UtcAt(first);
            var talk = audio != null && cfg.FeatComms ? audio.TalkSpans().Select(t => new object[] { Math.Round(StreamTime(t.Start) - first, 1), Math.Round(StreamTime(t.End) - first, 1), t.Who }).Where(t => (double)t[1] > 0).ToList() : null;
            string tag = Tag;
            Interlocked.Increment(ref pendingBuilds);
            ThreadPool.QueueUserWorkItem(delegate
            {
                try
                {
                    string outp = Sessions.Build(cfg, myParts, dir, fileStartUtc, marks, talk, tag, Notify);
                    if (outp != null) { LastSaved = outp; AfterSession(outp); }
                }
                finally { Interlocked.Decrement(ref pendingBuilds); }
            });
        }

        public Action<string> AfterSession = delegate { };

        int pendingBuilds;
        public int PendingBuilds { get { return pendingBuilds; } }
        public void ResetEncoder() { lock (lk) pipeline = null; }
    }

    /// Turns session parts into one MP4 without needing twice the space, and recovers sessions after a crash.
    static class Sessions
    {
        /// Fragmented MP4: playable up to the last fragment even if building is interrupted.
        /// Each part is deleted as soon as ffmpeg has read past it, so the peak is about 1x the session, not 2x.
        public static string Build(Config cfg, List<SegEntry> parts, string dir, DateTime fileStartUtc, List<KeyValuePair<double, string>> marks, List<object[]> talk, string tag, Action<string, bool> notify)
        {
            try
            {
                if (parts.Count == 0) { notify("Session was empty", true); try { Directory.Delete(dir, true); } catch { } return null; }
                // timeline = stream time from the first part, gaps (game minimized) included
                double first = parts[0].Start;
                var ends = parts.Select(p => p.End - first).ToList();
                double total = ends[ends.Count - 1];
                string meta = Path.Combine(dir, "meta.txt");
                Ff.WriteChapters(meta, marks, total);
                string name = "Albion_" + fileStartUtc.ToLocalTime().ToString("yyyy-MM-dd_HH-mm-ss");
                string sessions = Path.GetDirectoryName(dir);
                string outp = Path.Combine(sessions, name + ".mp4");
                string building = Path.Combine(dir, "building.mp4"); // inside the parts folder, so a crash leaves it with the rest
                // InProgress measured a safe endpoint before the live segment was copied.
                // The copy can end inside a later AAC packet.
                bool partialTail = parts[parts.Count - 1].Partial;
                string durationLimit = partialTail ? " -t " + Ff.F(total) : "";
                var psi = new ProcessStartInfo(Ff.Ffmpeg, "-hide_banner -loglevel error -nostats -progress pipe:1 -y -f mpegts -i pipe:0 -i \"" + meta
                    + "\"" + durationLimit + " -map 0:v -map 0:a -map_chapters 1 -c copy -bsf:a aac_adtstoasc" + tag + Ff.TrackTitles() + " -movflags +frag_keyframe+empty_moov+default_base_moof \"" + building + "\"")
                { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true, RedirectStandardInput = true };
                var err = new StringBuilder();
                int deleted = 0;
                int rc;
                Exception feedError = null;
                using (var p = Process.Start(psi))
                {
                    Job.Assign(p);
                    try { p.PriorityClass = ProcessPriorityClass.BelowNormal; } catch { }
                    p.ErrorDataReceived += (s, e) => { if (e.Data != null) lock (err) err.AppendLine(e.Data); };
                    p.BeginErrorReadLine();
                    var feed = p.StandardInput.BaseStream;
                    var writer = new Thread(() =>
                    {
                        try
                        {
                            foreach (var part in parts)
                                using (var fs = new FileStream(part.File, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                                {
                                    try { fs.CopyTo(feed); }
                                    catch (IOException e)
                                    {
                                        // FFmpeg may finish at the requested endpoint before consuming the tail.
                                        int code = e.HResult & 0xffff;
                                        if (part != parts[parts.Count - 1] || !partialTail || (code != 109 && code != 232)) throw;
                                    }
                                }
                        }
                        catch (Exception e) { feedError = e; }
                        finally { try { feed.Close(); } catch { } }
                    }) { IsBackground = true };
                    writer.Start();
                    string line;
                    while ((line = p.StandardOutput.ReadLine()) != null)
                    {
                        long us;
                        if (!line.StartsWith("out_time_us=") || !long.TryParse(line.Substring(12), out us)) continue;
                        double t = us / 1e6;
                        while (deleted < parts.Count - 1 && ends[deleted] < t - 4)
                        {
                            try { File.Delete(parts[deleted].File); deleted++; } catch { break; } // still open: next time
                        }
                    }
                    p.WaitForExit();
                    writer.Join();
                    rc = p.ExitCode;
                }
                if (feedError != null || rc != 0 || !File.Exists(building))
                {
                    if (feedError != null) Log.Info("session feed: " + feedError.Message);
                    Log.Info("session build failed: " + err);
                    try { if (File.Exists(building) && new FileInfo(building).Length < 4096) File.Delete(building); } catch { } // a partial build is kept: recovery saves it as part 1
                    notify("Session save failed. Its parts are kept in " + dir, true);
                    return null;
                }
                outp = Ff.Publish(building, outp);
                var side = new Dictionary<string, object>();
                side["video"] = Path.GetFileName(outp);
                side["startUtc"] = fileStartUtc.ToString("o");
                side["durationSeconds"] = total;
                side["markers"] = marks.Select(m => new Dictionary<string, object> { { "t", m.Key }, { "label", m.Value } }).ToList();
                if (talk != null) side["talk"] = talk;
                side["activity"] = cfg.FeatActivities ? cfg.Activity : null;
                string sidecar = Path.Combine(sessions, Path.GetFileNameWithoutExtension(outp) + ".session.json");
                File.WriteAllText(sidecar, Json.Pretty(new System.Web.Script.Serialization.JavaScriptSerializer().Serialize(side)));
                try { Directory.Delete(dir, true); } catch { }
                Log.Info("session saved " + outp);
                notify("Session saved: " + Path.GetFileName(outp), false);
                return outp;
            }
            catch (Exception e) { Log.Info("session build: " + e); notify("Session save failed: " + e.Message, true); return null; }
        }

        /// After a crash or power loss: finish any session whose parts are still on disk.
        public static void Recover(Config cfg, Action<string, bool> notify, Action<string> after)
        {
            string root = Path.Combine(cfg.ResolvedOutputDir, "Sessions");
            if (!Directory.Exists(root)) return;
            foreach (var dir in Directory.GetDirectories(root, ".parts_*"))
            {
                try
                {
                    var files = Directory.GetFiles(dir, "part_*.ts").OrderBy(f => f).ToList();
                    string building = Path.Combine(dir, "building.mp4");
                    DateTime start;
                    if (!DateTime.TryParseExact(string.Join("_", Path.GetFileName(dir).Substring(7).Split('_').Take(2).ToArray()), "yyyyMMdd_HHmmss", CultureInfo.InvariantCulture, DateTimeStyles.AssumeLocal, out start)) start = Directory.GetCreationTime(dir);
                    var startUtc = start.ToUniversalTime();
                    string name = "Albion_" + start.ToString("yyyy-MM-dd_HH-mm-ss");
                    if (File.Exists(building) && new FileInfo(building).Length > 0)
                    {
                        // interrupted while building: what was built so far is a valid file; the rest becomes part 2
                        string p1 = Path.Combine(root, name + "_part1.mp4");
                        p1 = Ff.Publish(building, p1);
                        name += "_part2";
                        startUtc = startUtc.AddSeconds(Ff.Duration(p1));
                    }
                    if (files.Count == 0) { Directory.Delete(dir, true); continue; }
                    var parts = new List<SegEntry>();
                    double t = 0;
                    foreach (var f in files)
                    {
                        string o; double st, d;
                        Ff.Run(Ff.Ffprobe, "-v error -show_entries format=start_time,duration -of csv=p=0 \"" + f + "\"", out o, 15000);
                        var c = o.Trim().Split(',');
                        if (c.Length < 2 || !double.TryParse(c[1], NumberStyles.Float, CultureInfo.InvariantCulture, out d) || d <= 0) continue;
                        if (!double.TryParse(c[0], NumberStyles.Float, CultureInfo.InvariantCulture, out st)) st = t;
                        parts.Add(new SegEntry { File = f, Start = st, End = st + d }); t = st + d;
                    }
                    if (parts.Count != files.Count)
                    {
                        notify("Recovery found an unreadable segment. Session parts are kept in " + dir, true);
                        continue;
                    }
                    var marks = new List<KeyValuePair<double, string>>();
                    try
                    {
                        var st = Json.Parse(File.ReadAllText(Path.Combine(dir, "state.json")));
                        var ms = Json.Get(st, "markers") as System.Collections.IEnumerable;
                        if (ms != null) foreach (var m in ms)
                            {
                                DateTime u; if (DateTime.TryParse(Json.Str(m, "utc"), null, DateTimeStyles.RoundtripKind, out u)) marks.Add(new KeyValuePair<double, string>((u - startUtc).TotalSeconds, Json.Str(m, "label")));
                            }
                    }
                    catch { }
                    Log.Info("recovering session " + dir + " (" + parts.Count + " parts)");
                    string probe;
                    Ff.Run(Ff.Ffprobe, "-v error -select_streams v:0 -show_entries stream=codec_name -of default=nw=1:nk=1 \"" + parts[0].File + "\"", out probe, 15000);
                    string outp = Build(cfg, parts, dir, startUtc, marks, null, probe.Trim() == "hevc" ? " -tag:v hvc1" : "", notify);
                    if (outp != null) { notify("Recovered a session that was interrupted: " + Path.GetFileName(outp), false); after(outp); }
                }
                catch (Exception e) { Log.Info("recover " + dir + ": " + e.Message); }
            }
        }
    }
}

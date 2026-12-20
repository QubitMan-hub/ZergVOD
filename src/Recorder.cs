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
        public static bool TooOld;
        static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
        static readonly Dictionary<string, bool> gfxCapCache = new Dictionary<string, bool>(StringComparer.OrdinalIgnoreCase);

        static string GfxCachePath { get { return Path.Combine(Program.DataDir, "ffmpeg.cache"); } }

        static bool HasGfxCapture(string ffmpegExe)
        {
            lock (gfxCapCache)
            {
                bool ok;
                if (gfxCapCache.TryGetValue(ffmpegExe, out ok)) return ok;
            }
            string stamp = null;
            try
            {
                var fi = new FileInfo(ffmpegExe);
                stamp = fi.FullName + "|" + fi.Length + "|" + fi.LastWriteTimeUtc.Ticks;
                if (File.Exists(GfxCachePath))
                {
                    var parts = File.ReadAllText(GfxCachePath).Trim().Split('\t');
                    if (parts.Length == 2 && string.Equals(parts[0], stamp, StringComparison.OrdinalIgnoreCase))
                    {
                        bool cached = parts[1] == "1";
                        lock (gfxCapCache) gfxCapCache[ffmpegExe] = cached;
                        return cached;
                    }
                }
            }
            catch { }
            string o;
            int rc = Run(ffmpegExe, "-hide_banner -h filter=gfxcapture", out o, 8000, false);
            bool has = rc == 0 && o.IndexOf("window_exe", StringComparison.OrdinalIgnoreCase) >= 0;
            lock (gfxCapCache) gfxCapCache[ffmpegExe] = has;
            if (stamp != null) try { File.WriteAllText(GfxCachePath, stamp + "\t" + (has ? "1" : "0")); } catch { }
            if (!has) Log.Info("ffmpeg at " + ffmpegExe + " does not support gfxcapture (needs FFmpeg 8.1+)");
            return has;
        }

        public static bool Locate(Config cfg)
        {
            TooOld = false;
            var cands = new List<string>();
            if (!string.IsNullOrEmpty(cfg.FfmpegPath))
            {
                string p = Environment.ExpandEnvironmentVariables(cfg.FfmpegPath);
                cands.Add(Directory.Exists(p) ? Path.Combine(p, "ffmpeg.exe") : p);
            }
            cands.Add(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "ffmpeg.exe"));
            cands.Add(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "ffmpeg", "bin", "ffmpeg.exe"));
            cands.Add(Path.Combine(Program.DataDir, "ffmpeg", "bin", "ffmpeg.exe"));
            cands.Add(Path.Combine(Program.DataDir, "ffmpeg", "ffmpeg.exe"));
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
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            bool foundOld = false;
            foreach (var c in cands)
            {
                if (!File.Exists(c) || !seen.Add(c)) continue;
                string probe = Path.Combine(Path.GetDirectoryName(c), "ffprobe.exe");
                // winget "Links" are symlinks; resolve siblings through the real package folder if needed
                if (!File.Exists(probe)) continue;
                if (!HasGfxCapture(c)) { foundOld = true; continue; }
                Ffmpeg = c; Ffprobe = probe;
                return true;
            }
            Ffmpeg = Ffprobe = null;
            TooOld = foundOld;
            return false;
        }

        /// Direct fallback when winget is missing or fails: downloads the official Gyan.FFmpeg essentials zip
        /// into %LOCALAPPDATA%\ZergVOD\ffmpeg\bin and extracts only ffmpeg.exe + ffprobe.exe.
        public static bool DownloadOfficial(Config cfg, Action<string> progress)
        {
            const string url = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";
            string root = Path.Combine(Program.DataDir, "ffmpeg");
            string binDir = Path.Combine(root, "bin");
            string zipPath = Path.Combine(root, "download.zip");
            Directory.CreateDirectory(binDir);
            try
            {
                if (progress != null) progress("Downloading FFmpeg...");
                var req = Http.Request(cfg, url);
                req.Timeout = 120000; req.ReadWriteTimeout = 120000;
                using (var resp = req.GetResponse())
                using (var rs = resp.GetResponseStream())
                using (var fs = File.Create(zipPath))
                {
                    long total = resp.ContentLength, done = 0;
                    var buf = new byte[65536];
                    int lastPct = -1, n;
                    while ((n = rs.Read(buf, 0, buf.Length)) > 0)
                    {
                        fs.Write(buf, 0, n);
                        done += n;
                        if (total > 0 && progress != null)
                        {
                            int pct = (int)(done * 100 / total);
                            if (pct != lastPct) { lastPct = pct; progress("Downloading FFmpeg... " + pct + "%"); }
                        }
                    }
                }
                if (progress != null) progress("Extracting FFmpeg...");
                int extracted = 0;
                using (var fs = File.OpenRead(zipPath))
                using (var zip = new System.IO.Compression.ZipArchive(fs, System.IO.Compression.ZipArchiveMode.Read))
                {
                    foreach (var entry in zip.Entries)
                    {
                        string name = Path.GetFileName(entry.FullName);
                        if (!string.Equals(name, "ffmpeg.exe", StringComparison.OrdinalIgnoreCase)
                            && !string.Equals(name, "ffprobe.exe", StringComparison.OrdinalIgnoreCase)) continue;
                        string dst = Path.Combine(binDir, name);
                        string tmp = dst + ".tmp";
                        using (var es = entry.Open())
                        using (var os = File.Create(tmp)) es.CopyTo(os);
                        if (File.Exists(dst)) File.Delete(dst);
                        File.Move(tmp, dst);
                        extracted++;
                    }
                }
                Log.Info("ffmpeg direct install extracted " + extracted + " binaries into " + binDir);
                return extracted >= 2 && Locate(cfg);
            }
            catch (Exception e)
            {
                Log.Info("ffmpeg direct download failed: " + e.Message);
                return false;
            }
            finally { try { if (File.Exists(zipPath)) File.Delete(zipPath); } catch { } }
        }

        /// Runs a tool to completion, returns exit code; stdout/err collected.
        public static int Run(string exe, string args, out string output, int timeoutMs) { return Run(exe, args, out output, timeoutMs, true); }

        public static int Run(string exe, string args, out string output, int timeoutMs, bool belowNormal)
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
                Job.Assign(p);
                if (belowNormal) try { p.PriorityClass = ProcessPriorityClass.BelowNormal; } catch { }
                p.BeginOutputReadLine(); p.BeginErrorReadLine();
                if (!p.WaitForExit(timeoutMs)) { try { p.Kill(); } catch { } lock (sb) output = sb.ToString(); return -1; }
                p.WaitForExit();
                lock (sb) output = sb.ToString();
                return p.ExitCode;
            }
        }

        public static double Duration(string file)
        {
            if (string.IsNullOrEmpty(Ffprobe) || string.IsNullOrEmpty(file) || !File.Exists(file)) return 0;
            string o;
            Run(Ffprobe, "-v error -show_entries format=duration -of default=nw=1:nk=1 \"" + file + "\"", out o, 15000, false);
            double d;
            return double.TryParse(o.Trim(), NumberStyles.Float, Inv, out d) ? d : 0;
        }

        /// Returns how many seconds audio starts ahead of video in a segment (e.g. ~2.2 s on seg_000.ts during
        /// startup). Trimming this lead-in prevents MP4 players from freezing frame 0 for 2+ seconds at startup.
        public static double VideoLeadIn(string file)
        {
            if (string.IsNullOrEmpty(Ffprobe) || string.IsNullOrEmpty(file) || !File.Exists(file)) return 0;
            string o;
            Run(Ffprobe, "-v error -show_entries stream=codec_type,start_time -of csv=p=0 \"" + file + "\"", out o, 15000, false);
            double vStart = double.NaN, aStart = double.MaxValue;
            foreach (var raw in (o ?? "").Split('\n'))
            {
                var c = raw.Trim().Split(',');
                double t;
                if (c.Length < 2 || !double.TryParse(c[1], NumberStyles.Float, Inv, out t)) continue;
                if (c[0] == "video" && double.IsNaN(vStart)) vStart = t;
                else if (c[0] == "audio" && t < aStart) aStart = t;
            }
            if (double.IsNaN(vStart) || aStart == double.MaxValue) return 0;
            double lead = vStart - aStart;
            return lead > 0.12 && lead < 10.0 ? lead : 0;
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
                // -bf 0 keeps DTS == PTS for VFR gfxcapture + mpegts segments (zero-copy safe, zero DTS jitter);
                // 5 s GOP (-g Fps*5) cuts redundant IDR keyframes 2.5x without any visual quality loss.
                string cap = c == "h264" ? "40M" : "30M";
                string nvenc = "-c:v " + c + "_nvenc -preset p5 -tune hq -rc vbr -cq " + cq + " -b:v 0 -maxrate " + cap + " -bufsize 60M -spatial-aq 1 -bf 0";
                string qsv = "-c:v " + c + "_qsv -preset slow -global_quality " + (c == "av1" ? cq * 4 : cq) + " -bf 0";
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

        static bool? hevcPlayableCache;

        /// Whether Windows can play HEVC: the HEVC Video Extensions (either package name, including the
        /// device-manufacturer edition) are installed for this user or for all users. ZERGVOD_HEVC_PLAYABLE=1/0 overrides (tests).
        public static bool HevcPlayable()
        {
            string o = Environment.GetEnvironmentVariable("ZERGVOD_HEVC_PLAYABLE");
            if (o == "1") return true;
            if (o == "0") return false;
            if (hevcPlayableCache.HasValue) return hevcPlayableCache.Value;
            bool found = false;
            foreach (var path in new[] {
                @"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages" })
            {
                try
                {
                    using (var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(path))
                        if (k != null && k.GetSubKeyNames().Any(n => n.StartsWith("Microsoft.HEVCVideoExtension", StringComparison.OrdinalIgnoreCase))) { found = true; break; }
                }
                catch { }
            }
            if (!found)
            {
                try
                {
                    using (var k = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications"))
                        if (k != null && k.GetSubKeyNames().Any(n => n.StartsWith("Microsoft.HEVCVideoExtension", StringComparison.OrdinalIgnoreCase))) found = true;
                }
                catch { }
            }
            hevcPlayableCache = found;
            return found;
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
        static readonly object cacheLock = new object();

        static string[] ReadCacheLines()
        {
            lock (cacheLock)
            {
                try { return File.Exists(CachePath) ? File.ReadAllLines(CachePath) : new string[0]; }
                catch { return new string[0]; }
            }
        }

        static void WriteCacheEntry(string key, string value)
        {
            lock (cacheLock)
            {
                try
                {
                    var keep = File.Exists(CachePath) ? File.ReadAllLines(CachePath).Where(l => !l.StartsWith(key + "|") && l.Contains("|")).ToList() : new List<string>();
                    keep.Add(key + "|" + value);
                    string tmp = CachePath + ".tmp";
                    File.WriteAllLines(tmp, keep);
                    if (File.Exists(CachePath)) { try { File.Replace(tmp, CachePath, null); } catch { File.Copy(tmp, CachePath, true); try { File.Delete(tmp); } catch { } } }
                    else File.Move(tmp, CachePath);
                }
                catch { }
            }
        }

        /// Picks the first pipeline that really encodes on this PC (tested against a short desktop capture).
        public static Pipeline PickEncoder(Config cfg, bool forceProbe)
        {
            var all = Candidates(cfg);
            string want = (cfg.Encoder ?? "auto").Trim().ToLowerInvariant();
            if (want != "auto" && want.Length > 0) all = all.Where(p => p.Name.Contains("-" + want)).ToList();
            string key = CacheKey(cfg, want);
            if (!forceProbe)
            {
                var cached = ReadCacheLines();
                // cache line: <codec setting>|<pipeline>; a pipeline that failed for HEVC stays failed
                foreach (var line in cached)
                {
                    var kv = line.Split('|');
                    if (kv.Length == 2 && kv[0] == key)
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
                // -frames:v 1: WGC always emits the initial frame immediately even on a completely static desktop,
                // preventing 20s false timeouts that would downgrade a zero-copy GPU encoder.
                int rc = Run(Ffmpeg, "-hide_banner -loglevel error -filter_complex \"" + chain + "\" -frames:v 1 " + p.Encoder + " -fps_mode:v vfr -f null -", out o, 20000);
                // Retry zero-copy GPU pipelines once after a short pause so a transient desktop/WGC glitch never
                // permanently downgrades a user from ~5% GPU CPU to ~14% hwdownload CPU.
                if (rc != 0 && p.Name.EndsWith("-zerocopy"))
                {
                    Thread.Sleep(250);
                    rc = Run(Ffmpeg, "-hide_banner -loglevel error -filter_complex \"" + chain + "\" -frames:v 1 " + p.Encoder + " -fps_mode:v vfr -f null -", out o, 20000);
                }
                Log.Info("encoder probe " + p.Name + ": " + (rc == 0 ? "ok" : "fail " + o.Trim().Replace(Environment.NewLine, " | ")));
                if (rc == 0)
                {
                    if (!forceProbe) WriteCacheEntry(key, p.Name);
                    else if (!File.Exists(CachePath)) WriteCacheEntry(key, p.Name);
                    return p;
                }
            }
            return null;
        }

        /// The codec a pipeline produces: "h264", "hevc" or "av1".
        public static string CodecOf(Pipeline p) { return p == null ? "h264" : p.Name.Split('-')[0]; }

        /// The encoder family of a pipeline: "nvenc", "qsv", "amf", "mf" or "x264".
        public static string EncoderFamily(Pipeline p)
        {
            if (p == null || string.IsNullOrEmpty(p.Name)) return "x264";
            var parts = p.Name.Split('-');
            return parts.Length > 1 ? parts[1] : parts[0];
        }

        /// Human-friendly label for a pipeline name like "h264-qsv-zerocopy".
        public static string FriendlyName(string name)
        {
            if (string.IsNullOrEmpty(name) || name == "?") return "?";
            var parts = name.Split('-');
            string cod = parts.Length > 1 ? parts[0].ToLowerInvariant() : "";
            string enc = parts.Length > 1 ? parts[1].ToLowerInvariant() : parts[0].ToLowerInvariant();
            string label = enc == "qsv" ? "Intel Quick Sync"
                : enc == "nvenc" ? "NVIDIA NVENC"
                : enc == "amf" ? "AMD AMF"
                : enc == "mf" ? "Media Foundation"
                : enc == "x264" ? "CPU (x264)"
                : name;
            string codLabel = cod == "hevc" ? "HEVC" : cod == "av1" ? "AV1" : cod == "h264" ? "H.264" : "";
            return codLabel.Length > 0 && enc != "x264" ? label + " · " + codLabel : label;
        }

        /// Whether a zero-copy GPU pipeline can switch between live capture and a GPU-resident black frame
        /// via streamselect@mask without downloading frames to the CPU. Probed once and cached in encoder.txt.
        public static bool SupportsGpuScreenMask(Pipeline p)
        {
            if (p == null || !p.Name.EndsWith("-zerocopy")) return false;
            string key = "screenmask/" + p.Name;
            foreach (var line in ReadCacheLines())
            {
                var kv = line.Split('|');
                if (kv.Length == 2 && kv[0] == key) return kv[1] == "1";
            }
            string map = p.Chain.Length > 0 ? "," + p.Chain : "";
            string fc = "gfxcapture=monitor_idx=0:max_framerate=30:width=640:height=360:resize_mode=scale_aspect" + map + ",settb=1/10000[live];"
                + "color=c=black:s=640x360:r=30,trim=end_frame=1,format=bgra,hwupload" + map + ",loop=loop=-1:size=1:start=0,setpts=N/30/TB,settb=1/10000[blk];"
                + "[live][blk]streamselect@mask=inputs=2:map=1,sendcmd=c='0.05 streamselect@mask map 0; 0.15 streamselect@mask map 1'[v]";
            string o;
            int rc = Run(Ffmpeg, "-hide_banner -loglevel error -init_hw_device d3d11va=d3d -filter_hw_device d3d -filter_complex \"" + fc + "\" -map [v] -frames:v 8 " + p.Encoder + " -fps_mode:v vfr -f null -", out o, 20000);
            bool ok = rc == 0;
            Log.Info("screen mask probe " + p.Name + ": " + (ok ? "gpu zero-copy ok" : "fallback to cpu (" + o.Trim().Replace(Environment.NewLine, " | ") + ")"));
            SaveGpuScreenMask(p, ok);
            return ok;
        }

        public static void SaveGpuScreenMask(Pipeline p, bool ok)
        {
            if (p == null) return;
            WriteCacheEntry("screenmask/" + p.Name, ok ? "1" : "0");
        }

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

        public static string TrackTitles() { return TrackTitles(AudioEngine.TrackNames); }
        public static string TrackTitles(string[] names)
        {
            var sb = new StringBuilder();
            if (names == null) return "";
            for (int i = 0; i < names.Length; i++)
                sb.Append(" -metadata:s:a:" + i + " title=\"" + names[i] + "\" -metadata:s:a:" + i + " handler_name=\"" + names[i] + "\"");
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

    class SegEntry { public string File; public byte[] Data; public double Start, End; public bool Partial; }

    /// In-RAM circular MPEG-TS replay buffer: reads ffmpeg's stdout (pipe:1) and splits cleanly on PAT/keyframe
    /// boundaries (~5 s chunks). Keeps the last N seconds in bounded RAM with ZERO SSD writes while buffering.
    class RamRing
    {
        readonly object gate = new object();
        readonly List<SegEntry> done = new List<SegEntry>();
        readonly double segSeconds, keepSeconds;
        readonly long maxBytes;
        readonly DateTime originUtc;
        MemoryStream cur = new MemoryStream(1 << 20);
        double curStart;
        long totalBytes, lastPatOffset = -1;
        int baseIndex;
        volatile bool stopped;
        Thread reader;

        public RamRing(double segSeconds, double keepSeconds, long maxBytes, DateTime originUtc)
        {
            this.segSeconds = Math.Max(3.0, segSeconds);
            this.keepSeconds = Math.Max(15.0, keepSeconds);
            this.maxBytes = Math.Max(32L << 20, maxBytes);
            this.originUtc = originUtc;
        }

        public long CurrentBytes { get { lock (gate) return totalBytes + cur.Length; } }

        public void Start(Stream stdout)
        {
            reader = new Thread(() => Pump(stdout)) { IsBackground = true, Name = "ram-ring" };
            reader.Start();
        }

        /// Waits for the reader thread to finish draining stdout after ffmpeg exits, keeping flushed segments readable.
        public void Drain()
        {
            try { if (reader != null && reader.IsAlive) reader.Join(2000); } catch { }
        }

        public void Stop()
        {
            stopped = true;
            try { if (reader != null && reader.IsAlive) reader.Join(1500); } catch { }
            lock (gate) { done.Clear(); cur.SetLength(0); totalBytes = 0; lastPatOffset = -1; }
        }

        double NowSec() { return Math.Max(0, (DateTime.UtcNow - originUtc).TotalSeconds); }

        void Pump(Stream s)
        {
            var buf = new byte[128 * 1024];
            var carry = new byte[188];
            int carryLen = 0;
            bool firstPacket = true;
            try
            {
                while (!stopped)
                {
                    int n = s.Read(buf, 0, buf.Length);
                    if (n <= 0) break;
                    int pos = 0;
                    // Assemble complete 188-byte MPEG-TS packets, syncing on 0x47.
                    while (pos < n)
                    {
                        if (carryLen > 0)
                        {
                            int need = 188 - carryLen;
                            int take = Math.Min(need, n - pos);
                            Buffer.BlockCopy(buf, pos, carry, carryLen, take);
                            carryLen += take; pos += take;
                            if (carryLen == 188)
                            {
                                if (carry[0] == 0x47) ProcessPacket(carry, 0, ref firstPacket);
                                carryLen = 0;
                            }
                            continue;
                        }
                        if (buf[pos] != 0x47)
                        {
                            pos++;
                            continue;
                        }
                        if (n - pos < 188)
                        {
                            carryLen = n - pos;
                            Buffer.BlockCopy(buf, pos, carry, 0, carryLen);
                            pos = n;
                            break;
                        }
                        ProcessPacket(buf, pos, ref firstPacket);
                        pos += 188;
                    }
                }
            }
            catch (Exception e) { if (!stopped) Log.Info("ram-ring: " + e.Message); }
            finally
            {
                lock (gate)
                {
                    if (cur.Length >= 188) FlushLocked(NowSec());
                }
            }
        }

        void ProcessPacket(byte[] pkt, int off, ref bool firstPacket)
        {
            int pid = ((pkt[off + 1] & 0x1F) << 8) | pkt[off + 2];
            bool pusi = (pkt[off + 1] & 0x40) != 0;
            // FFmpeg mpegts maps the first stream (-map [v]) to PID 0x0100 and sets the Adaptation Field
            // Random Access Indicator (bit 0x40 of byte 5) on every IDR keyframe, immediately after PAT+PMT.
            bool isVideoKey = pid == 0x0100 && pusi && (pkt[off + 3] & 0x20) != 0 && pkt[off + 4] >= 1 && (pkt[off + 5] & 0x40) != 0;
            double now = NowSec();
            lock (gate)
            {
                if (firstPacket) { curStart = now; firstPacket = false; }
                if (pid == 0 && pusi)
                {
                    // Fallback cap when minimized (no video keyframes arriving): still bound chunk length cleanly.
                    if (cur.Length >= 188 && (now - curStart) >= segSeconds * 3.0)
                    {
                        FlushLocked(now);
                        curStart = now;
                    }
                    lastPatOffset = cur.Length;
                }
                else if (isVideoKey && (now - curStart) >= segSeconds && lastPatOffset > 0 && lastPatOffset <= cur.Length)
                {
                    // Split right BEFORE the PAT+PMT that preceded this IDR keyframe so every chunk starts cleanly on PAT+PMT+IDR.
                    FlushPrefixLocked(lastPatOffset, now);
                    lastPatOffset = 0;
                    curStart = now;
                }
                cur.Write(pkt, off, 188);
            }
        }

        void FlushPrefixLocked(long prefixBytes, double endSec)
        {
            int split = (int)(prefixBytes - (prefixBytes % 188));
            int total = (int)cur.Length;
            if (split < 188 || split > total) return;
            var raw = cur.GetBuffer();
            var data = new byte[split];
            Buffer.BlockCopy(raw, 0, data, 0, split);
            int rem = total - split;
            if (rem > 0) Buffer.BlockCopy(raw, split, raw, 0, rem);
            cur.SetLength(rem);
            PushCompletedLocked(data, endSec);
        }

        void FlushLocked(double endSec)
        {
            byte[] data = cur.ToArray();
            cur.SetLength(0);
            lastPatOffset = -1;
            if (data.Length < 188) return;
            PushCompletedLocked(data, endSec);
        }

        void PushCompletedLocked(byte[] data, double endSec)
        {
            double st = curStart;
            double en = Math.Max(st + 0.25, endSec);
            done.Add(new SegEntry { Data = data, Start = st, End = en });
            totalBytes += data.Length;
            while (done.Count > 1 && (totalBytes > maxBytes || (en - done[0].Start) > keepSeconds))
            {
                totalBytes -= done[0].Data.Length;
                done.RemoveAt(0);
                baseIndex++;
            }
        }

        public int TotalCount { get { lock (gate) return baseIndex + done.Count; } }
        public int BaseIndex { get { lock (gate) return baseIndex; } }

        public List<SegEntry> SnapshotCompleted()
        {
            lock (gate) return new List<SegEntry>(done);
        }

        /// Atomically snapshots all remaining completed chunks from `fromGlobalIdx` plus the live in-progress tail
        /// under a single lock so StopSession can never lose a chunk that flushes between CopyNewParts and InProgress.
        public void SnapshotTail(int fromGlobalIdx, out List<SegEntry> completed, out int nextGlobalIdx, out SegEntry inProgress)
        {
            lock (gate)
            {
                completed = new List<SegEntry>();
                int start = Math.Max(fromGlobalIdx, baseIndex);
                int total = baseIndex + done.Count;
                for (int gi = start; gi < total; gi++)
                    completed.Add(done[gi - baseIndex]);
                nextGlobalIdx = total;
                int aligned = (int)(cur.Length - (cur.Length % 188));
                if (aligned < 188) inProgress = new SegEntry { Start = curStart, End = curStart, Partial = true };
                else
                {
                    var data = new byte[aligned];
                    Buffer.BlockCopy(cur.GetBuffer(), 0, data, 0, aligned);
                    double end = Math.Max(curStart, NowSec() - 0.15);
                    inProgress = new SegEntry { Data = data, Start = curStart, End = end, Partial = true };
                }
            }
        }

        public SegEntry SnapshotInProgress()
        {
            lock (gate)
            {
                int aligned = (int)(cur.Length - (cur.Length % 188));
                if (aligned < 188) return new SegEntry { Start = curStart, End = curStart, Partial = true };
                var data = new byte[aligned];
                Buffer.BlockCopy(cur.GetBuffer(), 0, data, 0, aligned);
                double end = Math.Max(curStart, NowSec() - 0.15);
                return new SegEntry { Data = data, Start = curStart, End = end, Partial = true };
            }
        }

        public bool TryGetAtGlobalIndex(int globalIdx, out SegEntry entry)
        {
            lock (gate)
            {
                int local = globalIdx - baseIndex;
                if (local < 0 || local >= done.Count) { entry = null; return false; }
                entry = done[local];
                return true;
            }
        }
    }

    class Recorder
    {
        readonly Config cfg;
        Process ff;
        AudioEngine audio;
        Pipeline pipeline;
        RamRing ramRing;
        bool useRam;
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
        int sizeChangedTicks, ticks, minimizedTicks, armGen;
        long ffPeakWs;
        bool blackChecked;
        public bool RestartWanted { get; private set; }
        /// Set when a restart should carry on the session that was running (switching to screen capture).
        public bool ResumeSession;
        /// Recording the monitor instead of the window (exclusive fullscreen). Lasts until ZergVOD exits
        /// or Albion stops covering the screen.
        static bool toldScreen; // say it once per run, quietly
        public static bool ScreenMode = Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") == "1";
        static string ScreenModePath { get { return Path.Combine(Program.DataDir, "screenmode.txt"); } }
        static bool LoadRememberedScreenMode()
        {
            try { return File.Exists(ScreenModePath) && File.ReadAllText(ScreenModePath).Trim() == "1"; }
            catch { return false; }
        }
        static void SaveRememberedScreenMode(bool on)
        {
            if (FakeBlack || StressRestart || Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") == "1") return;
            try
            {
                if (on) File.WriteAllText(ScreenModePath, "1");
                else if (File.Exists(ScreenModePath)) File.Delete(ScreenModePath);
            }
            catch { }
        }
        Timer maskTimer;
        volatile bool masked;
        bool gpuMask, gpuMaskBlocked; // gpuMask: zero-copy GPU streamselect@mask; gpuMaskBlocked: runtime fallback if driver rejects live capture
        IntPtr lastFgHwnd;
        bool lastFgGame;
        int notFullscreenTicks;
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr h, out int pid);
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr h, uint flags);
        [System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern bool GetMonitorInfo(IntPtr hMon, ref MONITORINFOEX mi);
        [System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern bool EnumDisplaySettings(string deviceName, int modeNum, ref DEVMODE dm);
        delegate bool EnumWinProc(IntPtr h, IntPtr l);
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool EnumWindows(EnumWinProc cb, IntPtr l);
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
        [System.Runtime.InteropServices.DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int attr, out int val, int size);
        [System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern int GetClassName(IntPtr h, StringBuilder sb, int n);
        [System.Runtime.InteropServices.DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
        [System.Runtime.InteropServices.DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
        [System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern bool QueryFullProcessImageName(IntPtr hProc, int flags, StringBuilder exeName, ref int size);

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        struct MONITORINFOEX
        {
            public int cbSize;
            public RECT rcMonitor, rcWork;
            public uint dwFlags;
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.ByValTStr, SizeConst = 32)]
            public string szDevice;
        }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        struct DEVMODE
        {
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.ByValTStr, SizeConst = 32)]
            public string dmDeviceName;
            public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
            public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput;
            public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
            [System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.ByValTStr, SizeConst = 32)]
            public string dmFormName;
            public short dmLogPixels;
            public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
            public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight;
        }

        /// Resolves a PID's exe filename using PROCESS_QUERY_LIMITED_INFORMATION (permitted under BattlEye/EAC
        /// and across UIPI for elevated games), falling back to a Toolhelp snapshot with zero OpenProcess calls.
        static string ProcessExeName(int pid)
        {
            if (pid <= 0) return null;
            IntPtr h = OpenProcess(0x1000 /* PROCESS_QUERY_LIMITED_INFORMATION */, false, pid);
            if (h != IntPtr.Zero)
            {
                try
                {
                    var sb = new StringBuilder(260);
                    int sz = sb.Capacity;
                    if (QueryFullProcessImageName(h, 0, sb, ref sz) && sz > 0)
                        return Path.GetFileName(sb.ToString());
                }
                finally { CloseHandle(h); }
            }
            return ProcessScan.GetExeName(pid);
        }

        /// True when Albion is currently the foreground window. Caches the last HWND so steady-state polls
        /// do zero allocations and zero process lookups.
        bool IsGameForeground()
        {
            IntPtr hwnd = GetForegroundWindow();
            if (hwnd == IntPtr.Zero) { lastFgHwnd = IntPtr.Zero; lastFgGame = false; return false; }
            if (hwnd == lastFgHwnd) return lastFgGame;
            int pid; GetWindowThreadProcessId(hwnd, out pid);
            string exeName = ProcessExeName(pid);
            bool front = ProcessScan.Matches(exeName, cfg.GameExe);
            lastFgHwnd = hwnd;
            lastFgGame = front;
            return front;
        }

        /// Finds the real visible game window HWND (ignoring 0x0 Win11 UAC/IME/overlay helper windows such as
        /// UAC_InputIndicatorOverlayWnd that cause gfxcapture window_exe to fail with 0x80070057).
        /// Works identically for Albion on Steam, Native Client, and Epic Games.
        IntPtr FindGameWindow(out System.Drawing.Size clientSize, out bool minimized)
        {
            clientSize = System.Drawing.Size.Empty;
            minimized = false;
            var pids = ProcessScan.FindMatchingPids(cfg.GameExe);
            if (pids.Count == 0) return IntPtr.Zero;
            IntPtr best = IntPtr.Zero;
            long bestScore = -1;
            System.Drawing.Size bestSz = System.Drawing.Size.Empty;
            bool anyMinimized = false;
            var cls = new StringBuilder(64);
            EnumWindows((h, l) =>
            {
                if (!IsWindowVisible(h)) return true;
                int pid; GetWindowThreadProcessId(h, out pid);
                if (!pids.Contains(pid)) return true;
                if (IsIconic(h)) { anyMinimized = true; return true; }
                int cloaked = 0;
                if (DwmGetWindowAttribute(h, 14 /* DWMWA_CLOAKED */, out cloaked, 4) == 0 && cloaked != 0) return true;
                RECT r;
                if (!GetClientRect(h, out r) || r.R < 64 || r.B < 64) return true;
                cls.Length = 0; GetClassName(h, cls, cls.Capacity);
                string c = cls.ToString();
                // Prefer Albion's Unity render window (Steam / Native / Epic); otherwise pick the largest visible window.
                long area = (long)r.R * r.B;
                long score = c == "UnityWndClass" ? area + (1L << 40) : area;
                if (score > bestScore)
                {
                    bestScore = score;
                    best = h;
                    bestSz = new System.Drawing.Size(r.R, r.B);
                }
                return true;
            }, IntPtr.Zero);
            clientSize = bestSz;
            minimized = best == IntPtr.Zero && anyMinimized;
            return best;
        }

        readonly object maskLock = new object();
        int maskBusy, copyRunning, lowDiskStopping;

        /// Screen mode only: cover the picture whenever Albion is not the window in front, so alt-tabbed
        /// windows are masked within ~50 ms of a focus change without blocking on segment copies.
        void UpdateMask()
        {
            if (Interlocked.CompareExchange(ref maskBusy, 1, 0) != 0) return;
            try
            {
                var p = ff;
                if (p == null || !ScreenMode) return;
                bool want = !IsGameForeground();
                if (want == masked) return;
                lock (maskLock)
                {
                    if (ff != p || p.HasExited || want == masked) return;
                    string cmd = gpuMask
                        ? "cstreamselect@mask -1 map " + (want ? "1" : "0") + "\n"
                        : "cdrawbox@mask -1 enable " + (want ? "1" : "0") + "\n";
                    p.StandardInput.Write(cmd);
                    p.StandardInput.Flush();
                    masked = want;
                }
            }
            catch { }
            finally { Interlocked.Exchange(ref maskBusy, 0); }
        }

        const int MaxSide = 4096;
        /// Computes even capture dimensions <= MaxSide preserving aspect ratio.
        internal static System.Drawing.Size FitDimensions(System.Drawing.Size s)
        {
            if (s.IsEmpty || s.Width < 2 || s.Height < 2) return System.Drawing.Size.Empty;
            int w = s.Width, h = s.Height;
            if (w > MaxSide || h > MaxSide)
            {
                double k = Math.Min(MaxSide / (double)w, MaxSide / (double)h);
                w = (int)(w * k);
                h = (int)(h * k);
            }
            return new System.Drawing.Size(w & ~1, h & ~1);
        }

        /// gfxcapture size options: native size rounded to even dimensions, or scaled to fit MaxSide.
        static string FitSize(System.Drawing.Size s)
        {
            if (s.IsEmpty || (s.Width <= MaxSide && s.Height <= MaxSide)) return ":width=-2:height=-2";
            var f = FitDimensions(s);
            Log.Info("capture " + s.Width + "x" + s.Height + " is larger than " + MaxSide + ", recording at " + f.Width + "x" + f.Height);
            return ":width=" + f.Width + ":height=" + f.Height;
        }

        static System.Drawing.Size PhysicalMonitorSize(string deviceName)
        {
            try
            {
                var dm = new DEVMODE { dmSize = (short)System.Runtime.InteropServices.Marshal.SizeOf(typeof(DEVMODE)) };
                if (EnumDisplaySettings(deviceName, -1 /* ENUM_CURRENT_SETTINGS */, ref dm) && dm.dmPelsWidth > 0 && dm.dmPelsHeight > 0)
                    return new System.Drawing.Size(dm.dmPelsWidth, dm.dmPelsHeight);
            }
            catch { }
            return System.Drawing.Size.Empty;
        }

        System.Drawing.Size ScreenSizeOfGame()
        {
            System.Drawing.Size sz; bool min;
            return ScreenSizeOfWindow(FindGameWindow(out sz, out min));
        }

        static System.Drawing.Size ScreenSizeOfWindow(IntPtr h)
        {
            try
            {
                if (h != IntPtr.Zero)
                {
                    IntPtr mon = MonitorFromWindow(h, 2 /* MONITOR_DEFAULTTONEAREST */);
                    if (mon != IntPtr.Zero)
                    {
                        var mi = new MONITORINFOEX { cbSize = System.Runtime.InteropServices.Marshal.SizeOf(typeof(MONITORINFOEX)) };
                        if (GetMonitorInfo(mon, ref mi))
                        {
                            var phys = PhysicalMonitorSize(mi.szDevice);
                            if (!phys.IsEmpty) return phys;
                        }
                    }
                    return System.Windows.Forms.Screen.FromHandle(h).Bounds.Size;
                }
            }
            catch { }
            var primary = PhysicalMonitorSize(null);
            return !primary.IsEmpty ? primary : System.Windows.Forms.Screen.PrimaryScreen.Bounds.Size;
        }

        /// True when the game window fills its whole monitor (fullscreen of either kind).
        bool GameFillsScreen(System.Drawing.Size client) { System.Drawing.Size sz; bool min; return GameFillsScreen(FindGameWindow(out sz, out min), client); }
        bool GameFillsScreen(IntPtr h, System.Drawing.Size client)
        {
            if (client.IsEmpty) return true; // minimized: no evidence either way
            var mon = ScreenSizeOfWindow(h);
            if (!mon.IsEmpty && mon.Width == client.Width && mon.Height == client.Height) return true;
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
            string epoch = (origin - new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc)).TotalSeconds.ToString("0.######", CultureInfo.InvariantCulture);
            return ",select='gte(t,0.25)',setpts='if(eq(N,0),(time(0)-" + epoch + ")/TB,PREV_OUTPTS+PTS-PREV_INPTS)'";
        }
        public bool Arm()
        {
            lock (lk)
            {
                if (ff != null) return true;
                if (Ff.Ffmpeg == null && !Ff.Locate(cfg))
                {
                    LastError = Ff.TooOld ? "Your FFmpeg is too old (needs FFmpeg 8.1+ with gfxcapture). Click Install FFmpeg in Settings." : "FFmpeg not found";
                    return false;
                }
                if (pipeline == null) pipeline = Ff.PickEncoder(cfg, false);
                if (pipeline == null) { LastError = "No working video encoder"; return false; }
                Fps = EffectiveFps(cfg, pipeline);

                bufDir = cfg.ResolvedBufferDir;
                useRam = cfg.RamBuffer && cfg.RingSeconds <= 300;
                if (!useRam)
                {
                    Directory.CreateDirectory(bufDir);
                    foreach (var f in Directory.GetFiles(bufDir)) { try { File.Delete(f); } catch { } }
                }
                listPath = Path.Combine(bufDir, "segments.csv");
                int seg = Math.Max(2, cfg.SegmentSeconds);
                wrap = (int)Math.Ceiling(cfg.RingSeconds / (double)seg) + 3;

                // Resolve the real visible game window HWND directly so gfxcapture never accidentally grabs a
                // 0x0 Win11 UAC/IME/overlay helper window (e.g. UAC_InputIndicatorOverlayWnd) or BattlEye launcher.
                System.Drawing.Size winSz; bool winMin;
                IntPtr gameHwnd = FindGameWindow(out winSz, out winMin);
                // If exclusive fullscreen was previously detected on this PC and Albion currently fills the screen,
                // start directly in GPU zero-copy screen mode from second 0 (no 40 s black-frame wait).
                if (!ScreenMode && cfg.ScreenFallback && !FakeBlack && !StressRestart
                    && Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") != "1"
                    && LoadRememberedScreenMode() && !winSz.IsEmpty && GameFillsScreen(winSz))
                {
                    ScreenMode = true;
                    Log.Info("remembered exclusive fullscreen on this PC: starting directly in screen mode");
                }
                string exe = string.IsNullOrEmpty(cfg.CaptureWindowExe)
                    ? "(?i)^(" + string.Join("|", cfg.GameExe.Split(';').Select(x => System.Text.RegularExpressions.Regex.Escape(x.Trim()).Replace("\\*", ".*").Replace("\\?", ".")).Where(x => x.Length > 0).ToArray()) + ")$"
                    : cfg.CaptureWindowExe;
                string winTarget = gameHwnd != IntPtr.Zero
                    ? "hwnd=" + ((ulong)gameHwnd.ToInt64()).ToString(CultureInfo.InvariantCulture)
                    : "window_exe=" + exe;
                string monTarget = "monitor_idx=0";
                if (gameHwnd != IntPtr.Zero)
                {
                    IntPtr hmon = MonitorFromWindow(gameHwnd, 2 /* MONITOR_DEFAULTTONEAREST */);
                    if (hmon != IntPtr.Zero) monTarget = "hmonitor=" + ((ulong)hmon.ToInt64()).ToString(CultureInfo.InvariantCulture);
                }
                // scale_aspect: if the window is resized mid-recording the stream keeps its size (letterboxed) instead of breaking
                // very wide or very large screens: hardware H.264 stops at 4096 pixels, so record those scaled to fit
                // (5120x1440 becomes 4096x1152) instead of failing; everything up to 4K is recorded at full size
                string preArgs = "";
                string video;
                lastFgHwnd = IntPtr.Zero;
                bool initMasked = ScreenMode && !IsGameForeground();
                gpuMask = false;
                if (ScreenMode)
                {
                    // exclusive fullscreen hands window capture a black picture: record the monitor Albion is on instead,
                    // switching to a black frame whenever Albion is not in front.
                    // On zero-copy GPU pipelines, streamselect@mask swaps between live D3D11/QSV frames and a single
                    // GPU-resident black texture — zero CPU pixel downloads (~4% CPU instead of ~22%).
                    var monSz = FitDimensions(ScreenSizeOfGame());
                    if (!monSz.IsEmpty && !gpuMaskBlocked && Ff.SupportsGpuScreenMask(pipeline))
                    {
                        gpuMask = true;
                        preArgs = " -init_hw_device d3d11va=d3d -filter_hw_device d3d";
                        string map = pipeline.Chain.Length > 0 ? "," + pipeline.Chain : "";
                        string live = "gfxcapture=" + monTarget + ":max_framerate=" + Fps
                            + ":width=" + monSz.Width + ":height=" + monSz.Height + ":resize_mode=scale_aspect" + map + ",settb=1/10000[live]";
                        string blk = "color=c=black:s=" + monSz.Width + "x" + monSz.Height + ":r=" + Fps
                            + ",trim=end_frame=1,format=bgra,hwupload" + map + ",loop=loop=-1:size=1:start=0,setpts=N/" + Fps + "/TB,settb=1/10000[blk]";
                        video = live + ";" + blk + ";[live][blk]streamselect@mask=inputs=2:map=" + (initMasked ? "1" : "0");
                    }
                    else
                    {
                        string fit = FitSize(monSz);
                        string cpuFmt = pipeline.Name.Contains("x264") ? "yuv420p" : pipeline.Name.Contains("nvenc") ? "bgra" : "nv12";
                        video = "gfxcapture=" + monTarget + ":max_framerate=" + Fps + fit + ":resize_mode=scale_aspect"
                            + ",hwdownload,format=bgra,drawbox@mask=c=black:t=fill:enable=" + (initMasked ? "1" : "0") + (cpuFmt == "bgra" ? "" : ",format=" + cpuFmt);
                    }
                }
                else
                {
                    string fit = FitSize(winSz);
                    video = "gfxcapture=" + winTarget + ":max_framerate=" + Fps + fit + ":resize_mode=scale_aspect"
                        + (pipeline.Chain.Length > 0 ? "," + pipeline.Chain : "");
                }

                audio = new AudioEngine(cfg, Fps);
                DateTime audioOrigin = audio.Start();
                video += VideoClock(audioOrigin) + "[v]";
                var a = new StringBuilder();
                a.Append("-hide_banner -nostats -loglevel warning" + preArgs + " -filter_complex \"" + video + "\"");
                // These pipes carry known raw PCM. Probing them sequentially delays video startup
                // while already-connected audio tracks accumulate samples from before the first frame.
                foreach (var p in audio.Pipes) a.Append(" -probesize 32 -analyzeduration 1 -f s16le -ar 48000 -ch_layout stereo -i \"" + p.Path + "\"");
                a.Append(" -map [v]");
                for (int i = 0; i < audio.Pipes.Length; i++) a.Append(" -map " + i + ":a");
                a.Append(" " + pipeline.Encoder + " -g " + (Fps * 5) + " -force_key_frames \"expr:gte(t,n_forced*5)\"" + (pipeline.Name.Contains("qsv") ? " -forced_idr 1" : "") + " -fps_mode:v vfr");
                // mix and game in stereo; enabled voice tracks (Discord, TeamSpeak, mic) in mono at speech bitrates
                a.Append(" -c:a aac -aac_coder fast");
                for (int i = 0; i < audio.Pipes.Length; i++)
                {
                    if (audio.ActiveTrackMono[i]) a.Append(" -ac:a:" + i + " 1");
                    a.Append(" -b:a:" + i + " " + audio.ActiveTrackBitrateKbps[i] + "k");
                }
                if (useRam)
                {
                    // Stream MPEG-TS directly to stdout into our bounded RAM ring (zero SSD wear while buffering!)
                    a.Append(" -max_interleave_delta 500000 -mpegts_flags +resend_headers -f mpegts pipe:1");
                }
                else
                {
                    a.Append(" -max_interleave_delta 500000 -f segment -segment_time " + seg + " -segment_wrap " + wrap + " -segment_format mpegts");
                    // segments keep the stream's own timestamps, so joined byte for byte they are the original stream:
                    // a minimized game leaves a real gap in the video while audio stays continuous and in sync
                    a.Append(" -segment_list \"" + listPath + "\" -segment_list_type csv -segment_list_size 0 -segment_list_flags +live");
                    a.Append(" -y \"" + Path.Combine(bufDir, "seg_%03d.ts") + "\"");
                }

                var psi = new ProcessStartInfo(Ff.Ffmpeg, a.ToString())
                {
                    UseShellExecute = false, CreateNoWindow = true,
                    RedirectStandardInput = true, RedirectStandardOutput = useRam, RedirectStandardError = true
                };
                Log.Info("arm: " + pipeline.Name + (useRam ? " [RAM-ring]" : " [disk-ring]") + " | ffmpeg " + a);
                try { ff = Process.Start(psi); }
                catch { audio.Stop(); audio = null; throw; }
                Job.Assign(ff);
                if (useRam)
                {
                    long maxRam = (long)Math.Max(64, cfg.RamBufferMaxMB > 0 ? cfg.RamBufferMaxMB : 256) << 20;
                    ramRing = new RamRing(Math.Min(5, seg), cfg.RingSeconds + 25, maxRam, audioOrigin);
                    ramRing.Start(ff.StandardOutput.BaseStream);
                }
                else ramRing = null;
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
                armGen++;
                ffPeakWs = 0;
                armedSize = GameWindowSize();
                sizeChangedTicks = 0; ticks = 0; blackChecked = ScreenMode; blackStage = 0; RestartWanted = false; notFullscreenTicks = 0; // in screen mode the cover is black on purpose
                masked = initMasked;
                if (ScreenMode) { if (maskTimer == null) maskTimer = new Timer(_ => UpdateMask(), null, 50, 50); }
                return true;
            }
        }

        public string Tail() { lock (tail) return string.Join(" | ", tail.ToArray()); }

        // ---------- capture health ----------
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
        struct RECT { public int L, T, R, B; }

        System.Drawing.Size GameWindowSize() { bool i; return GameWindow(out i); }

        /// One window lookup per tick: the game window's client size (empty if minimized) and whether it is minimized.
        System.Drawing.Size GameWindow(out bool minimized)
        {
            System.Drawing.Size sz;
            FindGameWindow(out sz, out minimized);
            return sz;
        }

        /// Exclusive fullscreen can give black frames: look at one finished segment and say so plainly.
        // black can come out at level 16 tagged full range (GPU colour conversion), hence pix_th 0.10 rather than 0.06
        int blackStage;
        void CheckBlack(SegEntry seg, bool final)
        {
            int myGen = armGen;
            ThreadPool.QueueUserWorkItem(_ =>
            {
                string o = "";
                if (seg.Data != null)
                {
                    try
                    {
                        var psi = new ProcessStartInfo(Ff.Ffmpeg, "-hide_banner -nostats -f mpegts -i pipe:0 -map 0:v -vf \"fps=2,scale=160:-2,blackdetect=d=3:pix_th=0.10\" -f null -")
                        { UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardError = true };
                        using (var p = Process.Start(psi))
                        {
                            Job.Assign(p);
                            var t = new Thread(() => { try { p.StandardInput.BaseStream.Write(seg.Data, 0, seg.Data.Length); } catch { } finally { try { p.StandardInput.BaseStream.Close(); } catch { } } }) { IsBackground = true };
                            t.Start();
                            o = p.StandardError.ReadToEnd();
                            p.WaitForExit(15000);
                            t.Join(2000);
                        }
                    }
                    catch { }
                }
                else
                {
                    Ff.Run(Ff.Ffmpeg, "-hide_banner -nostats -i \"" + seg.File + "\" -map 0:v -vf \"fps=2,scale=160:-2,blackdetect=d=3:pix_th=0.10\" -f null -", out o, 30000);
                }
                var m = System.Text.RegularExpressions.Regex.Matches(o, @"black_duration:([\d\.]+)");
                double black = 0; foreach (System.Text.RegularExpressions.Match x in m) black += double.Parse(x.Groups[1].Value, CultureInfo.InvariantCulture);
                bool fullscreen = GameFillsScreen(GameWindowSize());
                string notifyMsg = null; bool notifyErr = false;
                lock (lk)
                {
                    if (armGen != myGen || ff == null) return;
                    if (FakeBlack && !ScreenMode) black = 10;
                    double needBlack = seg.Data != null ? Math.Min(9, Math.Max(3.5, (seg.End - seg.Start) * 0.85)) : 9;
                    if (black >= needBlack && !final) { blackStage = 2; return; }
                    if (black < needBlack) { blackChecked = true; return; }
                    Log.Info("capture looks black (" + black + " s of " + (seg.File ?? "ram-seg") + ")" + (ScreenMode ? " in screen mode" : cfg.ScreenFallback ? ", switching to screen capture" : ", screen recording is off"));
                    if (ScreenMode)
                    { notifyMsg = "Albion's picture is still coming through black. In Albion set Display Mode to Windowed Fullscreen."; notifyErr = true; }
                    else if (!fullscreen)
                        Log.Info("black, but Albion is not fullscreen (loading or covered?): leaving capture as it is");
                    else if (cfg.ScreenFallback)
                    {
                        ScreenMode = true;
                        SaveRememberedScreenMode(true);
                        ResumeSession = InSession;
                        RestartWanted = true;
                        if (!toldScreen) { toldScreen = true; notifyMsg = "Albion is in exclusive fullscreen, so ZergVOD is recording the screen. Other windows are blacked out when you alt-tab."; }
                    }
                    else if (!toldScreen)
                    { toldScreen = true; notifyMsg = "Albion's picture is black in exclusive fullscreen. Turn on \"Record the screen in exclusive fullscreen\" in Settings, or use Windowed Fullscreen."; notifyErr = true; }
                }
                if (notifyMsg != null) Notify(notifyMsg, notifyErr);
            });
        }

        /// Called every ~2 s on the UI thread. Returns false if ffmpeg died (caller decides whether to re-arm).
        public bool Tick()
        {
            bool needCopy = false, needLowDiskStop = false;
            lock (lk)
            {
                if (ff == null) return true;
                ticks++;
                if (InSession && Interlocked.CompareExchange(ref copyRunning, 1, 0) == 0) needCopy = true;
                if (!blackChecked)
                {
                    // two separate stretches must both be black, so a long loading screen is not mistaken for it
                    var l = ReadList();
                    if (blackStage == 0 && l.Count >= 2) { blackStage = 1; CheckBlack(l[1], false); }
                    else if (blackStage == 2 && l.Count >= 4) { blackStage = 3; blackChecked = true; CheckBlack(l[3], true); }
                }
                // window size changed: keep going letterboxed; restart for the new size once no session is running
                // minimized longer than the audio buffer holds: restart capture once it is back (never mid-session)
                System.Drawing.Size sz; bool iconic;
                IntPtr gameHwnd = FindGameWindow(out sz, out iconic);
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
                if (ScreenMode && !cfg.ScreenFallback && Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") != "1" && !InSession) { ScreenMode = false; SaveRememberedScreenMode(false); RestartWanted = true; Log.Info("screen recording turned off, back to window capture"); }
                if (ScreenMode && Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") != "1")
                {
                    if (!GameFillsScreen(gameHwnd, sz)) notFullscreenTicks++; else notFullscreenTicks = 0;
                    if (notFullscreenTicks >= 3 && !InSession) { Log.Info("game is windowed again, back to window capture"); ScreenMode = false; SaveRememberedScreenMode(false); RestartWanted = true; }
                }
                // disk guard: never fill the drive (stop session off the UI thread so ffprobe/file copies never stall UI)
                if (InSession && ticks % 5 == 0)
                {
                    long free = Ff.FreeBytes(cfg.ResolvedOutputDir);
                    if (free > 0 && free < (long)cfg.MinFreeGB << 30 && Interlocked.CompareExchange(ref lowDiskStopping, 1, 0) == 0)
                    {
                        Log.Info("low disk space (" + (free >> 20) + " MB), stopping session");
                        needLowDiskStop = true;
                    }
                }
                if (!ff.HasExited)
                {
                    try { ff.Refresh(); long ws = ff.WorkingSet64; if (ws > ffPeakWs) ffPeakWs = ws; } catch { }
                    goto done;
                }
                LastError = "ffmpeg exited (" + ff.ExitCode + "): " + Tail();
                Log.Info(LastError);
                // Safety net: if GPU zero-copy screen mask exited right after startup (e.g. unusual multi-GPU adapter),
                // permanently fall back to CPU mask for this encoder and trigger an immediate clean re-arm.
                if (ScreenMode && gpuMask && !gpuMaskBlocked && ticks <= 3 && ff.ExitCode != 0)
                {
                    gpuMaskBlocked = true;
                    Ff.SaveGpuScreenMask(pipeline, false);
                    Log.Info("gpu screen mask exited early: falling back to cpu mask for " + pipeline.Name);
                    ResumeSession = InSession;
                    RestartWanted = true;
                }
                Cleanup();
                if (needCopy) Interlocked.Exchange(ref copyRunning, 0);
                if (needLowDiskStop) Interlocked.Exchange(ref lowDiskStopping, 0);
                return false;
            }
        done:
            if (needCopy)
            {
                ThreadPool.QueueUserWorkItem(delegate
                {
                    try { lock (lk) { if (InSession && ff != null) CopyNewParts(ReadList()); } }
                    finally { Interlocked.Exchange(ref copyRunning, 0); }
                });
            }
            if (needLowDiskStop)
            {
                ThreadPool.QueueUserWorkItem(delegate
                {
                    try { StopSession(); Notify("Disk almost full: session recording stopped.", true); }
                    finally { Interlocked.Exchange(ref lowDiskStopping, 0); }
                });
            }
            return true;
        }

        void Cleanup()
        {
            armGen++;
            // Wait for RamRing to finish draining stdout after ffmpeg exits so the last flushed chunk is never dropped.
            if (ramRing != null) ramRing.Drain();
            if (InSession) { if (CopyNewParts(ReadList())) FinishSession(); else KeepInterruptedSession("Could not save the final segments."); }
            if (maskTimer != null) { maskTimer.Dispose(); maskTimer = null; }
            if (audio != null) { audio.Stop(); audio = null; }
            if (ramRing != null) { ramRing.Stop(); ramRing = null; }
            if (ff != null) { ff.Dispose(); ff = null; }
        }

        public void Disarm()
        {
            lock (lk)
            {
                if (ff == null) return;
                string perf = "";
                try
                {
                    ff.Refresh();
                    double secs = Math.Max(0.1, (DateTime.UtcNow - armedUtc).TotalSeconds);
                    double cpuPct = 100.0 * ff.TotalProcessorTime.TotalSeconds / (secs * Environment.ProcessorCount);
                    long peakMb = Math.Max(ffPeakWs, ff.WorkingSet64) >> 20;
                    perf = string.Format(CultureInfo.InvariantCulture, " ({0:0} s, ffmpeg avg {1:0.0}% CPU, peak {2} MB)", secs, cpuPct, peakMb);
                }
                catch { }
                try
                {
                    lock (maskLock) { ff.StandardInput.Write("q"); ff.StandardInput.Flush(); }
                    if (!ff.WaitForExit(2500)) { ff.Kill(); ff.WaitForExit(1500); }
                }
                catch { try { ff.Kill(); ff.WaitForExit(1500); } catch { } }
                Cleanup();
                Log.Info("disarmed" + perf + "; ffmpeg said: " + Tail());
            }
        }

        List<SegEntry> ReadList()
        {
            if (useRam && ramRing != null) return ramRing.SnapshotCompleted();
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
            if (useRam && ramRing != null) return ramRing.SnapshotInProgress();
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
            bool rolling = double.IsNaN(from);
            List<SegEntry> chosen; SegEntry cur;
            string snapBufDir, snapTag;
            DateTime snapArmedUtc;
            string[] snapTrackNames;
            List<KeyValuePair<DateTime, string>> snapMarkers;
            lock (lk)
            {
                if (ff == null) { LastError = "Not recording"; return null; }
                var done = ReadList();
                if (!useRam && done.Count > wrap - 1) done = done.GetRange(done.Count - (wrap - 1), wrap - 1);
                cur = InProgress(done);
                var all = new List<SegEntry>(done);
                if (cur.End > cur.Start) all.Add(cur);
                if (all.Count == 0) { LastError = "Nothing recorded yet. Try again in a few seconds."; return null; }
                double end = Math.Min(to, all[all.Count - 1].End);
                double start = rolling ? end - lastSeconds : from;
                start = Math.Max(start, all[0].Start);
                if (end - start < 1)
                {
                    LastError = rolling ? "Nothing recorded yet. Try again in a few seconds." : "That moment is too long ago to save";
                    return null;
                }
                chosen = all.Where(s => s.End > start && s.Start < end).ToList();
                if (chosen.Count == 0) { LastError = "Nothing recorded yet. Try again in a few seconds."; return null; }
                from = start; to = end;
                snapBufDir = bufDir;
                snapArmedUtc = armedUtc;
                snapTag = Tag;
                snapTrackNames = audio != null ? audio.ActiveTrackNames : AudioEngine.TrackNames;
                lock (Markers) snapMarkers = new List<KeyValuePair<DateTime, string>>(Markers);
            }
            bool fromRam = chosen.Count > 0 && chosen[0].Data != null;
            if (fromRam && rolling)
            {
                // RAM chunks are already keyframe-aligned (~5 s PAT+PMT+IDR boundaries). Remuxing them whole to EOF
                // avoids output -ss skipping the opening IDR keyframe and avoids -t closing pipe:0 prematurely.
                from = chosen[0].Start;
                to = chosen[chosen.Count - 1].End;
            }
            string staged = null;
            // For disk mode, copy the files out first because the ring rotates underneath us.
            // For RAM mode, stream the snapshotted byte[] chunks straight into ffmpeg's stdin (zero temp disk writes!).
            string tmp = Path.Combine(fromRam ? Program.DataDir : snapBufDir, "clip_" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmp);
            Interlocked.Increment(ref pendingClips);
            try
            {
                var files = new List<string>();
                if (!fromRam)
                {
                    for (int i = 0; i < chosen.Count; i++)
                    {
                        string dst = Path.Combine(tmp, "p" + i + ".ts");
                        try { CopyShared(chosen[i].File, dst); }
                        catch (IOException) { LastError = "Recording restarted while saving clip"; return null; }
                        files.Add(dst);
                    }
                }
                double ss = Math.Max(0, from - chosen[0].Start), len = Math.Max(0.1, to - from);
                if (!fromRam)
                {
                    double lead = chosen[0].Start < 2.0 ? Ff.VideoLeadIn(files[0]) : 0;
                    if (lead > ss && len - (lead - ss) >= 1.0)
                    {
                        double shift = lead - ss;
                        from += shift; ss = lead; len -= shift;
                    }
                }
                var marks = new List<KeyValuePair<double, string>>();
                foreach (var m in snapMarkers)
                {
                    double t = (m.Key - snapArmedUtc).TotalSeconds;
                    if (t >= from && t <= to) marks.Add(new KeyValuePair<double, string>(t - from, m.Value));
                }
                if (label != null) marks.Add(new KeyValuePair<double, string>(Math.Max(0, len - cfg.HighlightPostSeconds), label));
                string meta = Path.Combine(tmp, "meta.txt");
                Ff.WriteChapters(meta, marks, len);

                string dir = Path.Combine(cfg.ResolvedOutputDir, "Clips");
                Directory.CreateDirectory(dir);
                string outp = Path.Combine(dir, (name ?? "Albion_" + snapArmedUtc.AddSeconds(from).ToLocalTime().ToString("yyyy-MM-dd_HH-mm-ss")) + ".mp4");
                staged = Path.Combine(dir, "." + Guid.NewGuid().ToString("N") + ".partial");
                string o = "";
                int rc;
                if (fromRam)
                {
                    string trimArgs = rolling ? "" : " -ss " + Ff.F(ss) + " -t " + Ff.F(len);
                    var psi = new ProcessStartInfo(Ff.Ffmpeg, "-hide_banner -loglevel error -y -f mpegts -i pipe:0 -i \"" + meta
                        + "\"" + trimArgs + " -map 0:v -map 0:a -map_chapters 1 -c copy -bsf:a aac_adtstoasc -avoid_negative_ts make_zero"
                        + snapTag + Ff.TrackTitles(snapTrackNames) + " -movflags +faststart -f mp4 \"" + staged + "\"")
                    { UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardError = true };
                    using (var p = Process.Start(psi))
                    {
                        Job.Assign(p);
                        var errSb = new StringBuilder();
                        p.ErrorDataReceived += (s2, e2) => { if (e2.Data != null) lock (errSb) errSb.AppendLine(e2.Data); };
                        p.BeginErrorReadLine();
                        var feed = p.StandardInput.BaseStream;
                        var writer = new Thread(() =>
                        {
                            try
                            {
                                foreach (var ch in chosen)
                                    if (ch.Data != null && ch.Data.Length > 0) feed.Write(ch.Data, 0, ch.Data.Length);
                            }
                            catch { }
                            finally { try { feed.Close(); } catch { } }
                        }) { IsBackground = true };
                        writer.Start();
                        if (!p.WaitForExit(60000)) { try { p.Kill(); } catch { } rc = -1; }
                        else rc = p.ExitCode;
                        writer.Join(3000);
                        lock (errSb) o = errSb.ToString();
                    }
                }
                else
                {
                    rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(ss) + " -t " + Ff.F(len) + " -i \"concat:" + string.Join("|", files.ToArray()) + "\" -i \"" + meta
                        + "\" -map 0:v -map 0:a -map_chapters 1 -c copy -bsf:a aac_adtstoasc -avoid_negative_ts make_zero" + snapTag + Ff.TrackTitles(snapTrackNames) + " -movflags +faststart -f mp4 \"" + staged + "\"", out o, 60000, false);
                }
                if (rc != 0) { LastError = "clip failed: " + o; Log.Info(LastError); return null; }
                outp = Ff.Publish(staged, outp);
                Log.Info("clip saved " + outp);
                LastSaved = outp;
                try { OnSaved(outp, len, marks, snapTrackNames, false); } catch { }
                return outp;
            }
            finally { Interlocked.Decrement(ref pendingClips); try { if (staged != null) File.Delete(staged); } catch { } try { Directory.Delete(tmp, true); } catch { } }
        }

        static void CopyShared(string src, string dst)
        {
            using (var i = new FileStream(src, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, 1 << 20, FileOptions.SequentialScan))
            using (var o = new FileStream(dst, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 20))
                i.CopyTo(o, 1 << 20);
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
                Sessions.MarkActive(partsDir);
                parts.Clear();
                nextEntry = (useRam && ramRing != null) ? ramRing.TotalCount : ReadList().Count;
                if (audio != null) audio.ResetTalk();
                SaveSessionState();
                InSession = true;
                Log.Info("session started");
                return true;
            }
        }

        bool CopyNewParts(List<SegEntry> list)
        {
            if (useRam && ramRing != null)
            {
                int total = ramRing.TotalCount;
                while (nextEntry < total)
                {
                    SegEntry entry;
                    if (!ramRing.TryGetAtGlobalIndex(nextEntry, out entry))
                    {
                        // Recover gracefully if the RAM ring wrapped during a stall instead of stranding parts until app restart.
                        Log.Info("session ram ring wrapped past segment " + nextEntry + ", advancing to " + ramRing.BaseIndex);
                        nextEntry = ramRing.BaseIndex;
                        if (nextEntry >= total || !ramRing.TryGetAtGlobalIndex(nextEntry, out entry)) break;
                    }
                    if (entry.End > sessionStartStream && entry.Data != null && entry.Data.Length > 0)
                    {
                        string dst = Path.Combine(partsDir, "part_" + nextEntry.ToString("000000") + ".ts");
                        try
                        {
                            File.WriteAllBytes(dst + ".tmp", entry.Data);
                            File.Move(dst + ".tmp", dst);
                            parts.Add(new SegEntry { File = dst, Start = entry.Start, End = entry.End });
                        }
                        catch (Exception e) { Log.Info("session ram flush: " + e.Message); return false; }
                    }
                    nextEntry++;
                }
                return true;
            }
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
            // If we already captured completed parts, build and publish the MP4 immediately instead of leaving
            // raw .ts parts stranded in .parts_* until the user exits and restarts ZergVOD.
            if (parts.Count > 0)
            {
                Log.Info("interrupted session (" + reason + "): saving " + parts.Count + " captured parts now");
                FinishSession();
                return;
            }
            InSession = false;
            Sessions.UnmarkActive(partsDir);
            Notify(reason + " Completed session parts are in " + partsDir, true);
        }
        /// What a crash would need to rebuild the session: start time, markers, talk spans.
        void SaveSessionState()
        {
            try
            {
                var st = new Dictionary<string, object>();
                st["armedUtc"] = armedUtc.ToString("o");
                st["sessionStartUtc"] = sessionStartUtc.ToString("o");
                lock (Markers) st["markers"] = Markers.Where(m => m.Key >= sessionStartUtc).Select(m => new Dictionary<string, object> { { "utc", m.Key.ToString("o") }, { "label", m.Value } }).ToList();
                File.WriteAllText(Path.Combine(partsDir, "state.json"), new System.Web.Script.Serialization.JavaScriptSerializer().Serialize(st));
            }
            catch { }
        }

        /// Stops the session: grabs the last partial segment too, then builds the MP4 in the background.
        public void StopSession() { lock (lk) StopSessionLocked(); }

        void StopSessionLocked()
        {
            if (!InSession) return;
            if (useRam && ramRing != null)
            {
                List<SegEntry> tailDone;
                SegEntry cur;
                int nextIdx;
                ramRing.SnapshotTail(nextEntry, out tailDone, out nextIdx, out cur);
                for (int i = 0; i < tailDone.Count; i++)
                {
                    var entry = tailDone[i];
                    if (entry.End > sessionStartStream && entry.Data != null && entry.Data.Length > 0)
                    {
                        string dst = Path.Combine(partsDir, "part_" + (nextEntry + i).ToString("000000") + ".ts");
                        try { File.WriteAllBytes(dst + ".tmp", entry.Data); File.Move(dst + ".tmp", dst); }
                        catch (Exception e) { KeepInterruptedSession("Could not save the final segments: " + e.Message); return; }
                        parts.Add(new SegEntry { File = dst, Start = entry.Start, End = entry.End });
                    }
                }
                nextEntry = nextIdx;
                if (cur.End > cur.Start && cur.Data != null && cur.Data.Length >= 188)
                {
                    string dst = Path.Combine(partsDir, "part_999999.ts");
                    try { File.WriteAllBytes(dst + ".tmp", cur.Data); File.Move(dst + ".tmp", dst); }
                    catch (Exception e) { KeepInterruptedSession("Could not save the final segment: " + e.Message); return; }
                    parts.Add(new SegEntry { File = dst, Start = cur.Start, End = cur.End, Partial = true });
                }
                FinishSession();
                return;
            }
            var completed = ReadList();
            if (!CopyNewParts(completed)) { KeepInterruptedSession("Could not save the final segments."); return; }
            if (ff != null)
            {
                var cur = InProgress(completed);
                if (cur.End > cur.Start && (cur.Data != null || File.Exists(cur.File)))
                {
                    string dst = Path.Combine(partsDir, "part_999999.ts");
                    try
                    {
                        if (cur.Data != null) { File.WriteAllBytes(dst + ".tmp", cur.Data); File.Move(dst + ".tmp", dst); }
                        else { CopyShared(cur.File, dst + ".tmp"); File.Move(dst + ".tmp", dst); }
                    }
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
            string[] trackNames = audio != null ? audio.ActiveTrackNames : AudioEngine.TrackNames;
            Interlocked.Increment(ref pendingBuilds);
            ThreadPool.QueueUserWorkItem(delegate
            {
                string outp = null;
                try
                {
                    double builtDur;
                    outp = Sessions.Build(cfg, myParts, dir, fileStartUtc, marks, talk, tag, trackNames, Notify, out builtDur, savedPath => LastSaved = savedPath);
                    if (outp != null)
                    {
                        LastSaved = outp;
                        try { OnSaved(outp, builtDur, marks, trackNames, true); } catch { }
                    }
                }
                finally { Interlocked.Decrement(ref pendingBuilds); }
                // Dispatch post-session review/battles/cleanup separately so Quit()/auto-update never hangs waiting on HTTP APIs.
                if (outp != null) ThreadPool.QueueUserWorkItem(delegate { try { AfterSession(outp); } catch (Exception e) { Log.Info("after session: " + e.Message); } });
            });
        }

        public Action<string> AfterSession = delegate { };
        public Action<string, double, List<KeyValuePair<double, string>>, string[], bool> OnSaved = delegate { };

        int pendingBuilds, pendingClips;
        public int PendingBuilds { get { return Volatile.Read(ref pendingBuilds); } }
        public int PendingSaves { get { return Volatile.Read(ref pendingBuilds) + Volatile.Read(ref pendingClips); } }
        public void ResetEncoder() { lock (lk) pipeline = null; }
    }

    /// Turns session parts into one MP4 without needing twice the space, and recovers sessions after a crash.
    static class Sessions
    {
        static readonly object activeLock = new object();
        static readonly HashSet<string> activeDirs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        static string NormDir(string d)
        {
            try { return Path.GetFullPath(d).TrimEnd('\\', '/'); }
            catch { return d ?? ""; }
        }
        public static void MarkActive(string dir) { if (!string.IsNullOrEmpty(dir)) lock (activeLock) activeDirs.Add(NormDir(dir)); }
        public static void UnmarkActive(string dir) { if (!string.IsNullOrEmpty(dir)) lock (activeLock) activeDirs.Remove(NormDir(dir)); }
        public static bool IsActive(string dir) { if (string.IsNullOrEmpty(dir)) return false; lock (activeLock) return activeDirs.Contains(NormDir(dir)); }

        /// Fragmented MP4: playable up to the last fragment even if building is interrupted.
        /// Each part is deleted as soon as ffmpeg has read past it, so the peak is about 1x the session, not 2x.
        public static string Build(Config cfg, List<SegEntry> parts, string dir, DateTime fileStartUtc, List<KeyValuePair<double, string>> marks, List<object[]> talk, string tag, string[] trackNames, Action<string, bool> notify)
        {
            double ignored;
            return Build(cfg, parts, dir, fileStartUtc, marks, talk, tag, trackNames, notify, out ignored, null);
        }

        public static string Build(Config cfg, List<SegEntry> parts, string dir, DateTime fileStartUtc, List<KeyValuePair<double, string>> marks, List<object[]> talk, string tag, string[] trackNames, Action<string, bool> notify, out double builtDuration, Action<string> onPublished = null)
        {
            builtDuration = 0;
            MarkActive(dir);
            try
            {
                if (parts.Count == 0) { notify("Session was empty", true); try { Directory.Delete(dir, true); } catch { } return null; }
                // timeline = stream time from the first part, gaps (game minimized) included
                double first = parts[0].Start;
                var ends = parts.Select(p => p.End - first).ToList();
                double total = ends[ends.Count - 1];
                // Skip any audio-only startup lead-in before video frame 0 (only occurs on seg_000 right after Arm()).
                double lead = first < 2.0 ? Ff.VideoLeadIn(parts[0].File) : 0;
                if (lead > 0 && total - lead >= 1.0)
                {
                    fileStartUtc = fileStartUtc.AddSeconds(lead);
                    total -= lead;
                    for (int i = 0; i < ends.Count; i++) ends[i] = Math.Max(0, ends[i] - lead);
                    if (marks != null) marks = marks.Select(m => new KeyValuePair<double, string>(m.Key - lead, m.Value)).Where(m => m.Key >= 0).ToList();
                    if (talk != null) talk = talk.Select(t => new object[] { Math.Max(0, Math.Round((double)t[0] - lead, 1)), Math.Round((double)t[1] - lead, 1), t[2] }).Where(t => (double)t[1] > 0).ToList();
                }
                else lead = 0;
                string meta = Path.Combine(dir, "meta.txt");
                Ff.WriteChapters(meta, marks, total);
                string name = "Albion_" + fileStartUtc.ToLocalTime().ToString("yyyy-MM-dd_HH-mm-ss");
                string sessions = Path.GetDirectoryName(dir);
                string outp = Path.Combine(sessions, name + ".mp4");
                string building = Path.Combine(dir, "building.mp4"); // inside the parts folder, so a crash leaves it with the rest
                // Remux all captured MPEG-TS parts cleanly to EOF without -t: wall-clock `total` can drift slightly from
                // stream PTS on multi-minute sessions, which previously caused -t to close pipe:0 while earlier parts were still feeding.
                string leadSeek = lead > 0 ? " -ss " + lead.ToString("0.######", CultureInfo.InvariantCulture) : "";
                var psi = new ProcessStartInfo(Ff.Ffmpeg, "-hide_banner -loglevel error -nostats -progress pipe:1 -y -f mpegts -i pipe:0 -i \"" + meta
                    + "\"" + leadSeek + " -map 0:v -map 0:a -map_chapters 1 -c copy -bsf:a aac_adtstoasc -avoid_negative_ts make_zero" + tag + Ff.TrackTitles(trackNames) + " -movflags +frag_keyframe+empty_moov+default_base_moof \"" + building + "\"")
                { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true, RedirectStandardInput = true };
                var err = new StringBuilder();
                int deleted = 0, fedParts = 0;
                int rc;
                double lastOutSec = 0;
                bool pipeEnded = false;
                Exception feedError = null;
                using (var p = Process.Start(psi))
                {
                    Job.Assign(p);
                    // Stream-copy remux is pure I/O and finishes in <1 s at Normal priority; BelowNormal gets starved for 30-55 s while Albion runs.
                    p.ErrorDataReceived += (s, e) => { if (e.Data != null) lock (err) err.AppendLine(e.Data); };
                    p.BeginErrorReadLine();
                    var feed = p.StandardInput.BaseStream;
                    var writer = new Thread(() =>
                    {
                        try
                        {
                            foreach (var part in parts)
                            {
                                using (var fs = new FileStream(part.File, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, 1 << 20))
                                {
                                    try { fs.CopyTo(feed, 1 << 20); }
                                    catch (IOException e)
                                    {
                                        // If ffmpeg closes stdin early, let ffmpeg's own exit code + output file decide success.
                                        int code = e.HResult & 0xffff;
                                        if (code == 109 || code == 232) { pipeEnded = true; break; }
                                        throw;
                                    }
                                }
                                Interlocked.Increment(ref fedParts);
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
                        if (t > lastOutSec) lastOutSec = t;
                        // Never delete a part before writer has closed it (prevents FileNotFoundException on PTS jumps).
                        int ready = Volatile.Read(ref fedParts);
                        while (deleted < ready && deleted < parts.Count - 1 && ends[deleted] < t - 4)
                        {
                            try { File.Delete(parts[deleted].File); deleted++; } catch { break; } // still open: next time
                        }
                    }
                    p.WaitForExit();
                    writer.Join();
                    rc = p.ExitCode;
                }
                bool builtOk = rc == 0 && File.Exists(building) && new FileInfo(building).Length >= 4096;
                if (feedError != null || !builtOk)
                {
                    if (feedError != null) Log.Info("session feed: " + feedError.Message);
                    else if (pipeEnded) Log.Info("session feed: pipe ended before ffmpeg finished (rc=" + rc + ")");
                    Log.Info("session build failed: " + err);
                    try { if (File.Exists(building) && new FileInfo(building).Length < 4096) File.Delete(building); } catch { } // a partial build is kept: recovery saves it as part 1
                    notify("Session save failed. Its parts are kept in " + dir, true);
                    return null;
                }
                if (lastOutSec > 0.5) total = lastOutSec;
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
                builtDuration = total;
                if (onPublished != null) try { onPublished(outp); } catch { }
                Log.Info("session saved " + outp);
                notify("Session saved: " + Path.GetFileName(outp), false);
                return outp;
            }
            catch (Exception e) { Log.Info("session build: " + e); notify("Session save failed: " + e.Message, true); return null; }
            finally { UnmarkActive(dir); }
        }

        /// After a crash or power loss: finish any session whose parts are still on disk.
        public static void Recover(Config cfg, Action<string, bool> notify, Action<string> after)
        {
            if (string.IsNullOrEmpty(Ff.Ffmpeg) || string.IsNullOrEmpty(Ff.Ffprobe)) return;
            string root = Path.Combine(cfg.ResolvedOutputDir, "Sessions");
            if (!Directory.Exists(root)) return;
            foreach (var dir in Directory.GetDirectories(root, ".parts_*"))
            {
                if (IsActive(dir)) continue; // live session started before startup recovery finished
                try
                {
                    var files = Directory.GetFiles(dir, "part_*.ts").OrderBy(f => f).ToList();
                    string building = Path.Combine(dir, "building.mp4");
                    DateTime start;
                    if (!DateTime.TryParseExact(string.Join("_", Path.GetFileName(dir).Substring(7).Split('_').Take(2).ToArray()), "yyyyMMdd_HHmmss", CultureInfo.InvariantCulture, DateTimeStyles.AssumeLocal, out start)) start = Directory.GetCreationTime(dir);
                    var startUtc = start.ToUniversalTime();
                    string name = "Albion_" + start.ToString("yyyy-MM-dd_HH-mm-ss");
                    if (File.Exists(building) && new FileInfo(building).Length >= 4096)
                    {
                        double bDur = Ff.Duration(building);
                        if (bDur > 0.5)
                        {
                            // interrupted while building: what was built so far is a valid file; the rest becomes part 2
                            string p1 = Path.Combine(root, name + "_part1.mp4");
                            p1 = Ff.Publish(building, p1);
                            startUtc = startUtc.AddSeconds(bDur);
                        }
                        else { try { File.Delete(building); } catch { } }
                    }
                    if (files.Count == 0) { Directory.Delete(dir, true); continue; }
                    var parts = new List<SegEntry>();
                    double t = 0;
                    foreach (var f in files)
                    {
                        string o; double st, d;
                        Ff.Run(Ff.Ffprobe, "-v error -show_entries format=start_time,duration -of csv=p=0 \"" + f + "\"", out o, 15000);
                        var c = o.Trim().Split(',');
                        if (c.Length < 2 || !double.TryParse(c[1], NumberStyles.Float, CultureInfo.InvariantCulture, out d) || d <= 0) { Log.Info("recover: skipping unreadable segment " + Path.GetFileName(f)); continue; }
                        if (!double.TryParse(c[0], NumberStyles.Float, CultureInfo.InvariantCulture, out st)) st = t;
                        parts.Add(new SegEntry { File = f, Start = st, End = st + d }); t = st + d;
                    }
                    if (parts.Count == 0)
                    {
                        notify("Recovery found no readable segments. Session parts are kept in " + dir, true);
                        continue;
                    }
                    var marks = new List<KeyValuePair<double, string>>();
                    try
                    {
                        var st = Json.Parse(File.ReadAllText(Path.Combine(dir, "state.json")));
                        var ms = Json.Get(st, "markers") as System.Collections.IEnumerable;
                        if (ms != null) foreach (var m in ms)
                            {
                                DateTime u; double mt;
                                if (DateTime.TryParse(Json.Str(m, "utc"), null, DateTimeStyles.RoundtripKind, out u) && (mt = (u - startUtc).TotalSeconds) >= 0)
                                    marks.Add(new KeyValuePair<double, string>(mt, Json.Str(m, "label")));
                            }
                    }
                    catch { }
                    Log.Info("recovering session " + dir + " (" + parts.Count + " parts)");
                    string probe;
                    Ff.Run(Ff.Ffprobe, "-v error -select_streams v:0 -show_entries stream=codec_name -of default=nw=1:nk=1 \"" + parts[0].File + "\"", out probe, 15000);
                    string outp = Build(cfg, parts, dir, startUtc, marks, null, probe.Trim() == "hevc" ? " -tag:v hvc1" : "", null, notify);
                    if (outp != null) { notify("Recovered a session that was interrupted: " + Path.GetFileName(outp), false); after(outp); }
                }
                catch (Exception e) { Log.Info("recover " + dir + ": " + e.Message); }
            }
        }
    }
}

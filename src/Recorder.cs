// Drives ffmpeg: a rolling segment ring on disk (clip buffer) + session recording by keeping segments.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;

namespace GankCam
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

        static List<Pipeline> Candidates(Config cfg)
        {
            int q = cfg.Quality;
            string nv12 = "hwdownload,format=bgra,format=nv12";
            string nvenc = "-c:v h264_nvenc -preset p5 -tune hq -rc vbr -cq " + q + " -b:v 0 -maxrate 50M -bufsize 100M -spatial-aq 1";
            string qsv = "-c:v h264_qsv -preset medium -global_quality " + q;
            string amf = "-c:v h264_amf -quality quality -rc cqp -qp_i " + q + " -qp_p " + (q + 2) + " -qp_b " + (q + 4);
            string mf = "-c:v h264_mf -hw_encoding 1 -b:v " + (q <= 18 ? 30 : q <= 22 ? 20 : 12) + "M";
            string x264 = "-c:v libx264 -preset veryfast -crf " + (q + 2);
            return new List<Pipeline>
            {
                new Pipeline("nvenc-zerocopy", "", nvenc),
                new Pipeline("nvenc", "hwdownload,format=bgra", nvenc),
                new Pipeline("qsv-zerocopy", "hwmap=derive_device=qsv,format=qsv", qsv),
                new Pipeline("qsv", nv12, qsv),
                new Pipeline("amf-zerocopy", "", amf),
                new Pipeline("amf", nv12, amf),
                new Pipeline("mf", nv12, mf),
                new Pipeline("x264", "hwdownload,format=bgra,format=yuv420p", x264),
            };
        }

        static string CachePath { get { return Path.Combine(Program.DataDir, "encoder.txt"); } }

        /// Picks the first pipeline that really encodes on this PC (tested against a short desktop capture).
        public static Pipeline PickEncoder(Config cfg, bool forceProbe)
        {
            var all = Candidates(cfg);
            string want = (cfg.Encoder ?? "auto").Trim().ToLowerInvariant();
            if (want != "auto" && want.Length > 0) all = all.Where(p => p.Name.StartsWith(want)).ToList();
            if (!forceProbe && File.Exists(CachePath))
            {
                string cached = File.ReadAllText(CachePath).Trim();
                var hit = all.FirstOrDefault(p => p.Name == cached);
                if (hit != null) return hit;
            }
            foreach (var p in all)
            {
                string chain = "gfxcapture=monitor_idx=0:max_framerate=30:width=-16:height=-16" + (p.Chain.Length > 0 ? "," + p.Chain : "");
                string o;
                int rc = Run(Ffmpeg, "-hide_banner -loglevel error -filter_complex \"" + chain + "\" -frames:v 20 " + p.Encoder + " -f null -", out o, 20000);
                Log.Info("encoder probe " + p.Name + ": " + (rc == 0 ? "ok" : "fail " + o.Trim().Replace(Environment.NewLine, " | ")));
                if (rc == 0)
                {
                    try { File.WriteAllText(CachePath, p.Name); } catch { }
                    return p;
                }
            }
            return null;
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
            if (sorted[0].Key > 0.5) sorted.Insert(0, new KeyValuePair<double, string>(0, "Start")); // mp4 chapter tracks must start at 0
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
        readonly LinkedList<string> tail = new LinkedList<string>();
        public readonly List<KeyValuePair<DateTime, string>> Markers = new List<KeyValuePair<DateTime, string>>();
        public Action<string, bool> Notify = delegate { };
        public string LastError = "";
        public volatile string LastSaved; // newest clip/session, for "click the toast to watch it"
        readonly object lk = new object();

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

        double StreamNow { get { return (DateTime.UtcNow - armedUtc).TotalSeconds; } }
        public double StreamTime(DateTime utc) { return (utc - armedUtc).TotalSeconds; }

        public bool Arm()
        {
            lock (lk)
            {
                if (ff != null) return true;
                if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) { LastError = "FFmpeg not found"; return false; }
                if (pipeline == null) pipeline = Ff.PickEncoder(cfg, false);
                if (pipeline == null) { LastError = "No working video encoder"; return false; }

                bufDir = cfg.ResolvedBufferDir;
                Directory.CreateDirectory(bufDir);
                foreach (var f in Directory.GetFiles(bufDir)) { try { File.Delete(f); } catch { } }
                listPath = Path.Combine(bufDir, "segments.csv");
                int seg = Math.Max(2, cfg.SegmentSeconds);
                wrap = (int)Math.Ceiling(cfg.BufferSeconds / (double)seg) + 3;

                string exe = string.IsNullOrEmpty(cfg.CaptureWindowExe)
                    ? "(?i)" + cfg.GameExe : cfg.CaptureWindowExe; // regex; '.' matching any char is harmless here
                string video = "gfxcapture=window_exe=" + exe + ":max_framerate=" + cfg.Fps + ":width=-16:height=-16"
                    + (pipeline.Chain.Length > 0 ? "," + pipeline.Chain : "") + "[v]";

                audio = new AudioEngine(cfg);
                var a = new StringBuilder();
                a.Append("-hide_banner -nostats -loglevel warning -filter_complex \"" + video + "\"");
                foreach (var p in audio.Pipes) a.Append(" -f s16le -ar 48000 -ch_layout stereo -i \"" + p.Path + "\"");
                a.Append(" -map [v]");
                for (int i = 0; i < AudioEngine.Tracks; i++) a.Append(" -map " + i + ":a");
                a.Append(" " + pipeline.Encoder + " -g " + (cfg.Fps * 2) + " -force_key_frames \"expr:gte(t,n_forced*2)\"" + (pipeline.Name.StartsWith("qsv") ? " -forced_idr 1" : "") + " -fps_mode:v vfr");
                a.Append(" -c:a aac -aac_coder fast -b:a " + cfg.AudioBitrateKbps + "k");
                a.Append(" -max_interleave_delta 500000 -f segment -segment_time " + seg + " -segment_wrap " + wrap + " -segment_format mpegts -reset_timestamps 1");
                a.Append(" -segment_list \"" + listPath + "\" -segment_list_type csv -segment_list_size 0 -segment_list_flags +live");
                a.Append(" -y \"" + Path.Combine(bufDir, "seg_%03d.ts") + "\"");

                var psi = new ProcessStartInfo(Ff.Ffmpeg, a.ToString())
                {
                    UseShellExecute = false, CreateNoWindow = true,
                    RedirectStandardInput = true, RedirectStandardError = true
                };
                Log.Info("arm: " + pipeline.Name + " | ffmpeg " + a);
                audio.Start();
                ff = Process.Start(psi);
                Job.Assign(ff);
                lock (tail) tail.Clear();
                ff.ErrorDataReceived += delegate(object s, DataReceivedEventArgs e)
                {
                    if (e.Data == null) return;
                    lock (tail) { tail.AddLast(e.Data); if (tail.Count > 30) tail.RemoveFirst(); }
                };
                ff.BeginErrorReadLine();
                armedUtc = DateTime.UtcNow;
                lock (Markers) Markers.Clear();
                nextEntry = 0;
                return true;
            }
        }

        public string Tail() { lock (tail) return string.Join(" | ", tail.ToArray()); }

        /// Called every ~2 s. Returns false if ffmpeg died (caller decides whether to re-arm).
        public bool Tick()
        {
            lock (lk)
            {
                if (ff == null) return true;
                if (InSession) CopyNewParts();
                if (!ff.HasExited) return true;
                LastError = "ffmpeg exited (" + ff.ExitCode + "): " + Tail();
                Log.Info(LastError);
                Cleanup();
                return false;
            }
        }

        void Cleanup()
        {
            if (audio != null) { audio.Stop(); audio = null; }
            if (ff != null) { ff.Dispose(); ff = null; }
            if (InSession) FinishSession();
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
                Log.Info("disarmed");
            }
        }

        List<SegEntry> ReadList()
        {
            var list = new List<SegEntry>();
            try
            {
                string text;
                using (var fs = new FileStream(listPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (var sr = new StreamReader(fs)) text = sr.ReadToEnd();
                foreach (var line in text.Split('\n'))
                {
                    var c = line.Trim().Split(',');
                    if (c.Length < 3) continue;
                    double s, e;
                    if (!double.TryParse(c[c.Length - 2], NumberStyles.Float, CultureInfo.InvariantCulture, out s)) continue;
                    if (!double.TryParse(c[c.Length - 1], NumberStyles.Float, CultureInfo.InvariantCulture, out e)) continue;
                    list.Add(new SegEntry { File = Path.Combine(bufDir, string.Join(",", c, 0, c.Length - 2).Trim('"')), Start = s, End = e });
                }
            }
            catch (FileNotFoundException) { }
            catch (Exception e) { Log.Info("segment list: " + e.Message); }
            return list;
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
            List<SegEntry> chosen; SegEntry cur;
            lock (lk)
            {
                if (ff == null) { LastError = "Not recording"; return null; }
                var done = ReadList();
                if (done.Count > wrap - 1) done = done.GetRange(done.Count - (wrap - 1), wrap - 1);
                cur = InProgress(done);
                chosen = new List<SegEntry>();
                double sum = cur.End - cur.Start;
                for (int i = done.Count - 1; i >= 0 && sum < seconds; i--) { chosen.Insert(0, done[i]); sum += done[i].End - done[i].Start; }
                if (cur.End > cur.Start) chosen.Add(cur);
                if (chosen.Count == 0) { LastError = "Buffer is still empty"; return null; }
            }
            // copy the files out first: the ring keeps rotating underneath us
            string tmp = Path.Combine(bufDir, "clip_tmp");
            Directory.CreateDirectory(tmp);
            var list = new StringBuilder();
            double total = 0;
            for (int i = 0; i < chosen.Count; i++)
            {
                string dst = Path.Combine(tmp, "p" + i + ".ts");
                CopyShared(chosen[i].File, dst);
                double d = chosen[i].End - chosen[i].Start;
                list.Append("file '" + dst.Replace("'", "'\\''") + "'\n" + (chosen[i].Partial ? "outpoint " : "duration ") + Ff.F(d) + "\n");
                total += d;
            }
            File.WriteAllText(Path.Combine(tmp, "list.txt"), list.ToString());
            double ss = Math.Max(0, total - seconds);
            double clipStart = chosen[0].Start + ss;
            var marks = MarkersBetween(clipStart, clipStart + seconds);
            string meta = Path.Combine(tmp, "meta.txt");
            Ff.WriteChapters(meta, marks, Math.Min(seconds, total));

            string dir = Path.Combine(cfg.ResolvedOutputDir, "Clips");
            Directory.CreateDirectory(dir);
            string outp = Path.Combine(dir, "Albion_" + DateTime.Now.ToString("yyyy-MM-dd_HH-mm-ss") + ".mp4");
            string o;
            int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(ss) + " -f concat -safe 0 -i \"" + Path.Combine(tmp, "list.txt") + "\" -i \"" + meta
                + "\" -map 0:v -map 0:a -map_chapters 1 -c copy" + Ff.TrackTitles() + " -movflags +faststart \"" + outp + "\"", out o, 60000);
            try { Directory.Delete(tmp, true); } catch { }
            if (rc != 0) { LastError = "clip failed: " + o; Log.Info(LastError); return null; }
            Log.Info("clip saved " + outp);
            LastSaved = outp;
            return outp;
        }

        static void CopyShared(string src, string dst)
        {
            using (var i = new FileStream(src, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
            using (var o = new FileStream(dst, FileMode.Create)) i.CopyTo(o);
        }

        // ---------- session recording ----------
        public void StartSession()
        {
            lock (lk)
            {
                if (ff == null || InSession) return;
                InSession = true;
                sessionStartUtc = DateTime.UtcNow;
                sessionStartStream = StreamNow;
                partsDir = Path.Combine(cfg.ResolvedOutputDir, "Sessions", ".parts_" + DateTime.Now.ToString("yyyyMMdd_HHmmss"));
                Directory.CreateDirectory(partsDir);
                parts.Clear();
                nextEntry = ReadList().Count;
                // include the segment being written right now (gives a few seconds of pre-roll)
                Log.Info("session started");
            }
        }

        void CopyNewParts()
        {
            var list = ReadList();
            for (int i = nextEntry; i < list.Count; i++)
            {
                if (list[i].End <= sessionStartStream) continue;
                string dst = Path.Combine(partsDir, "part_" + i.ToString("000000") + ".ts");
                try { CopyShared(list[i].File, dst); parts.Add(new SegEntry { File = dst, Start = list[i].Start, End = list[i].End }); }
                catch (Exception e) { Log.Info("session copy: " + e.Message); }
            }
            nextEntry = Math.Max(nextEntry, list.Count);
        }

        /// Stops the session: grabs the last partial segment too, then builds the MP4 in the background.
        public void StopSession()
        {
            lock (lk)
            {
                if (!InSession) return;
                CopyNewParts();
                if (ff != null)
                {
                    var cur = InProgress(ReadList());
                    if (cur.End > cur.Start && File.Exists(cur.File))
                    {
                        string dst = Path.Combine(partsDir, "part_999999.ts");
                        CopyShared(cur.File, dst);
                        parts.Add(new SegEntry { File = dst, Start = cur.Start, End = cur.End, Partial = true });
                    }
                }
                FinishSession();
            }
        }

        void FinishSession()
        {
            InSession = false;
            if (ff == null) CopyNewParts(); // ffmpeg already exited: the list now has everything
            var myParts = new List<SegEntry>(parts);
            string dir = partsDir;
            DateTime startUtc = sessionStartUtc;
            var marks = MarkersBetween(myParts.Count > 0 ? myParts[0].Start : 0, double.MaxValue);
            DateTime fileStartUtc = armedUtc.AddSeconds(myParts.Count > 0 ? myParts[0].Start : 0);
            Interlocked.Increment(ref pendingBuilds);
            ThreadPool.QueueUserWorkItem(delegate
            {
                try { BuildSession(myParts, dir, fileStartUtc, marks); }
                finally { Interlocked.Decrement(ref pendingBuilds); }
            });
        }

        int pendingBuilds;
        public int PendingBuilds { get { return pendingBuilds; } }
        public void ResetEncoder() { lock (lk) pipeline = null; }

        void BuildSession(List<SegEntry> myParts, string dir, DateTime fileStartUtc, List<KeyValuePair<double, string>> marks)
        {
            try
            {
                if (myParts.Count == 0) { Notify("Session was empty", true); return; }
                var list = new StringBuilder();
                double total = 0;
                foreach (var p in myParts) { list.Append("file '" + p.File.Replace("'", "'\\''") + "'\n" + (p.Partial ? "outpoint " + Ff.F(p.End - p.Start) + "\n" : "")); total += p.End - p.Start; }
                File.WriteAllText(Path.Combine(dir, "list.txt"), list.ToString());
                string meta = Path.Combine(dir, "meta.txt");
                Ff.WriteChapters(meta, marks, total);
                string name = "Albion_" + fileStartUtc.ToLocalTime().ToString("yyyy-MM-dd_HH-mm-ss");
                string outp = Path.Combine(Path.GetDirectoryName(dir), name + ".mp4");
                string o;
                int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -f concat -safe 0 -i \"" + Path.Combine(dir, "list.txt") + "\" -i \"" + meta
                    + "\" -map 0:v -map 0:a -map_chapters 1 -c copy" + Ff.TrackTitles() + " -movflags +faststart \"" + outp + "\"", out o, 30 * 60000);
                if (rc != 0) { Log.Info("session build failed: " + o); Notify("Session save failed - parts kept in " + dir, true); return; }
                try { Directory.Delete(dir, true); } catch { }
                var side = new Dictionary<string, object>();
                side["video"] = Path.GetFileName(outp);
                side["startUtc"] = fileStartUtc.ToString("o");
                side["durationSeconds"] = total;
                side["markers"] = marks.Select(m => new Dictionary<string, object> { { "t", m.Key }, { "label", m.Value } }).ToList();
                string sidecar = Path.Combine(Path.GetDirectoryName(outp), name + ".session.json");
                File.WriteAllText(sidecar, Json.Pretty(new System.Web.Script.Serialization.JavaScriptSerializer().Serialize(side)));
                Log.Info("session saved " + outp);
                LastSaved = outp;
                Notify("Session saved: " + Path.GetFileName(outp), false);
                if (cfg.AnalyzeAfterSession && !string.IsNullOrEmpty(cfg.PlayerName))
                {
                    string report = ReviewJobs.RunNow(cfg, sidecar);
                    if (report != null) Notify("VOD review ready", false);
                }
            }
            catch (Exception e) { Log.Info("session build: " + e); Notify("Session save failed: " + e.Message, true); }
        }
    }
}

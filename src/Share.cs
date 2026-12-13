// "Share": turns a part of a recording into a small, Discord-ready MP4 and puts the file on the clipboard.
// Trims, mixes the chosen audio tracks, freezes on each drawn callout with the drawing burned in,
// and picks bitrate/resolution so the file fits the size limit. One job at a time.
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
    class ShareJob
    {
        public string Id = Guid.NewGuid().ToString("N").Substring(0, 8);
        public volatile string State = "running"; // running | done | error
        public double Progress;
        public string Error, Output;
        public long Bytes;
        public string Res;
    }

    static class Share
    {
        static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
        static readonly object gate = new object();
        static ShareJob current;
        const double Freeze = 3.0;

        public static ShareJob Get(string id) { var j = current; return j != null && j.Id == id ? j : null; }

        /// Picks resolution, fps and video bitrate for a size budget. Returns null when it can't fit.
        public static Dictionary<string, object> Plan(double seconds, int limitMB, int srcH)
        {
            int audioK = limitMB <= 10 ? 96 : 128;
            double totalK = limitMB * 8.0 * 1024 * 0.9 / Math.Max(1, seconds);
            int videoK = (int)Math.Min(12000, totalK - audioK);
            if (videoK < 250) return null;
            int h = videoK >= 3500 ? 1080 : videoK >= 1600 ? 720 : videoK >= 800 ? 540 : 480;
            h = Math.Min(h, srcH > 0 ? srcH : h);
            h -= h % 2;
            int fps = videoK >= 3000 ? 60 : 30;
            return new Dictionary<string, object> { { "videoK", videoK }, { "audioK", audioK }, { "h", h }, { "fps", fps } };
        }

        public static ShareJob Start(Config cfg, string video, string json, string outDir, Action<string> copied)
        {
            var req = Json.Parse(json);
            if (!(req is Dictionary<string, object>)) throw new ArgumentException("invalid share request");
            lock (gate)
            {
                if (current != null && current.State == "running") return null;
                current = new ShareJob();
            }
            var job = current;
            ThreadPool.QueueUserWorkItem(_ =>
            {
                string work = Path.Combine(Program.DataDir, "share");
                try
                {
                    if (Directory.Exists(work)) Directory.Delete(work, true);
                    Directory.CreateDirectory(work);
                    Run(cfg, job, video, req, work, outDir);
                    job.State = "done";
                    copied(job.Output);
                    Log.Info("shared " + job.Output + " (" + job.Bytes / 1024 + " KB)");
                }
                catch (Exception e) { job.Error = e.Message; job.State = "error"; Log.Info("share failed: " + e); }
                finally { try { Directory.Delete(work, true); } catch { } }
            });
            return job;
        }

        static void Run(Config cfg, ShareJob job, string video, object req, string work, string outDir)
        {
            double s = Json.Num(req, "start"), e = Json.Num(req, "end");
            int limit = (int)Json.Num(req, "limitMB"); if (limit <= 0) limit = 10;
            bool freeze = Json.Get(req, "freeze") is bool && (bool)Json.Get(req, "freeze");
            var tracks = ((Json.Get(req, "tracks") as System.Collections.IEnumerable) ?? new object[0]).Cast<object>().Select(t => Convert.ToInt32(t, Inv)).ToList();
            if (tracks.Count == 0) tracks.Add(0);
            if (e - s < 1) throw new Exception("Pick at least one second.");

            // callouts inside the range, written out as transparent PNGs
            var shots = new List<KeyValuePair<double, string>>();
            var ov = Json.Get(req, "overlays") as System.Collections.IEnumerable;
            if (freeze && ov != null)
                foreach (var o in ov)
                {
                    double t = Json.Num(o, "t");
                    string data = Json.Str(o, "png");
                    int comma = data.IndexOf(',');
                    if (t < s || t >= e || comma < 0) continue;
                    string p = Path.Combine(work, "ov" + shots.Count + ".png");
                    File.WriteAllBytes(p, Convert.FromBase64String(data.Substring(comma + 1)));
                    shots.Add(new KeyValuePair<double, string>(t - s, p));
                }
            shots = shots.OrderBy(x => x.Key).ToList();

            double dur = e - s, outDur = dur + shots.Count * Freeze;
            int srcH = (int)Json.Num(req, "height");
            var plan = Plan(outDur, limit, srcH);
            if (plan == null) throw new Exception("Too long for " + limit + " MB. Shorten it or pick a bigger size.");
            int fps = (int)plan["fps"], h = (int)plan["h"], videoK = (int)plan["videoK"], audioK = (int)plan["audioK"];
            job.Res = h + "p" + fps;

            // ---- filter graph ----
            var fc = new StringBuilder();
            int parts = shots.Count * 2 + 1;
            fc.Append("[0:v]fps=" + fps + ",format=yuv420p,split=" + parts + string.Concat(Enumerable.Range(0, parts).Select(i => "[s" + i + "]")) + ";");
            if (tracks.Count == 1) fc.Append("[0:a:" + tracks[0] + "]anull[am];");
            else fc.Append(string.Concat(tracks.Select(t => "[0:a:" + t + "]")) + "amix=inputs=" + tracks.Count + ":normalize=0:duration=longest[am];");
            fc.Append("[am]aresample=48000,asplit=" + (shots.Count + 1) + string.Concat(Enumerable.Range(0, shots.Count + 1).Select(i => "[a" + i + "]")) + ";");
            var concat = new StringBuilder();
            double prev = 0; int si = 0;
            for (int i = 0; i <= shots.Count; i++)
            {
                double end = i < shots.Count ? shots[i].Key : dur;
                fc.Append("[s" + si++ + "]trim=start=" + F(prev) + ":end=" + F(Math.Max(prev + 1.0 / fps, end)) + ",setpts=PTS-STARTPTS[v" + i + "];");
                fc.Append("[a" + i + "]atrim=start=" + F(prev) + ":end=" + F(Math.Max(prev + 0.02, end)) + ",asetpts=PTS-STARTPTS[x" + i + "];");
                concat.Append("[v" + i + "][x" + i + "]");
                if (i < shots.Count)
                {
                    int frames = (int)(Freeze * fps);
                    fc.Append("[s" + si++ + "]trim=start=" + F(end) + ":duration=" + F(1.0 / fps) + ",setpts=PTS-STARTPTS,loop=loop=" + (frames - 1) + ":size=1:start=0,setpts=N/" + fps + "/TB[fz" + i + "];");
                    fc.Append("[" + (i + 1) + ":v]format=rgba[ovs" + i + "];");
                    fc.Append("[fz" + i + "][ovs" + i + "]overlay=0:0:format=auto,format=yuv420p[f" + i + "];");
                    fc.Append("aevalsrc=exprs=0|0:channel_layout=stereo:sample_rate=48000:duration=" + F(Freeze) + "[z" + i + "];");
                    concat.Append("[f" + i + "][z" + i + "]");
                    prev = end;
                }
            }
            int n = shots.Count * 2 + 1;
            fc.Append(concat + "concat=n=" + n + ":v=1:a=1[cv][ca];[cv]scale=-2:" + h + ":flags=lanczos,format={FMT}[vout]");

            string inputs = "-ss " + F(s) + " -t " + F(dur) + " -i \"" + video + "\"" + string.Concat(shots.Select(x => " -i \"" + x.Value + "\""));
            Directory.CreateDirectory(outDir);
            string outp = Path.Combine(outDir, Path.GetFileNameWithoutExtension(video) + "_" + Clock(s) + "-" + Clock(e) + ".mp4");
            string tmp = Path.Combine(work, "out.mp4");

            string family = "x264";
            try { var p = Ff.PickEncoder(cfg, false); if (p != null) family = Ff.EncoderFamily(p); } catch { }
            long max = (long)limit * 1024 * 1024;
            for (int attempt = 0; attempt < 3; attempt++)
            {
                string enc, fmt;
                Encoder(family, videoK, out enc, out fmt);
                string args = "-hide_banner -loglevel error -y -nostats -progress pipe:1 " + inputs
                    + " -filter_complex \"" + fc.ToString().Replace("{FMT}", fmt) + "\" -map [vout] -map [ca] " + enc
                    + " -c:a aac -b:a " + audioK + "k -ac 2 -map_metadata -1 -map_chapters -1 -movflags +faststart \"" + tmp + "\"";
                string err;
                int rc = Encode(args, outDur, job, out err);
                if (rc != 0)
                {
                    if (family != "x264") { Log.Info("share: " + family + " failed, using x264: " + err); family = "x264"; continue; }
                    throw new Exception("FFmpeg failed: " + err.Split('\n').FirstOrDefault(l => l.Trim().Length > 0));
                }
                long size = new FileInfo(tmp).Length;
                if (size <= max * 0.98) break;
                if (attempt == 2) throw new Exception("Couldn't get it under " + limit + " MB. Try a shorter part.");
                videoK = (int)((videoK + audioK) * (max * 0.85 / size)) - audioK; // over budget: scale the bitrate down and redo once
                if (videoK < 200) throw new Exception("Too long for " + limit + " MB. Shorten it or pick a bigger size.");
            }
            try { if (File.Exists(outp)) File.Delete(outp); } catch { }
            outp = Ff.Publish(tmp, outp);
            job.Output = outp;
            job.Bytes = new FileInfo(outp).Length;
            job.Progress = 1;
        }

        static void Encoder(string family, int k, out string enc, out string fmt)
        {
            string rate = " -b:v " + k + "k -maxrate " + (k * 3 / 2) + "k -bufsize " + (k * 2) + "k";
            fmt = "nv12";
            switch (family)
            {
                case "nvenc": enc = "-c:v h264_nvenc -preset p5 -tune hq -rc vbr" + rate; fmt = "yuv420p"; break;
                case "qsv": enc = "-c:v h264_qsv -preset medium" + rate; break;
                case "amf": enc = "-c:v h264_amf -quality quality -rc vbr_peak" + rate; break;
                case "mf": enc = "-c:v h264_mf -hw_encoding 1 -b:v " + k + "k"; break;
                default: enc = "-c:v libx264 -preset faster" + rate; fmt = "yuv420p"; break;
            }
        }

        static int Encode(string args, double total, ShareJob job, out string err)
        {
            var psi = new ProcessStartInfo(Ff.Ffmpeg, args) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
            var sb = new StringBuilder();
            using (var p = Process.Start(psi))
            {
                Job.Assign(p);
                p.ErrorDataReceived += (o, e) => { if (e.Data != null) lock (sb) sb.AppendLine(e.Data); };
                p.BeginErrorReadLine();
                string line;
                while ((line = p.StandardOutput.ReadLine()) != null)
                {
                    if (line.StartsWith("out_time_us="))
                    {
                        long us;
                        if (long.TryParse(line.Substring(12), out us)) job.Progress = Math.Min(0.99, us / 1e6 / Math.Max(1, total));
                    }
                }
                p.WaitForExit();
                lock (sb) err = sb.ToString();
                return p.ExitCode;
            }
        }

        static string F(double d) { return d.ToString("0.###", Inv); }
        static string Clock(double s) { int t = (int)s; return (t / 60).ToString("00") + "m" + (t % 60).ToString("00"); }
    }
}

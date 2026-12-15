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

        /// Picks resolution, fps and video bitrate for a size budget (limitMB == 0 means full Original quality).
        /// Returns null when a finite budget cannot fit even at minimum readable bitrate.
        public static Dictionary<string, object> Plan(double seconds, int limitMB, int srcH)
        {
            if (limitMB <= 0)
            {
                int oh = srcH > 0 ? (srcH - srcH % 2) : 1080;
                return new Dictionary<string, object> { { "videoK", 10000 }, { "audioK", 160 }, { "h", oh }, { "fps", 60 } };
            }
            double totalK = limitMB * 8.0 * 1024 * 0.92 / Math.Max(1, seconds);
            int audioK = totalK < 1100 ? 64 : limitMB <= 10 ? 96 : 128;
            int videoK = (int)Math.Min(14000, totalK - audioK);
            if (videoK < 250) return null;
            int h = videoK >= 3000 ? 1080 : videoK >= 1100 ? 720 : videoK >= 550 ? 540 : 480;
            h = Math.Min(h, srcH > 0 ? srcH : h);
            h -= h % 2;
            // Spend bits on per-frame sharpness first: 30 fps below 4.5 Mbps gives 2x bits/frame for Discord 10 MB clips.
            int fps = videoK >= 4500 ? 60 : 30;
            return new Dictionary<string, object> { { "videoK", videoK }, { "audioK", audioK }, { "h", h }, { "fps", fps } };
        }

        public static ShareJob Start(Config cfg, string video, string json, string outDir, Action<string> copied)
        {
            return Start(cfg, video, json, outDir, copied, null);
        }

        public static ShareJob Start(Config cfg, string video, string json, string outDir, Action<string> copied, Action onFail)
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
                    Log.Info("shared " + job.Output + " (" + job.Bytes / 1024 + " KB)");
                    if (copied != null) ThreadPool.QueueUserWorkItem(__ => { try { copied(job.Output); } catch (Exception ce) { Log.Info("share callback: " + ce.Message); } });
                }
                catch (Exception e)
                {
                    job.Error = e.Message; job.State = "error"; Log.Info("share failed: " + e);
                    if (onFail != null) try { onFail(); } catch { }
                }
                finally { try { Directory.Delete(work, true); } catch { } }
            });
            return job;
        }

        static void ProbeVideoInfo(string video, out int audioCount, out string videoCodec, out double totalDur)
        {
            audioCount = 1; videoCodec = ""; totalDur = 0;
            try
            {
                if (string.IsNullOrEmpty(Ff.Ffprobe)) return;
                string o;
                if (Ff.Run(Ff.Ffprobe, "-v error -show_entries stream=codec_type,codec_name:format=duration -of json \"" + video + "\"", out o, 10000, false) != 0) return;
                var j = Json.Parse(o);
                if (j == null) return;
                totalDur = Json.Num(j, "format", "duration");
                int ac = 0;
                var streams = Json.Get(j, "streams") as System.Collections.IEnumerable;
                if (streams != null)
                {
                    foreach (var st in streams)
                    {
                        string ct = Json.Str(st, "codec_type");
                        if (ct == "audio") ac++;
                        else if (ct == "video" && videoCodec.Length == 0) videoCodec = Json.Str(st, "codec_name");
                    }
                }
                audioCount = ac;
            }
            catch { }
        }

        static void Run(Config cfg, ShareJob job, string video, object req, string work, string outDir)
        {
            if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) throw new Exception("FFmpeg not found.");
            double s = Math.Max(0, Json.Num(req, "start")), e = Json.Num(req, "end");
            int limit = Json.Get(req, "limitMB") != null ? (int)Json.Num(req, "limitMB") : 10;
            if (limit < 0) limit = 0;
            bool original = limit == 0;
            bool freeze = Json.Get(req, "freeze") is bool && (bool)Json.Get(req, "freeze");
            string stamp = (Json.Str(req, "stamp") ?? "").Trim();
            if (stamp.Length > 140) stamp = stamp.Substring(0, 140);
            bool hasStamp = stamp.Length > 0;
            int audioCount; string vCodec; double totalDur;
            ProbeVideoInfo(video, out audioCount, out vCodec, out totalDur);
            var tracks = ((Json.Get(req, "tracks") as System.Collections.IEnumerable) ?? new object[0]).Cast<object>()
                .Select(t => Convert.ToInt32(t, Inv)).Where(t => t >= 0 && t < audioCount).Distinct().OrderBy(t => t).ToList();
            if (tracks.Count == 0 && audioCount > 0) tracks.Add(0);
            bool hasAudio = tracks.Count > 0;
            if (e - s < 1) throw new Exception("Pick at least one second.");

            double dur = e - s;
            // callouts inside the range, written out as transparent PNGs (clamped away from segment edges)
            var shots = new List<KeyValuePair<double, string>>();
            var ov = Json.Get(req, "overlays") as System.Collections.IEnumerable;
            if (freeze && ov != null)
                foreach (var o in ov)
                {
                    double t = Json.Num(o, "t");
                    string data = Json.Str(o, "png");
                    int comma = data.IndexOf(',');
                    if (t < s || t >= e || comma < 0) continue;
                    double rel = Math.Max(0.05, Math.Min(dur - 0.1, t - s));
                    if (shots.Any(x => Math.Abs(x.Key - rel) < 0.08)) continue;
                    string p = Path.Combine(work, "ov" + shots.Count + ".png");
                    File.WriteAllBytes(p, Convert.FromBase64String(data.Substring(comma + 1)));
                    shots.Add(new KeyValuePair<double, string>(rel, p));
                }
            shots = shots.OrderBy(x => x.Key).ToList();

            double outDur = dur + shots.Count * Freeze;
            int srcH = (int)Json.Num(req, "height");
            var plan = Plan(outDur, limit, srcH);
            if (plan == null) throw new Exception("Too long for " + limit + " MB. Shorten it or pick a bigger size.");
            int fps = (int)plan["fps"], h = (int)plan["h"], videoK = (int)plan["videoK"], audioK = (int)plan["audioK"];
            job.Res = original ? (srcH > 0 ? srcH + "p" : "Original") : (h + "p" + fps);

            Directory.CreateDirectory(outDir);
            string slug = SanitizeSlug(Json.Str(req, "label"));
            string stem = slug.Length > 0 ? slug : Path.GetFileNameWithoutExtension(video);
            string outp = Path.Combine(outDir, stem + "_" + Clock(s) + "-" + Clock(e) + ".mp4");
            string tmp = Path.Combine(work, "out.mp4");
            long max = (long)limit * 1024 * 1024;

            // ---- Fast path 1: instant video stream copy (no re-encode!) ----
            // Always used for "Original" without drawings, and also for Discord/Nitro budgets when the source H.264
            // already fits under the size limit (0.2-1 s, 100% lossless original quality!).
            if (shots.Count == 0 && !hasStamp && (original || FitsForStreamCopy(video, vCodec, totalDur, dur, max)))
            {
                string copyArgs;
                if (!hasAudio)
                {
                    copyArgs = "-hide_banner -loglevel error -y -nostats -progress pipe:1 -ss " + F(s) + " -t " + F(dur)
                        + " -i \"" + video + "\" -map 0:v:0 -an -c:v copy -avoid_negative_ts make_zero -map_metadata -1 -map_chapters -1 -movflags +faststart \"" + tmp + "\"";
                }
                else if (tracks.Count == 1)
                {
                    copyArgs = "-hide_banner -loglevel error -y -nostats -progress pipe:1 -ss " + F(s) + " -t " + F(dur)
                        + " -i \"" + video + "\" -map 0:v:0 -map 0:a:" + tracks[0]
                        + " -c copy -avoid_negative_ts make_zero -map_metadata -1 -map_chapters -1 -movflags +faststart \"" + tmp + "\"";
                }
                else
                {
                    string amix = string.Concat(tracks.Select(t => "[0:a:" + t + "]")) + "amix=inputs=" + tracks.Count + ":normalize=0:duration=longest[am]";
                    copyArgs = "-hide_banner -loglevel error -y -nostats -progress pipe:1 -ss " + F(s) + " -t " + F(dur)
                        + " -i \"" + video + "\" -filter_complex \"" + amix + "\" -map 0:v:0 -map [am]"
                        + " -c:v copy -c:a aac -aac_coder fast -b:a " + audioK + "k -ac 2 -avoid_negative_ts make_zero -map_metadata -1 -map_chapters -1 -movflags +faststart \"" + tmp + "\"";
                }
                string cerr;
                if (Encode(copyArgs, dur, job, out cerr) == 0 && File.Exists(tmp))
                {
                    long csize = new FileInfo(tmp).Length;
                    if (csize > 0 && (original || csize <= max * 0.98))
                    {
                        PublishResult(tmp, outp, job);
                        return;
                    }
                }
                try { if (File.Exists(tmp)) File.Delete(tmp); } catch { }
            }

            // ---- Filter graphs ----
            string audioGraph = !hasAudio ? ""
                : tracks.Count == 1
                    ? ";[0:a:" + tracks[0] + "]anull[am]"
                    : ";" + string.Concat(tracks.Select(t => "[0:a:" + t + "]")) + "amix=inputs=" + tracks.Count + ":normalize=0:duration=longest[am]";

            string simpleFc = null, qsvFc = null;
            StringBuilder drawFc = null;
            bool needScale = srcH <= 0 || h < srcH;
            string stampFilter = hasStamp ? BuildStampFilter(stamp) : "";
            if (shots.Count == 0)
            {
                // Clean, direct filtergraph: zero split/trim/concat overhead and fast bicubic or GPU vpp_qsv scaling.
                string sc = needScale ? ",scale=-2:" + h + ":flags=bicubic" : "";
                simpleFc = "[0:v]fps=" + fps + sc + stampFilter + ",format={FMT}[vout]" + audioGraph;
                string qsvVpp = needScale ? "vpp_qsv=w=-1:h=" + h + ":framerate=" + fps : "vpp_qsv=framerate=" + fps;
                qsvFc = "[0:v]" + qsvVpp + "[vout]" + audioGraph;
            }
            else
            {
                drawFc = new StringBuilder();
                int parts = shots.Count * 2 + 1;
                // Scale BEFORE split so concat buffers frames at output resolution instead of multi-GB full source frames.
                string scIn = needScale ? ",scale=-2:" + h + ":flags=bicubic" : "";
                string scOv = needScale ? "scale=-2:" + h + ":flags=bicubic," : "";
                drawFc.Append("[0:v]fps=" + fps + scIn + ",format=yuv420p,split=" + parts + string.Concat(Enumerable.Range(0, parts).Select(i => "[s" + i + "]")) + ";");
                if (hasAudio)
                    drawFc.Append(audioGraph.TrimStart(';') + ";[am]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,asplit=" + (shots.Count + 1) + string.Concat(Enumerable.Range(0, shots.Count + 1).Select(i => "[a" + i + "]")) + ";");
                var concat = new StringBuilder();
                double prev = 0; int si = 0;
                for (int i = 0; i <= shots.Count; i++)
                {
                    double end = i < shots.Count ? shots[i].Key : dur;
                    drawFc.Append("[s" + si++ + "]trim=start=" + F(prev) + ":end=" + F(Math.Max(prev + 1.0 / fps, end)) + ",setpts=PTS-STARTPTS[v" + i + "];");
                    if (hasAudio)
                    {
                        drawFc.Append("[a" + i + "]atrim=start=" + F(prev) + ":end=" + F(Math.Max(prev + 0.02, end)) + ",asetpts=PTS-STARTPTS[x" + i + "];");
                        concat.Append("[v" + i + "][x" + i + "]");
                    }
                    else concat.Append("[v" + i + "]");
                    if (i < shots.Count)
                    {
                        int frames = (int)(Freeze * fps);
                        // trim=start=end,trim=end_frame=1 guarantees exactly 1 frame even at 30 fps (where 0.033 < 1/30).
                        drawFc.Append("[s" + si++ + "]trim=start=" + F(end) + ",trim=end_frame=1,setpts=PTS-STARTPTS,loop=loop=" + (frames - 1) + ":size=1:start=0,setpts=N/" + fps + "/TB[fz" + i + "];");
                        drawFc.Append("[" + (i + 1) + ":v]" + scOv + "format=rgba[ovs" + i + "];");
                        drawFc.Append("[fz" + i + "][ovs" + i + "]overlay=0:0:format=auto,format=yuv420p[f" + i + "];");
                        if (hasAudio)
                        {
                            drawFc.Append("aevalsrc=exprs=0|0:channel_layout=stereo:sample_rate=48000:duration=" + F(Freeze) + ",aformat=sample_fmts=fltp:channel_layouts=stereo[z" + i + "];");
                            concat.Append("[f" + i + "][z" + i + "]");
                        }
                        else concat.Append("[f" + i + "]");
                        prev = end;
                    }
                }
                int n = shots.Count * 2 + 1;
                if (hasAudio) drawFc.Append(concat + "concat=n=" + n + ":v=1:a=1[cv][ca];[cv]" + (hasStamp ? stampFilter.TrimStart(',') + "," : "") + "format={FMT}[vout]");
                else drawFc.Append(concat + "concat=n=" + n + ":v=1:a=0[cv];[cv]" + (hasStamp ? stampFilter.TrimStart(',') + "," : "") + "format={FMT}[vout]");
            }

            string baseInputs = "-ss " + F(s) + " -t " + F(dur) + " -i \"" + video + "\"" + string.Concat(shots.Select(x => " -i \"" + x.Value + "\""));

            string family = "x264";
            try { var p = Ff.PickEncoder(cfg, false); if (p != null) family = Ff.EncoderFamily(p); } catch { }
            bool tryQsvFullGpu = family == "qsv" && shots.Count == 0 && !hasStamp;
            string audioOut = !hasAudio ? "-an" : "-map " + (shots.Count == 0 ? "[am]" : "[ca]") + " -c:a aac -aac_coder fast -b:a " + audioK + "k -ac 2";

            bool ok = false;
            int sizeRetries = 0;
            for (int attempt = 0; attempt < 6; attempt++)
            {
                try { if (File.Exists(tmp)) File.Delete(tmp); } catch { }
                job.Progress = 0;
                string enc, fmt, hwIn = "", fc;
                Encoder(family, videoK, fps, out enc, out fmt);
                if (tryQsvFullGpu)
                {
                    hwIn = "-hwaccel qsv -hwaccel_output_format qsv ";
                    fc = qsvFc;
                }
                else
                {
                    hwIn = family != "x264" ? "-hwaccel auto " : "";
                    fc = (shots.Count == 0 ? simpleFc : drawFc.ToString()).Replace("{FMT}", fmt);
                }
                string args = "-hide_banner -loglevel error -y -nostats -progress pipe:1 " + hwIn + baseInputs
                    + " -filter_complex \"" + fc + "\" -map [vout] " + enc
                    + " " + audioOut + " -map_metadata -1 -map_chapters -1 -movflags +faststart \"" + tmp + "\"";
                string err;
                int rc = Encode(args, outDur, job, out err);
                if (rc != 0)
                {
                    if (tryQsvFullGpu) { Log.Info("share: full-gpu qsv decode/vpp failed, retrying standard qsv: " + err.Trim()); tryQsvFullGpu = false; continue; }
                    if (family != "x264") { Log.Info("share: " + family + " failed, using x264: " + err.Trim()); family = "x264"; continue; }
                    string errLine = (err ?? "").Split('\n').Select(l => l.Trim()).LastOrDefault(l => l.Length > 0);
                    throw new Exception("FFmpeg failed: " + (errLine ?? "exit " + rc));
                }
                long size = File.Exists(tmp) ? new FileInfo(tmp).Length : 0;
                if (size <= 0) throw new Exception("FFmpeg produced an empty clip.");
                if (original || size <= max * 0.98) { ok = true; break; }
                sizeRetries++;
                if (sizeRetries >= 3) throw new Exception("Couldn't get it under " + limit + " MB. Try a shorter part.");
                videoK = (int)((videoK + audioK) * (max * 0.88 / size)) - audioK; // over budget: scale bitrate down and redo
                if (videoK < 200) throw new Exception("Too long for " + limit + " MB. Shorten it or pick a bigger size.");
            }
            if (!ok || !File.Exists(tmp)) throw new Exception("Could not export clip.");
            PublishResult(tmp, outp, job);
        }

        static void PublishResult(string tmp, string outp, ShareJob job)
        {
            try { if (File.Exists(outp)) File.Delete(outp); } catch { }
            outp = Ff.Publish(tmp, outp);
            job.Output = outp;
            job.Bytes = new FileInfo(outp).Length;
            job.Progress = 1;
        }

        /// Escapes text for FFmpeg's drawtext filter inside a double-quoted -filter_complex argument.
        internal static string EscapeDrawtext(string s)
        {
            if (string.IsNullOrEmpty(s)) return "";
            var sb = new StringBuilder(s.Length + 16);
            foreach (char c in s)
            {
                if (c == '\r' || c == '\n' || c == '"') { sb.Append(' '); continue; }
                // Inside single-quoted FFmpeg drawtext values, backslashes are literal so \' breaks parsing;
                // substitute typographic apostrophe for safe rendering without filtergraph syntax errors.
                if (c == '\'') { sb.Append('\u2019'); continue; }
                if (c == '\\' || c == ':' || c == ',' || c == ';' || c == '[' || c == ']') sb.Append('\\');
                if (c == '%') sb.Append('%');
                sb.Append(c);
            }
            return sb.ToString();
        }

        internal static string BuildStampFilter(string stamp)
        {
            string fontsDir = Environment.GetFolderPath(Environment.SpecialFolder.Fonts);
            if (string.IsNullOrEmpty(fontsDir)) fontsDir = @"C:\Windows\Fonts";
            string fontPath = Path.Combine(fontsDir, "segoeuib.ttf");
            if (!File.Exists(fontPath)) fontPath = Path.Combine(fontsDir, "segoeui.ttf");
            string font = fontPath.Replace("\\", "/").Replace(":", @"\:");
            return ",drawtext=fontfile='" + font + "':text='" + EscapeDrawtext(stamp)
                + "':x=w-tw-16:y=h-th-14:fontsize=max(14\\,h/48):fontcolor=white@0.92:box=1:boxcolor=black@0.68:boxborderw=8";
        }

        static bool FitsForStreamCopy(string video, string videoCodec, double totalDur, double dur, long maxBytes)
        {
            try
            {
                if (!string.Equals(videoCodec, "h264", StringComparison.OrdinalIgnoreCase) || totalDur <= 0) return false;
                long fileLen = new FileInfo(video).Length;
                double est = (fileLen / totalDur) * dur;
                return est <= maxBytes * 0.92;
            }
            catch { return false; }
        }

        static void Encoder(string family, int k, int fps, out string enc, out string fmt)
        {
            int maxK = Math.Max(k + 100, k * 135 / 100);
            string rate = " -b:v " + k + "k -maxrate " + maxK + "k -bufsize " + (k * 2) + "k -g " + (fps * 2);
            fmt = "nv12";
            switch (family)
            {
                case "nvenc": enc = "-c:v h264_nvenc -preset p4 -tune hq -rc vbr -spatial-aq 1 -bf 2" + rate; fmt = "yuv420p"; break;
                case "qsv": enc = "-c:v h264_qsv -preset faster -bf 2" + rate; break;
                case "amf": enc = "-c:v h264_amf -quality balanced -rc vbr_peak" + rate; break;
                case "mf": enc = "-c:v h264_mf -hw_encoding 1 -b:v " + k + "k -g " + (fps * 2); break;
                default: enc = "-c:v libx264 -preset superfast -tune fastdecode" + rate; fmt = "yuv420p"; break;
            }
        }

        static int Encode(string args, double total, ShareJob job, out string err)
        {
            var psi = new ProcessStartInfo(Ff.Ffmpeg, args) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
            var sb = new StringBuilder();
            bool timedOut = false;
            using (var p = Process.Start(psi))
            {
                Job.Assign(p);
                // Interactive Share runs at Normal priority so Discord clips finish promptly even while Albion is open.
                p.ErrorDataReceived += (o, e) => { if (e.Data != null) lock (sb) sb.AppendLine(e.Data); };
                p.BeginErrorReadLine();
                // Safety watchdog: never allow a hung GPU encoder to zombie the Share lock forever
                using (var watchdog = new System.Threading.Timer(_ => { timedOut = true; try { if (!p.HasExited) p.Kill(); } catch { } }, null, 300000, Timeout.Infinite))
                {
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
                }
                lock (sb) err = timedOut ? "encoding timed out" : sb.ToString();
                return timedOut ? -1 : p.ExitCode;
            }
        }

        static string F(double d) { return d.ToString("0.###", Inv); }
        static string Clock(double s) { int t = (int)s; return (t / 60).ToString("00") + "m" + (t % 60).ToString("00"); }

        internal static string SanitizeSlug(string s)
        {
            if (string.IsNullOrEmpty(s)) return "";
            var sb = new StringBuilder();
            bool prevSep = false;
            foreach (char c in s.Trim())
            {
                if (char.IsLetterOrDigit(c)) { sb.Append(c); prevSep = false; }
                else if ((c == ' ' || c == '-' || c == '_') && sb.Length > 0 && !prevSep) { sb.Append('_'); prevSep = true; }
                if (sb.Length >= 42) break;
            }
            return sb.ToString().Trim('_');
        }
    }
}

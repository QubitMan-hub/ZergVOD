// Headless end-to-end test + resource measurement:
//   GankCam.exe --test <seconds> <windowExeRegex> [gameExeForTrack2] [outDir]
using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;

namespace GankCam
{
    static class SelfTest
    {
        public static int Run(Config cfg, string[] args)
        {
            int secs = args.Length > 1 ? int.Parse(args[1]) : 30;
            if (args.Length > 2) cfg.CaptureWindowExe = args[2];
            if (args.Length > 3 && args[3].Length > 0) cfg.GameExe = args[3];
            if (args.Length > 4) cfg.OutputDir = args[4];
            var res = new StringBuilder();
            Action<string> say = s => { res.AppendLine(s); Log.Info("test: " + s); };

            if (!Ff.Locate(cfg)) { say("ffmpeg not found"); Write(res); return 2; }
            var sw = Stopwatch.StartNew();
            var pipe = Ff.PickEncoder(cfg, true);
            say("encoder: " + (pipe == null ? "none" : pipe.Name) + " (probe " + sw.ElapsedMilliseconds + " ms)");
            var rec = new Recorder(cfg);
            if (!rec.Arm()) { say("arm failed: " + rec.LastError); Write(res); return 3; }
            var me = Process.GetCurrentProcess();
            var ff = rec.FfmpegProcess;
            Thread.Sleep(3000);
            rec.StartSession();
            say("session started");

            // sample CPU/RAM for the rest of the run
            TimeSpan ffCpu0 = ff.TotalProcessorTime, meCpu0 = me.TotalProcessorTime;
            var t0 = DateTime.UtcNow;
            long ffPeak = 0, mePeak = 0, ffSum = 0; int n = 0;
            for (int i = 0; i < secs; i++)
            {
                Thread.Sleep(1000);
                if (i == secs / 2) { rec.AddMarker(); say("marker at +" + i + " s"); }
                if (ff.HasExited) { say("ffmpeg died: " + rec.Tail()); break; }
                rec.Tick();
                ff.Refresh(); me.Refresh();
                ffPeak = Math.Max(ffPeak, ff.WorkingSet64); mePeak = Math.Max(mePeak, me.WorkingSet64);
                ffSum += ff.WorkingSet64; n++;
                if (i % 5 == 4) say("audio: " + rec.AudioStatus);
            }
            double wall = (DateTime.UtcNow - t0).TotalSeconds * Environment.ProcessorCount;
            if (!ff.HasExited)
            {
                ff.Refresh(); me.Refresh();
                say(string.Format("ffmpeg  CPU {0:0.0}% of all cores, RAM avg {1} MB, peak {2} MB",
                    100 * (ff.TotalProcessorTime - ffCpu0).TotalSeconds / wall, ffSum / Math.Max(1, n) / 1048576, ffPeak / 1048576));
                say(string.Format("GankCam CPU {0:0.0}% of all cores, RAM peak {1} MB (private {2} MB)",
                    100 * (me.TotalProcessorTime - meCpu0).TotalSeconds / wall, mePeak / 1048576, me.PrivateMemorySize64 / 1048576));
            }

            sw.Restart();
            string clip = rec.SaveClip(Math.Min(cfg.BufferSeconds, secs));
            say("clip: " + (clip ?? "FAILED " + rec.LastError) + " (" + sw.ElapsedMilliseconds + " ms)");
            rec.StopSession();
            rec.Disarm();
            for (int i = 0; i < 600 && rec.PendingBuilds > 0; i++) Thread.Sleep(100);
            string sdir = Path.Combine(cfg.ResolvedOutputDir, "Sessions");
            if (Directory.Exists(sdir)) foreach (var f in Directory.GetFiles(sdir, "*.mp4")) say("session file: " + f);
            Write(res);
            return clip != null ? 0 : 1;
        }

        static void Write(StringBuilder sb)
        {
            File.WriteAllText(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "GankCam.test.txt"), sb.ToString());
        }
    }
}

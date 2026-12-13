// Measures the render-to-loopback delay before the recorder opens its audio pipes.
using System;
using System.Diagnostics;
using System.Drawing;
using System.Windows.Forms;
using System.Threading.Tasks;
using System.Text.RegularExpressions;
using System.Globalization;
using System.IO;
using System.Media;
using System.Security.Cryptography;
using System.Text;
using System.Threading;

namespace ZergVOD
{
    static class AudioSync
    {
        const int Rate = 48000, MaxMs = 200;
        static string lastDevice;
        static int lastSystem, lastGame;
        static readonly object gate = new object();

        static string FileFor(string device, int fps)
        {
            string key;
            using (var sha = SHA256.Create())
                key = BitConverter.ToString(sha.ComputeHash(Encoding.UTF8.GetBytes(device))).Replace("-", "");
            return Path.Combine(Program.DataDir, "audio-sync-v2-" + key + "-" + fps + ".txt");
        }

        /// Silent and instant: uses explicit settings, else a saved fine-tune for this output device, else the
        /// capture timestamps (already in step to within a frame or two). Nothing is shown or played while you play.
        public static void Get(Config cfg, int fps, out int systemMs, out int gameMs)
        {
            systemMs = cfg.SystemAudioAdvanceMs;
            gameMs = cfg.GameAudioAdvanceMs;
            if (systemMs != 0 || gameMs != 0) return;
            lock (gate)
            {
                try
                {
                    string device = CaptureSource.ResolvedDeviceId(0, cfg.OutputDeviceId);
                    if (string.IsNullOrEmpty(device)) return;
                    string profile = device + "|" + fps;
                    if (profile == lastDevice) { systemMs = lastSystem; gameMs = lastGame; return; }
                    string file = FileFor(device, fps);
                    int mix = 0, game = 0;
                    if (File.Exists(file))
                    {
                        var lines = File.ReadAllLines(file);
                        if (!(lines.Length == 2 && int.TryParse(lines[0], out mix) && int.TryParse(lines[1], out game)
                            && mix >= -MaxMs && mix <= MaxMs && game >= -MaxMs && game <= MaxMs)) mix = game = 0;
                    }
                    lastDevice = profile; systemMs = lastSystem = mix; gameMs = lastGame = game;
                }
                catch (Exception e) { Log.Info("audio sync: " + e.Message); }
            }
        }

        /// Optional fine-tune from Settings (never automatic): flashes a small square and plays a short soft tone,
        /// then saves the measured delays for this output device. Returns a message for the user.
        public static string Calibrate(Config cfg)
        {
            if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) return "FFmpeg is needed first.";
            string device = CaptureSource.ResolvedDeviceId(0, cfg.OutputDeviceId);
            if (string.IsNullOrEmpty(device)) return "No sound output device found.";
            int fps = cfg.Fps > 0 ? cfg.Fps : 60;
            int mix = 0, game = 0; bool measured = false;
            var worker = new Thread(() => { try { measured = Measure(device, fps, out mix, out game); } catch (Exception e) { Log.Info("audio sync probe: " + e.Message); } });
            worker.IsBackground = true;
            worker.SetApartmentState(ApartmentState.STA);
            worker.Start();
            worker.Join();
            if (!measured) return "Couldn't hear the test tone. Check that your speakers or headset are on, then try again.";
            foreach (int f in new[] { 30, 60 }) File.WriteAllLines(FileFor(device, f), new[] { mix.ToString(CultureInfo.InvariantCulture), game.ToString(CultureInfo.InvariantCulture) });
            lock (gate) lastDevice = null;
            Log.Info("audio sync fine-tuned: system " + mix + " ms, game " + game + " ms");
            return "Audio sync fine-tuned (" + mix + " ms). It applies from the next recording.";
        }

        static bool Measure(string device, int fps, out int mixMs, out int gameMs)
        {
            mixMs = gameMs = 0;
            var mix = new CaptureSource("sync output", SourceKind.SystemLoopback, null, device);
            int pid;
            using (var self = Process.GetCurrentProcess()) pid = self.Id;
            var app = new CaptureSource("sync process", SourceKind.Process, () => pid);
            short[] cue = new short[Rate / 20];
            using (var wave = new MemoryStream())
            using (var writer = new BinaryWriter(wave))
            {
                writer.Write(Encoding.ASCII.GetBytes("RIFF")); writer.Write(36 + cue.Length * 2);
                writer.Write(Encoding.ASCII.GetBytes("WAVEfmt ")); writer.Write(16); writer.Write((short)1); writer.Write((short)1);
                writer.Write(Rate); writer.Write(Rate * 2); writer.Write((short)2); writer.Write((short)16);
                writer.Write(Encoding.ASCII.GetBytes("data")); writer.Write(cue.Length * 2);
                for (int i = 0; i < cue.Length; i++)
                {
                    double t = i / (double)Rate, envelope = Math.Sin(Math.PI * i / cue.Length);
                    cue[i] = (short)(700 * envelope * envelope * Math.Sin(2 * Math.PI * (650 * t + 10000 * t * t)));
                    writer.Write(cue[i]);
                }
                wave.Position = 0;
                using (var player = new SoundPlayer(wave))
                {
                    player.Load();
                    mix.Start(); app.Start();
                    try
                    {
                        var wait = Stopwatch.StartNew();
                        while (!mix.Status.StartsWith("capturing") || !app.Status.StartsWith("capturing"))
                        {
                            if (wait.ElapsedMilliseconds >= 1200) return false;
                            Thread.Sleep(10);
                        }
                        using (var marker = new SyncMarker())
                        {
                            marker.Show();
                            DateTime origin = ProcessScan.PreciseUtcNow();
                            long originFrame = PcmBuffer.NowFrame();
                            string filter = "gfxcapture=hwnd=" + ((ulong)marker.Handle.ToInt64()).ToString(CultureInfo.InvariantCulture) + ":max_framerate=" + fps
                                + Recorder.VideoClock(origin) + ",hwdownload,format=bgra,format=gray,signalstats,"

                                + "metadata=print:key=lavfi.signalstats.YAVG:file=-:direct=1";
                            var capture = Task.Run(() =>
                            {
                                string trace;
                                int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -nostats -loglevel warning -filter_complex \"" + filter + "\" -t 3.2 -f null -", out trace, 5000);
                                var samples = Regex.Matches(trace, @"pts_time:([0-9.]+)[^\r\n]*\r?\n(?:lavfi\.signalstats\.YAVG=)([0-9.]+)");
                                if (rc != 0 || samples.Count < 2) return -1.0;
                                double dark = double.Parse(samples[0].Groups[2].Value, CultureInfo.InvariantCulture);
                                foreach (Match sample in samples)
                                    if (double.Parse(sample.Groups[2].Value, CultureInfo.InvariantCulture) > dark + 20)
                                        return double.Parse(sample.Groups[1].Value, CultureInfo.InvariantCulture);
                                Log.Info("audio sync visual cue missing");
                                return -1.0;
                            });
                            var elapsed = Stopwatch.StartNew();
                            long soundFrame = 0;
                            while (!capture.IsCompleted)
                            {
                                bool cueDue = elapsed.ElapsedMilliseconds >= 2200;
                                int shade = elapsed.ElapsedMilliseconds / 20 % 2 == 0 ? 30 : 32;
                                marker.BackColor = cueDue && elapsed.ElapsedMilliseconds < 2450
                                    ? Color.Silver : Color.FromArgb(shade, shade, shade);
                                marker.Update();
                                Application.DoEvents();
                                if (cueDue && soundFrame == 0)
                                {
                                    soundFrame = PcmBuffer.NowFrame();
                                    player.Play();
                                }
                                Thread.Sleep(12);
                            }
                            double videoTime = capture.Result;
                            if (soundFrame == 0 || videoTime < 0) return false;
                            Thread.Sleep(MaxMs + 80);
                            int mixDelay = FindCue(mix.Buffer, cue, soundFrame);
                            int appDelay = FindCue(app.Buffer, cue, soundFrame);
                            if (mixDelay < 0 || appDelay < 0) { Log.Info("audio sync cue missing: " + mixDelay + ", " + appDelay); return false; }
                            int videoDelay = (int)Math.Round(1000 * videoTime - (soundFrame - originFrame) / 48.0);
                            mixMs = mixDelay - videoDelay;
                            gameMs = appDelay - videoDelay;
                            return Math.Abs(mixMs) <= MaxMs && Math.Abs(gameMs) <= MaxMs && device == CaptureSource.ResolvedDeviceId(0, device);
                        }
                    }
                    finally { mix.Stop(); app.Stop(); }
                }
            }
        }

        sealed class SyncMarker : Form
        {
            protected override bool ShowWithoutActivation { get { return true; } }
            protected override CreateParams CreateParams
            {
                get { var p = base.CreateParams; p.ExStyle |= 0x08000000; return p; } // WS_EX_NOACTIVATE
            }
            public SyncMarker()
            {
                Text = "ZergVODSync" + Guid.NewGuid().ToString("N");
                FormBorderStyle = FormBorderStyle.None;
                ShowInTaskbar = true;
                StartPosition = FormStartPosition.Manual;
                var area = Screen.PrimaryScreen.WorkingArea;
                Bounds = new Rectangle(area.Right - 64, area.Bottom - 32, 64, 32);
                BackColor = Color.FromArgb(30,30,30);
            }
        }

        static int FindCue(PcmBuffer buffer, short[] cue, long start)
        {
            int max = MaxMs * 48;
            byte[] pcm = new byte[(max + cue.Length) * 4];
            buffer.Read(pcm, start);
            double reference = 0, best = 0;
            int bestOffset = -1;
            for (int i = 0; i < cue.Length; i += 8) reference += (double)cue[i] * cue[i];
            for (int offset = 0; offset <= max; offset += 2)
            {
                double dot = 0, energy = 0;
                for (int i = 0; i < cue.Length; i += 8)
                {
                    int pos = (offset + i) * 4;
                    int sample = (short)(pcm[pos] | pcm[pos + 1] << 8);
                    dot += (double)cue[i] * sample;
                    energy += (double)sample * sample;
                }
                double score = energy > 0 ? dot / Math.Sqrt(energy * reference) : 0;
                if (score > best) { best = score; bestOffset = offset; }
            }
            return best >= 0.75 ? (int)Math.Round(bestOffset / 48.0) : -1;
        }
    }
}

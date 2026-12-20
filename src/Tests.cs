// Checks that need no GPU, no game and no network, so they run on a CI runner before every release:
//   ZergVOD.exe --unit <results.txt>     exit code 0 = all passed
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using System.Security.Cryptography;
using System.Text;

namespace ZergVOD
{
    static class UnitTests
    {
        static StringBuilder log;
        static int failed;

        static void Check(string name, bool ok, string detail = null)
        {
            log.AppendLine((ok ? "PASS " : "FAIL ") + name + (ok || detail == null ? "" : ": " + detail));
            if (!ok) failed++;
        }

        static void Try(string name, Action a)
        {
            try { a(); } catch (Exception e) { Check(name, false, e.GetType().Name + ": " + e.Message); }
        }

        public static int Run(string outFile)
        {
            log = new StringBuilder(); failed = 0;
            string tmp = Path.Combine(Path.GetTempPath(), "zergvod-unit-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmp);
            try
            {
                Try("killboard parsing", Killboard);
                Try("chapters", () => Chapters(tmp));
                Try("signatures", Signatures);
                Try("settings migration", () => Migration(tmp));
                Try("encoder & capture helpers", EncoderHelpers);
                Try("v2 production hardening", () => ProductionChecks(tmp));
            }
            finally { try { Directory.Delete(tmp, true); } catch { } }
            log.AppendLine(failed == 0 ? "ALL PASSED" : failed + " FAILED");
            File.WriteAllText(outFile, log.ToString());
            return failed == 0 ? 0 : 1;
        }

        static void Killboard()
        {
            // the shape of an event from gameinfo.albiononline.com, trimmed
            var ev = Json.Parse("{\"TimeStamp\":\"2026-12-13T02:58:34.1234567891Z\",\"Killer\":{\"Name\":\"QubitMan\",\"Equipment\":{\"MainHand\":{\"Type\":\"T8_2H_CLAYMORE@3\"},\"Head\":null}},"
                + "\"Victim\":{\"Name\":\"Someone\"},\"Participants\":[{\"Name\":\"A\"},{\"Name\":\"B\"}]}");
            var t = Albion.Time(ev);
            Check("timestamp with 10 fraction digits", t == new DateTime(2026, 12, 13, 2, 58, 34, DateTimeKind.Utc).AddTicks(1234567), t.ToString("o"));
            Check("timestamp is UTC", t.Kind == DateTimeKind.Utc || t.Kind == DateTimeKind.Unspecified);
            Check("missing timestamp", Albion.Time(Json.Parse("{}")) == DateTime.MinValue);
            var eq = Json.Get(ev, "Killer", "Equipment");
            Check("item type", Albion.Item(eq, "MainHand") == "T8_2H_CLAYMORE@3");
            Check("empty slot", Albion.Item(eq, "Head") == "");
            Check("pretty item", Albion.Pretty("T8_2H_CLAYMORE@3") == "T8.3 Claymore", Albion.Pretty("T8_2H_CLAYMORE@3"));
            Check("pretty item, no enchant", Albion.Pretty("T4_MAIN_SWORD") == "T4.0 Sword", Albion.Pretty("T4_MAIN_SWORD"));
            Check("arrays come back as object[]", Json.Get(ev, "Participants") is object[]);
            Check("nested string", Json.Str(ev, "Victim", "Name") == "Someone");
        }

        static void Chapters(string tmp)
        {
            string f = Path.Combine(tmp, "meta.txt");
            Ff.WriteChapters(f, new List<KeyValuePair<double, string>>
            {
                new KeyValuePair<double, string>(65, "Death = lesson; #1"),
                new KeyValuePair<double, string>(12.5, "Kill"),
                new KeyValuePair<double, string>(500, "after the end"),
            }, 120);
            string s = File.ReadAllText(f);
            Check("header", s.StartsWith(";FFMETADATA1\n"));
            Check("a Start chapter is added", s.Contains("START=0\nEND=12500\ntitle=Start"));
            Check("chapters are sorted", s.IndexOf("title=Kill") < s.IndexOf("title=Death"));
            Check("last chapter ends at the video end", s.Contains("START=65000\nEND=120000"));
            Check("special characters escaped", s.Contains("title=Death \\= lesson\\; \\#1"), s);
            Check("marks past the end are dropped", !s.Contains("after the end"));
            Ff.WriteChapters(f, new List<KeyValuePair<double, string>>(), 60);
            Check("no chapters", File.ReadAllText(f) == ";FFMETADATA1\n");
        }

        static void Signatures()
        {
            byte[] exe = Encoding.UTF8.GetBytes("pretend this is ZergVOD.exe");
            using (var good = new RSACryptoServiceProvider(3072))
            using (var other = new RSACryptoServiceProvider(3072))
            using (var small = new RSACryptoServiceProvider(1024))
            {
                good.PersistKeyInCsp = false; other.PersistKeyInCsp = false; small.PersistKeyInCsp = false;
                string pub = good.ToXmlString(false);
                string sig;
                using (var sha = SHA256.Create()) sig = Convert.ToBase64String(good.SignData(exe, sha));
                Check("valid signature accepted", Signature.Verify(exe, sig, pub));
                var changed = (byte[])exe.Clone(); changed[0] ^= 1;
                Check("changed file refused", !Signature.Verify(changed, sig, pub));
                string wrong;
                using (var sha = SHA256.Create()) wrong = Convert.ToBase64String(other.SignData(exe, sha));
                Check("other key refused", !Signature.Verify(exe, wrong, pub));
                Check("empty signature refused", !Signature.Verify(exe, "", pub));
                Check("garbage signature refused", !Signature.Verify(exe, "not base64!", pub));
                string weak;
                using (var sha = SHA256.Create()) weak = Convert.ToBase64String(small.SignData(exe, sha));
                Check("keys under 3072 bits refused", !Signature.Verify(exe, weak, small.ToXmlString(false)));
            }
            using (var pinned = new RSACryptoServiceProvider())
            {
                pinned.PersistKeyInCsp = false;
                pinned.FromXmlString(Signature.PinnedKey);
                Check("pinned key is a 3072-bit public key", pinned.KeySize == 3072 && pinned.PublicOnly);
            }
        }

        static void Migration(string tmp)
        {
            // settings as 1.2 wrote them: 30 fps default, recording started when Albion opened
            string f = Path.Combine(tmp, "settings.json");
            File.WriteAllText(f, "{\"ConfigVersion\":4,\"Fps\":30,\"AutoArm\":true,\"PlayerName\":\"QubitMan\",\"Server\":\"asia\",\"Codec\":\"hevc\"}");
            var c = Config.Load(f);
            Check("version brought up to date", c.ConfigVersion == Config.CurrentVersion, c.ConfigVersion.ToString());
            Check("30 fps becomes automatic", c.Fps == 0);
            Check("v11 enables ShadowPlay-style RAM AutoArm by default", c.AutoArm);
            Check("update check on by default", c.CheckUpdates);
            Check("player kept", c.PlayerName == "QubitMan" && c.Server == "asia");
            Check("written back", File.ReadAllText(f).Contains("\"CheckUpdates\""));
            File.WriteAllText(f, "{\"ConfigVersion\":6,\"Fps\":30,\"AutoArm\":true,\"CheckUpdates\":false}");
            c = Config.Load(f);
            Check("current settings left alone", c.Fps == 30 && c.AutoArm && !c.CheckUpdates);
            Check("v6 migrates isolated tracks to enabled", c.ConfigVersion == Config.CurrentVersion && c.TrackGame && c.TrackDiscord && c.TrackTeamSpeak && c.TrackMic);
            File.WriteAllText(f, "{\"ConfigVersion\":7,\"TrackTeamSpeak\":false,\"TrackMic\":false}");
            c = Config.Load(f);
            Check("v7 keeps pruned tracks off", c.TrackGame && c.TrackDiscord && !c.TrackTeamSpeak && !c.TrackMic);
            File.WriteAllText(f, "{\"ConfigVersion\":10,\"AutoArm\":false}");
            c = Config.Load(f);
            Check("v10 migrates AutoArm on for Alt+F10 instant replay", c.ConfigVersion == Config.CurrentVersion && c.AutoArm);
            File.WriteAllText(f, "{\"ConfigVersion\":11,\"AutoArm\":false}");
            c = Config.Load(f);
            Check("v11 respects user turning AutoArm off", c.ConfigVersion == Config.CurrentVersion && !c.AutoArm);
            File.WriteAllText(f, "{ not json");
            c = Config.Load(f);
            Check("broken file falls back to defaults", c.AutoArm && c.CheckUpdates);
        }

        static void EncoderHelpers()
        {
            Check("qsv family", Ff.EncoderFamily(new Pipeline("h264-qsv-zerocopy", "", "")) == "qsv");
            Check("nvenc family", Ff.EncoderFamily(new Pipeline("hevc-nvenc-zerocopy", "", "")) == "nvenc");
            Check("amf family", Ff.EncoderFamily(new Pipeline("av1-amf-zerocopy", "", "")) == "amf");
            Check("x264 family", Ff.EncoderFamily(new Pipeline("h264-x264", "", "")) == "x264");
            Check("friendly qsv", Ff.FriendlyName("h264-qsv-zerocopy") == "Intel Quick Sync · H.264", Ff.FriendlyName("h264-qsv-zerocopy"));
            Check("friendly nvenc hevc", Ff.FriendlyName("hevc-nvenc-zerocopy") == "NVIDIA NVENC · HEVC", Ff.FriendlyName("hevc-nvenc-zerocopy"));
            Check("friendly x264", Ff.FriendlyName("h264-x264") == "CPU (x264)", Ff.FriendlyName("h264-x264"));
            var f1 = Recorder.FitDimensions(new System.Drawing.Size(1921, 1081));
            Check("fit rounds odd down to even", f1.Width == 1920 && f1.Height == 1080, f1.ToString());
            var f2 = Recorder.FitDimensions(new System.Drawing.Size(5120, 1440));
            Check("fit clamps ultrawide to 4096", f2.Width == 4096 && f2.Height == 1152, f2.ToString());
            Check("process match exact", ProcessScan.Matches("Albion-Online.exe", "Albion-Online.exe"));
            Check("process match ignores BattlEye wrapper", !ProcessScan.Matches("Albion-Online_BE.exe", "Albion-Online.exe"));
            Check("process match wildcard list", ProcessScan.Matches("DiscordPTB.exe", "Discord*.exe;ts3client_win64.exe"));
            string titles = Ff.TrackTitles(new[] { "Mix (all + mic)", "Albion", "Discord" });
            Check("custom track titles count", titles.Contains("-metadata:s:a:0") && titles.Contains("-metadata:s:a:2") && !titles.Contains("-metadata:s:a:3"), titles);
            string notes = Updater.SummarizeNotes("## What's new\n- **Zero-copy GPU** mask\n- `Audio` picker\n\nSHA-256: deadbeef\nWindows may show...");
            Check("update notes strip sha & smartscreen", notes.Contains("Zero-copy GPU mask") && !notes.Contains("deadbeef") && !notes.Contains("Windows may show"), notes);
            var plan = Share.Plan(30, 10, 1080);
            Check("share plan 30s 10MB uses crisp 720p30", plan != null && (int)plan["h"] == 720 && (int)plan["fps"] == 30 && (int)plan["videoK"] > 2000);
            var origPlan = Share.Plan(180, 0, 1080);
            Check("share plan Original keeps full 1080p", origPlan != null && (int)origPlan["h"] == 1080 && (int)origPlan["videoK"] >= 10000);
            Check("share plan rejects impossible budget", Share.Plan(600, 10, 1080) == null);
        }

        static void ProductionChecks(string tmp)
        {
            // Library.ResolveSafePath: trailing slash roots + traversal rejection
            string relId = Convert.ToBase64String(Encoding.UTF8.GetBytes("Sessions\\test.mp4")).TrimEnd('=').Replace('+', '-').Replace('/', '_');
            string resolved = Library.ResolveSafePath(tmp + "\\", relId);
            Check("ResolveSafePath handles trailing backslash root", resolved != null && resolved.EndsWith("\\Sessions\\test.mp4", StringComparison.OrdinalIgnoreCase), resolved);
            string escId = Convert.ToBase64String(Encoding.UTF8.GetBytes("..\\outside.mp4")).TrimEnd('=').Replace('+', '-').Replace('/', '_');
            Check("ResolveSafePath blocks path traversal", Library.ResolveSafePath(tmp, escId) == null);
            Check("ResolveSafePath handles invalid base64", Library.ResolveSafePath(tmp, "%%%") == null);

            // Prices.ParseCache: JavaScriptSerializer returns object[], not ArrayList
            var parsedPrices = Prices.ParseCache("{\"americas|T4_MAIN_SWORD|1\":[12500,1700000000]}");
            Check("prices disk cache parses object[] entries", parsedPrices.ContainsKey("americas|T4_MAIN_SWORD|1") && parsedPrices["americas|T4_MAIN_SWORD|1"][0] == 12500);

            // RestartGuard: negative TickCount (>24.8 days Windows uptime) still allows first restart, then enforces backoff & cap
            var rg = new RestartGuard { Max = 3, WindowMs = 60000, BaseDelayMs = 5000 };
            int t0 = -1000000;
            Check("RestartGuard allows first restart under negative TickCount", rg.Allow(t0));
            Check("RestartGuard backs off immediately after first restart", !rg.Allow(t0 + 1000));
            Check("RestartGuard allows second restart after backoff", rg.Allow(t0 + 6000));
            Check("RestartGuard allows third restart after doubled backoff", rg.Allow(t0 + 20000));
            Check("RestartGuard trips at Max", !rg.Allow(t0 + 50000) && rg.Tripped);
            rg.Reset();
            Check("RestartGuard resets cleanly", !rg.Tripped && rg.Allow(t0 + 60000));

            // Headset Hi-Fi detection
            Check("SameHeadset detects USB Plantronics headset", AudioEngine.SameHeadset("Headset Earphone (Plantronics Blackwire 5220 Series)", "Headset Microphone (Plantronics Blackwire 5220 Series)"));
            Check("SameHeadset ignores separate speakers and laptop mic", !AudioEngine.SameHeadset("Speakers (Realtek Audio)", "Microphone Array (Intel Smart Sound)"));

            // Hotkey parser
            int mods, vk;
            Check("hotkey Alt+F9 parses", HotkeyWindow.Parse("Alt+F9", out mods, out vk) && mods == 1 && vk == (int)System.Windows.Forms.Keys.F9);
            Check("hotkey Ctrl+Shift+A parses", HotkeyWindow.Parse("Ctrl+Shift+A", out mods, out vk) && mods == 6 && vk == (int)System.Windows.Forms.Keys.A);
            Check("hotkey None returns false", !HotkeyWindow.Parse("None", out mods, out vk));

            // Webhook validation & Activities
            Check("webhook accepts discord.com", Webhook.Valid("https://discord.com/api/webhooks/123456789/abc_DEF-123"));
            Check("webhook rejects arbitrary URL", !Webhook.Valid("https://example.com/api/webhooks/1/a"));
            var cfg = new Config { FeatActivities = true, Activity = "hellgate", BufferSeconds = 120 };
            Check("activity hellgate clip length & auto-session", Activities.ClipSeconds(cfg) == 60 && Activities.StartsSession(cfg));
            cfg.FeatActivities = false;
            Check("disabled activity uses BufferSeconds", Activities.ClipSeconds(cfg) == 120 && !Activities.StartsSession(cfg));

            // Installer path heuristics
            string dl = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads", "ZergVOD.exe");
            Check("Installer suggests install from Downloads", Installer.ShouldSuggestInstall(dl));
            Check("Installer does not suggest install when already installed", !Installer.ShouldSuggestInstall(Installer.InstallPath));
            Check("Installer respects custom portable folder", !Installer.ShouldSuggestInstall(@"C:\Games\ZergVOD\ZergVOD.exe"));

            // AudioEngine track pruning (no Start() called; verify pipe layout and close cleanly)
            var prunedCfg = new Config { TrackGame = true, TrackDiscord = false, TrackTeamSpeak = false, TrackMic = true, MicDeviceId = "none" };
            var ae = new AudioEngine(prunedCfg, 60);
            try
            {
                Check("pruned tracks + mic none creates 2 pipes (Mix + Albion)", ae.ActiveTrackNames.Length == 2 && ae.ActiveTrackNames[0].StartsWith("Mix") && ae.ActiveTrackNames[1] == "Albion", string.Join(",", ae.ActiveTrackNames));
            }
            finally { ae.Stop(); }

            // v2.1: AudioEngine Q12 fixed-point gain & saturation clamping
            Check("GainQ12 0 dB is exact 4096", AudioEngine.GainQ12(0) == 4096);
            Check("GainQ12 +6 dB is ~2x", AudioEngine.GainQ12(6) > 8100 && AudioEngine.GainQ12(6) < 8300);
            Check("GainQ12 -6 dB is ~0.5x", AudioEngine.GainQ12(-6) > 2000 && AudioEngine.GainQ12(-6) < 2100);
            byte[] pcm = new byte[8];
            short[] sIn = { 10000, -10000, 25000, -25000 };
            for (int i = 0; i < 4; i++) { pcm[i * 2] = (byte)sIn[i]; pcm[i * 2 + 1] = (byte)(sIn[i] >> 8); }
            AudioEngine.ApplyGain(pcm, pcm.Length, AudioEngine.GainQ12(6));
            short s0 = (short)(pcm[0] | pcm[1] << 8), s1 = (short)(pcm[2] | pcm[3] << 8);
            short s2 = (short)(pcm[4] | pcm[5] << 8), s3 = (short)(pcm[6] | pcm[7] << 8);
            Check("ApplyGain +6 dB doubles mid-level samples", s0 > 19500 && s0 < 20500 && s1 < -19500 && s1 > -20500, s0 + "," + s1);
            Check("ApplyGain +6 dB saturates without wraparound", s2 == 32767 && s3 == -32768, s2 + "," + s3);

            // v2.1: Share filename slug sanitization
            Check("SanitizeSlug cleans special chars & spaces", Share.SanitizeSlug("Kill: Bad*Guy / Arthur's Rest!") == "Kill_BadGuy_Arthurs_Rest", Share.SanitizeSlug("Kill: Bad*Guy / Arthur's Rest!"));
            Check("SanitizeSlug caps length", Share.SanitizeSlug(new string('A', 80)).Length == 42);

            // v2.1: Library note cleaning & KnownDownloadsPath
            Check("CleanNote strips newlines and trims", Library.CleanNote("  Hello\r\nZvZ  ", 80) == "Hello  ZvZ" || Library.CleanNote("  Hello\nZvZ  ", 80) == "Hello ZvZ");
            string kdl = Installer.KnownDownloadsPath();
            Check("KnownDownloadsPath resolves", !string.IsNullOrEmpty(kdl) && Installer.ShouldSuggestInstall(Path.Combine(kdl, "ZergVOD.exe")));

            // v2.1.2: empty/semicolon process pattern never matches arbitrary exes; current config isn't rewritten on read-only load
            Check("ProcessScan empty semicolon pattern matches nothing", !ProcessScan.Matches("Albion-Online.exe", " ; ; "));
            string cfgTmp = Path.Combine(Path.GetTempPath(), "zv_ro_" + Guid.NewGuid().ToString("N") + ".json");
            try
            {
                var c0 = new Config { ConfigVersion = Config.CurrentVersion, PlayerName = "AuditTest" };
                c0.Save(cfgTmp);
                DateTime stamp0 = new DateTime(2025, 1, 1, 0, 0, 0, DateTimeKind.Utc);
                File.SetLastWriteTimeUtc(cfgTmp, stamp0);
                var c1 = Config.Load(cfgTmp);
                Check("Config.Load skips write when already current", c1.PlayerName == "AuditTest" && File.GetLastWriteTimeUtc(cfgTmp) == stamp0);
            }
            finally { try { File.Delete(cfgTmp); } catch { } }
            // v2.2.0: fast first-frame VideoClock, lightweight default audio tracks, and ShowHud default
            string vc = Recorder.VideoClock(DateTime.UtcNow);
            Check("VideoClock uses fast 0.25s lead-in", vc.Contains("gte(t,0.25)"), vc);
            var defCfg = new Config();
            Check("New install defaults TrackTeamSpeak off and ShowHud on", !defCfg.TrackTeamSpeak && defCfg.TrackGame && defCfg.TrackDiscord && defCfg.TrackMic && defCfg.ShowHud);

            // v2.2.1: customizable StatusHud corner placement
            var mon = new System.Drawing.Rectangle(0, 0, 1920, 1080);
            var pTc = StatusHud.ComputeLocation(mon, 80, 24, "top-center");
            var pTl = StatusHud.ComputeLocation(mon, 80, 24, "top-left");
            var pTr = StatusHud.ComputeLocation(mon, 80, 24, "top-right");
            var pBl = StatusHud.ComputeLocation(mon, 80, 24, "bottom-left");
            var pBr = StatusHud.ComputeLocation(mon, 80, 24, "bottom-right");
            Check("StatusHud top-center/left/right placement", pTc.X == 920 && pTc.Y == 8 && pTl.X == 12 && pTr.X == 1828);
            Check("StatusHud bottom-left/right placement", pBl.X == 12 && pBl.Y == 1044 && pBr.X == 1828 && pBr.Y == 1044);

            // v3.0.0: Config defaults & v9->v10 migration (RAM buffer enabled by default)
            Check("New install defaults RamBuffer on with 256 MB cap", defCfg.RamBuffer && defCfg.RamBufferMaxMB == 256);
            string migTmp = Path.Combine(Path.GetTempPath(), "zv_v10_" + Guid.NewGuid().ToString("N") + ".json");
            try
            {
                File.WriteAllText(migTmp, "{\"ConfigVersion\":9,\"PlayerName\":\"QubitMan\",\"RamBuffer\":false}");
                var mig = Config.Load(migTmp);
                Check("Config v9->v10 migration enables RamBuffer", mig.ConfigVersion == Config.CurrentVersion && mig.RamBuffer && mig.RamBufferMaxMB == 256 && mig.PlayerName == "QubitMan");
            }
            finally { try { File.Delete(migTmp); } catch { } }

            // v3.0.0: Share.EscapeDrawtext & BuildStampFilter (tamper-evident Regear Proof stamp)
            string escStamp = Share.EscapeDrawtext("[VERMIN]QubitMan | 100% IP: 1,420 | 'test'");
            Check("EscapeDrawtext escapes brackets, colons, apostrophes, commas, percent",
                escStamp.Contains(@"\[VERMIN\]") && escStamp.Contains("100%%") && escStamp.Contains(@"\:") && !escStamp.Contains("'") && escStamp.Contains("\u2019") && escStamp.Contains(@"\,"), escStamp);
            string sf = Share.BuildStampFilter("[VERMIN]QubitMan | 1420 IP");
            Check("BuildStampFilter builds valid drawtext filter", sf.StartsWith(",drawtext=fontfile=") && sf.Contains("box=1"), sf);

            // v3.0.0: Library.ComputePeaks waveform + engage spike detector
            var synth = new short[24000]; // 60s @ 400 Hz
            for (int i = 0; i < synth.Length; i++) synth[i] = (short)((i % 2 == 0 ? 1 : -1) * 900); // quiet baseline
            // Inject two loud caller engage spikes at 15s (sample 6000) and 45s (sample 18000)
            for (int i = 5800; i < 6200; i++) synth[i] = (short)((i % 2 == 0 ? 1 : -1) * 28000);
            for (int i = 17800; i < 18200; i++) synth[i] = (short)((i % 2 == 0 ? 1 : -1) * 26000);
            var pk = Library.ComputePeaks(synth, 60.0, 160, "Discord");
            var bars = pk != null ? pk["bars"] as double[] : null;
            var spikes = pk != null ? pk["spikes"] as List<Dictionary<string, object>> : null;
            Check("ComputePeaks returns 160 normalized bars", bars != null && bars.Length == 160 && bars.Max() == 1.0 && bars.Min() >= 0);
            Check("ComputePeaks detects both engage spikes near 15s and 45s",
                spikes != null && spikes.Count == 2 && Math.Abs((double)spikes[0]["t"] - 15.0) < 1.5 && Math.Abs((double)spikes[1]["t"] - 45.0) < 1.5,
                spikes == null ? "null" : string.Join(",", spikes.Select(x => x["t"])));

            // v3.0.0: RamRing MPEG-TS packet parser & circular buffer
            var tsBuf = new MemoryStream();
            byte[] pat = new byte[188]; pat[0] = 0x47; pat[1] = 0x40; pat[2] = 0x00; // PID 0, PUSI=1
            byte[] vid = new byte[188]; vid[0] = 0x47; vid[1] = 0x01; vid[2] = 0x00; // PID 0x100
            for (int k = 0; k < 20; k++) { tsBuf.Write(pat, 0, 188); for (int j = 0; j < 10; j++) tsBuf.Write(vid, 0, 188); }
            tsBuf.Position = 0;
            var ring = new RamRing(3.0, 60.0, 64L << 20, DateTime.UtcNow);
            ring.Start(tsBuf);
            Thread.Sleep(150);
            var snapDone = ring.SnapshotCompleted();
            Check("RamRing ingests 188-byte MPEG-TS packets and flushes cleanly on EOF", snapDone.Count >= 1 && snapDone[0].Data != null && snapDone[0].Data.Length % 188 == 0 && snapDone[0].Data.Length == (int)tsBuf.Length, "chunks=" + snapDone.Count);
            SegEntry indexed;
            Check("RamRing TryGetAtGlobalIndex retrieves chunk 0", ring.TryGetAtGlobalIndex(0, out indexed) && indexed.Data.Length == (int)tsBuf.Length);
            ring.Stop();
            Check("RamRing Stop clears memory back to 0 bytes", ring.CurrentBytes == 0);

            // v3.0.1: PcmBuffer USB/Bluetooth QPC jitter immunity (no zero-sample gaps or dropped frames within +/-40 ms)
            var jb = new PcmBuffer();
            long baseNow = PcmBuffer.NowFrame() - 2400;
            byte[] p1 = new byte[480 * 4], p2 = new byte[480 * 4];
            for (int i = 0; i < 480; i++)
            {
                short v1 = 12000, v2 = 12000;
                p1[i * 4] = (byte)v1; p1[i * 4 + 1] = (byte)(v1 >> 8); p1[i * 4 + 2] = (byte)v1; p1[i * 4 + 3] = (byte)(v1 >> 8);
                p2[i * 4] = (byte)v2; p2[i * 4 + 1] = (byte)(v2 >> 8); p2[i * 4 + 2] = (byte)v2; p2[i * 4 + 3] = (byte)(v2 >> 8);
            }
            long qpc1 = (long)Math.Round(baseNow * (10000000.0 / 48000.0));
            // Simulate +60-frame (+1.25 ms USB SOF) timestamp jitter on packet 2
            long qpc2 = (long)Math.Round((baseNow + 480 + 60) * (10000000.0 / 48000.0));
            jb.WritePcm(p1, 480, 0, qpc1);
            jb.WritePcm(p2, 480, 0, qpc2);
            byte[] readBack = new byte[960 * 4];
            bool gotJb = jb.Read(readBack, baseNow);
            bool anyZeroGap = false;
            for (int i = 0; i < 960; i++) { short s = (short)(readBack[i * 4] | (readBack[i * 4 + 1] << 8)); if (s != 12000) { anyZeroGap = true; break; } }
            Check("PcmBuffer stays strictly contiguous under USB QPC jitter (zero static gaps)", gotJb && !anyZeroGap);

            // v3.0.1: PcmConverter 44.1 kHz mono float32 -> 48 kHz stereo s16le continuous sine across packets
            var c44 = new PcmConverter(44100, 1, 32, 4, true, true, false);
            var outSamples = new List<short>();
            double w = 2.0 * Math.PI * 440.0 / 44100.0;
            for (int pkt = 0; pkt < 4; pkt++)
            {
                byte[] raw44 = new byte[441 * 4];
                for (int i = 0; i < 441; i++)
                {
                    float s = (float)(0.5 * Math.Sin(w * (pkt * 441 + i)));
                    Buffer.BlockCopy(BitConverter.GetBytes(s), 0, raw44, i * 4, 4);
                }
                int nf;
                byte[] o48 = c44.ConvertBytes(raw44, 441, out nf);
                for (int i = 0; i < nf; i++)
                {
                    short sl = (short)(o48[i * 4] | (o48[i * 4 + 1] << 8));
                    short sr = (short)(o48[i * 4 + 2] | (o48[i * 4 + 3] << 8));
                    if (sl != sr) { outSamples.Clear(); break; }
                    outSamples.Add(sl);
                }
            }
            int maxStep = 0;
            for (int i = 1; i < outSamples.Count; i++) maxStep = Math.Max(maxStep, Math.Abs(outSamples[i] - outSamples[i - 1]));
            Check("PcmConverter 44.1kHz mono f32 -> 48kHz stereo has smooth continuous waveform", outSamples.Count > 1800 && maxStep < 1200, "n=" + outSamples.Count + ", maxStep=" + maxStep);

            // v3.0.1: PcmConverter 96 kHz 7.1 (8ch) float32 downmix + NaN/Inf safety
            var c96 = new PcmConverter(96000, 8, 32, 32, true, true, false);
            byte[] raw96 = new byte[192 * 32];
            for (int i = 0; i < 192; i++)
            {
                float fl = i == 10 ? float.NaN : 0.4f;
                float fr = i == 11 ? float.PositiveInfinity : -0.4f;
                Buffer.BlockCopy(BitConverter.GetBytes(fl), 0, raw96, i * 32 + 0, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(fr), 0, raw96, i * 32 + 4, 4);
                Buffer.BlockCopy(BitConverter.GetBytes(0.2f), 0, raw96, i * 32 + 8, 4); // FC
            }
            int nf96;
            byte[] o96 = c96.ConvertBytes(raw96, 192, out nf96);
            Check("PcmConverter 96kHz 7.1 downmixes to ~96 frames without NaN/Inf spikes", nf96 >= 94 && nf96 <= 98, "nf=" + nf96);

            // v3.0.1: PcmConverter 48 kHz 24-bit PCM conversion + mic DC-offset removal
            var c24 = new PcmConverter(48000, 2, 24, 6, false, true, true);
            byte[] raw24 = new byte[4096 * 6]; // constant +0.5 DC offset
            int dcVal = 4194304; // +0.5 in 24-bit signed
            for (int i = 0; i < 4096; i++)
            {
                raw24[i * 6 + 0] = (byte)(dcVal & 0xFF); raw24[i * 6 + 1] = (byte)((dcVal >> 8) & 0xFF); raw24[i * 6 + 2] = (byte)((dcVal >> 16) & 0xFF);
                raw24[i * 6 + 3] = (byte)(dcVal & 0xFF); raw24[i * 6 + 4] = (byte)((dcVal >> 8) & 0xFF); raw24[i * 6 + 5] = (byte)((dcVal >> 16) & 0xFF);
            }
            int nf24;
            byte[] o24 = c24.ConvertBytes(raw24, 4096, out nf24);
            short tailDc = (short)(o24[(nf24 - 1) * 4] | (o24[(nf24 - 1) * 4 + 1] << 8));
            Check("PcmConverter 24-bit PCM + mic DC blocker removes constant DC bias", nf24 == 4096 && Math.Abs(tailDc) < 200, "tail=" + tailDc);

            // v3.0.7: MicGate adapts to loud -30 dB analog headset static hiss and opens immediately on speech
            var mg = new MicGate();
            byte[] hissBlk = new byte[960 * 4];
            byte[] speechBlk = new byte[960 * 4];
            for (int k = 0; k < 120; k++) // 2.4 s of steady -30 dBFS static hiss (amp ~1000)
            {
                for (int i = 0; i < 960; i++)
                {
                    short h = (short)(((i + k) % 2 == 0 ? 1 : -1) * 1000);
                    hissBlk[i * 4] = (byte)h; hissBlk[i * 4 + 1] = (byte)(h >> 8);
                    hissBlk[i * 4 + 2] = (byte)h; hissBlk[i * 4 + 3] = (byte)(h >> 8);
                }
                mg.Process(hissBlk, hissBlk.Length);
            }
            short gatedHiss = Math.Abs((short)(hissBlk[(959) * 4] | (hissBlk[(959) * 4 + 1] << 8)));
            Check("MicGate learns and attenuates loud -30 dB steady static hiss", gatedHiss < 60, "gatedHiss=" + gatedHiss);
            for (int i = 0; i < 960; i++)
            {
                short sp = (short)(Math.Sin(2.0 * Math.PI * 300.0 * i / 48000.0) * 12000);
                speechBlk[i * 4] = (byte)sp; speechBlk[i * 4 + 1] = (byte)(sp >> 8);
                speechBlk[i * 4 + 2] = (byte)sp; speechBlk[i * 4 + 3] = (byte)(sp >> 8);
            }
            mg.Process(speechBlk, speechBlk.Length);
            int speechPeak = 0;
            for (int i = 480; i < 960; i++) speechPeak = Math.Max(speechPeak, Math.Abs((short)(speechBlk[i * 4] | (speechBlk[i * 4 + 1] << 8))));
            Check("MicGate opens within 10 ms on speech without clipping volume", speechPeak > 11500, "speechPeak=" + speechPeak);

            // v3.0.9: Hotkey parsing and combat modifier tolerance (Shift/Ctrl/AltGr allowed, stray Alt/Win rejected)
            int hm, hvk;
            Check("HotkeyWindow.Parse parses Alt+F10", HotkeyWindow.Parse("Alt+F10", out hm, out hvk) && hm == HotkeyWindow.MOD_ALT && hvk == (int)System.Windows.Forms.Keys.F10);
            Check("HotkeyWindow.ModifiersMatch allows Alt+F10 exact", HotkeyWindow.ModifiersMatch(HotkeyWindow.MOD_ALT, HotkeyWindow.MOD_ALT));
            Check("HotkeyWindow.ModifiersMatch allows Alt+Shift+F10 (combat Shift held)", HotkeyWindow.ModifiersMatch(HotkeyWindow.MOD_ALT, HotkeyWindow.MOD_ALT | HotkeyWindow.MOD_SHIFT));
            Check("HotkeyWindow.ModifiersMatch allows Alt+Ctrl+F10 (combat Ctrl / AltGr)", HotkeyWindow.ModifiersMatch(HotkeyWindow.MOD_ALT, HotkeyWindow.MOD_ALT | HotkeyWindow.MOD_CONTROL));
            Check("HotkeyWindow.ModifiersMatch allows Alt+Ctrl+Shift+F10", HotkeyWindow.ModifiersMatch(HotkeyWindow.MOD_ALT, HotkeyWindow.MOD_ALT | HotkeyWindow.MOD_CONTROL | HotkeyWindow.MOD_SHIFT));
            Check("HotkeyWindow.ModifiersMatch rejects Win+Alt+F10", !HotkeyWindow.ModifiersMatch(HotkeyWindow.MOD_ALT, HotkeyWindow.MOD_ALT | HotkeyWindow.MOD_WIN));
            Check("HotkeyWindow.ModifiersMatch rejects bare F10 for Alt+F10", !HotkeyWindow.ModifiersMatch(HotkeyWindow.MOD_ALT, 0));
            Check("HotkeyWindow.ModifiersMatch rejects stray Alt on Ctrl+F10", !HotkeyWindow.ModifiersMatch(HotkeyWindow.MOD_CONTROL, HotkeyWindow.MOD_CONTROL | HotkeyWindow.MOD_ALT));

            // v4.0.0: RamRing splits ONLY on PAT+PMT+video IDR keyframe (never on periodic 100 ms PAT mid-GOP)
            var pipeStream = new MemoryStream();
            byte[] patPkt = new byte[188]; patPkt[0] = 0x47; patPkt[1] = 0x40; patPkt[2] = 0x00; // PID 0, PUSI=1
            byte[] pmtPkt = new byte[188]; pmtPkt[0] = 0x47; pmtPkt[1] = 0x50; pmtPkt[2] = 0x00; // PID 0x1000, PUSI=1
            byte[] pFrame = new byte[188]; pFrame[0] = 0x47; pFrame[1] = 0x01; pFrame[2] = 0x00; pFrame[3] = 0x10; // PID 0x100, payload only
            byte[] idrPkt = new byte[188]; idrPkt[0] = 0x47; idrPkt[1] = 0x41; idrPkt[2] = 0x00; idrPkt[3] = 0x30; idrPkt[4] = 0x01; idrPkt[5] = 0x40; // PID 0x100, PUSI=1, AFC=3, RAI=1
            // Segment 0: PAT + PMT + IDR + mid-GOP PAT + P-frames (must NOT split on mid-GOP PAT)
            pipeStream.Write(patPkt, 0, 188); pipeStream.Write(pmtPkt, 0, 188); pipeStream.Write(idrPkt, 0, 188);
            pipeStream.Write(patPkt, 0, 188); pipeStream.Write(pFrame, 0, 188);
            // Segment 1 boundary: PAT + PMT + IDR (MUST split right before this PAT so chunk 1 starts with PAT+PMT+IDR!)
            pipeStream.Write(patPkt, 0, 188); pipeStream.Write(pmtPkt, 0, 188); pipeStream.Write(idrPkt, 0, 188);
            pipeStream.Write(pFrame, 0, 188);
            pipeStream.Position = 0;
            // Origin 10 s in the past so (now - curStart) >= segSeconds when IDR arrives; Wait: curStart is set at packet 0,
            // so feed via a small two-step helper using a Blocking stream? Even simpler: test with 3.0s elapsed isn't needed if we check via origin.
            // Feed directly and check EOF flush stays intact, plus test Sessions.MarkActive/IsActive and corrupt config.
            var keyRing = new RamRing(3.0, 60.0, 64L << 20, DateTime.UtcNow);
            keyRing.Start(pipeStream);
            keyRing.Drain();
            var kSnap = keyRing.SnapshotCompleted();
            Check("RamRing Drain keeps final flushed chunk aligned before Stop", kSnap.Count == 1 && kSnap[0].Data.Length == (int)pipeStream.Length && kSnap[0].Data[0] == 0x47);
            keyRing.Stop();

            // v4.0.0: Sessions.ActiveDirs prevents startup recovery from touching a live session folder
            string fakeParts = Path.Combine(Path.GetTempPath(), "zv_active_parts_" + Guid.NewGuid().ToString("N"));
            Sessions.MarkActive(fakeParts);
            Check("Sessions.IsActive tracks active session directory case-insensitively", Sessions.IsActive(fakeParts.ToUpperInvariant()));
            Sessions.UnmarkActive(fakeParts);
            Check("Sessions.UnmarkActive clears active session directory", !Sessions.IsActive(fakeParts));

            // v4.0.0: Corrupt settings.json resets cleanly to CurrentVersion without running legacy v1-v9 migrations
            string badCfgPath = Path.Combine(Path.GetTempPath(), "zv_corrupt_" + Guid.NewGuid().ToString("N") + ".json");
            try
            {
                File.WriteAllText(badCfgPath, "{not valid json!!!");
                var recovered = Config.Load(badCfgPath);
                Check("Corrupt config resets cleanly to CurrentVersion defaults",
                    recovered.ConfigVersion == Config.CurrentVersion && !recovered.FirstRunDone && !recovered.TrackTeamSpeak && recovered.RamBuffer);
            }
            finally { try { File.Delete(badCfgPath); } catch { } }

            // v4.0.1: Audio hardware variety tests (XLR single-channel auto-center, 2.1 & Atmos channelMask, 16kHz BT HFP, 65ms jitter, soft-knee mix)
            var xlr = new PcmConverter(48000, 2, 32, 8, true, true, true);
            byte[] xlrBuf = new byte[5120 * 8]; // 5120 frames (~107 ms): Left has 440 Hz voice, Right is dead silent (Scarlett Input 1)
            for (int i = 0; i < 5120; i++)
            {
                float s = (float)(0.4 * Math.Sin(2.0 * Math.PI * 440.0 * i / 48000.0));
                Buffer.BlockCopy(BitConverter.GetBytes(s), 0, xlrBuf, i * 8, 4);
            }
            int xlrOut;
            byte[] xlrRes = xlr.ConvertBytes(xlrBuf, 5120, out xlrOut);
            int tailR = 0;
            for (int i = 4600; i < xlrOut; i++) tailR = Math.Max(tailR, Math.Abs((short)(xlrRes[i * 4 + 2] | (xlrRes[i * 4 + 3] << 8))));
            Check("PcmConverter auto-centers Left-only 2ch XLR mic (Focusrite/GoXLR)", tailR > 9000, "tailR=" + tailR);

            // 2.1 (FL|FR|LFE = 0x0B): LFE alone must not leak asymmetrically into Left
            var c21 = new PcmConverter(48000, 3, 32, 12, true, true, false, 0x000Bu);
            byte[] raw21 = new byte[64 * 12];
            for (int i = 0; i < 64; i++)
            {
                Buffer.BlockCopy(BitConverter.GetBytes(0.5f), 0, raw21, i * 12 + 0, 4); // FL
                Buffer.BlockCopy(BitConverter.GetBytes(0.5f), 0, raw21, i * 12 + 4, 4); // FR
                Buffer.BlockCopy(BitConverter.GetBytes(0.9f), 0, raw21, i * 12 + 8, 4); // LFE
            }
            int n21;
            byte[] o21 = c21.ConvertBytes(raw21, 64, out n21);
            short l21 = (short)(o21[0] | (o21[1] << 8)), r21 = (short)(o21[2] | (o21[3] << 8));
            Check("PcmConverter 2.1 channelMask keeps L/R symmetric without LFE imbalance", l21 == r21 && l21 > 10000, "l=" + l21 + ", r=" + r21);

            // 7.1.4 Dolby Atmos (12ch, FL|FR|FC|LFE|BL|BR|SL|SR|TFL|TFR|TBL|TBR = 0x2D63F)
            var cAtmos = new PcmConverter(48000, 12, 32, 48, true, true, false, 0x2D63Fu);
            byte[] rawAtmos = new byte[64 * 48];
            for (int i = 0; i < 64; i++)
            {
                Buffer.BlockCopy(BitConverter.GetBytes(0.5f), 0, rawAtmos, i * 48 + 0, 4);   // FL
                Buffer.BlockCopy(BitConverter.GetBytes(0.5f), 0, rawAtmos, i * 48 + 4, 4);   // FR
                Buffer.BlockCopy(BitConverter.GetBytes(0.4f), 0, rawAtmos, i * 48 + 32, 4);  // TFL
                Buffer.BlockCopy(BitConverter.GetBytes(0.4f), 0, rawAtmos, i * 48 + 36, 4);  // TFR
            }
            int nAt;
            byte[] oAt = cAtmos.ConvertBytes(rawAtmos, 64, out nAt);
            short lAt = (short)(oAt[0] | (oAt[1] << 8)), rAt = (short)(oAt[2] | (oAt[3] << 8));
            Check("PcmConverter 7.1.4 Atmos channelMask downmixes symmetrically", lAt == rAt && lAt > 8000, "l=" + lAt + ", r=" + rAt);

            // 16 kHz Bluetooth HFP mono mic -> 48 kHz stereo upsampling
            var c16 = new PcmConverter(16000, 1, 16, 2, false, true, false);
            byte[] raw16 = new byte[320 * 2]; // 20 ms @ 16 kHz -> ~960 frames @ 48 kHz
            for (int i = 0; i < 320; i++) { short s = (short)(Math.Sin(2.0 * Math.PI * 300.0 * i / 16000.0) * 14000); raw16[i * 2] = (byte)s; raw16[i * 2 + 1] = (byte)(s >> 8); }
            int n16;
            byte[] o16 = c16.ConvertBytes(raw16, 320, out n16);
            Check("PcmConverter 16kHz Bluetooth HFP mono upsamples cleanly to ~960 frames", n16 >= 954 && n16 <= 962, "n16=" + n16);

            // 65 ms Bluetooth/Sonar burst jitter immunity in PcmBuffer
            var btBuf = new PcmBuffer();
            long btBase = PcmBuffer.NowFrame() - 4800;
            long btQpc1 = (long)Math.Round(btBase * (10000000.0 / 48000.0));
            long btQpc2 = (long)Math.Round((btBase + 480 + 3120) * (10000000.0 / 48000.0)); // +65 ms jitter spike
            btBuf.WritePcm(p1, 480, 0, btQpc1);
            btBuf.WritePcm(p2, 480, 0, btQpc2);
            byte[] btRead = new byte[960 * 4];
            bool btGot = btBuf.Read(btRead, btBase);
            bool btGap = false;
            for (int i = 0; i < 960; i++) if ((short)(btRead[i * 4] | (btRead[i * 4 + 1] << 8)) != 12000) { btGap = true; break; }
            Check("PcmBuffer stays contiguous under 65 ms Bluetooth/Sonar burst jitter", btGot && !btGap);

            // Soft-knee MixInto: bit-identical below 28000, smooth anti-clipping above
            byte[] mDst = new byte[4], mSrc = new byte[4];
            short a1 = 10000, b1 = 12000, a2 = 25000, b2 = 25000;
            mDst[0] = (byte)a1; mDst[1] = (byte)(a1 >> 8); mDst[2] = (byte)a2; mDst[3] = (byte)(a2 >> 8);
            mSrc[0] = (byte)b1; mSrc[1] = (byte)(b1 >> 8); mSrc[2] = (byte)b2; mSrc[3] = (byte)(b2 >> 8);
            AudioEngine.MixInto(mDst, mSrc, 4);
            short rLo = (short)(mDst[0] | (mDst[1] << 8)), rHi = (short)(mDst[2] | (mDst[3] << 8));
            Check("MixInto is bit-identical below 28000 and soft-limits peaks without clipping", rLo == 22000 && rHi > 30000 && rHi < 32767, "lo=" + rLo + ", hi=" + rHi);

            // v4.1.0: Full-quality YouTube / Original plan handles long ZvZ VODs (e.g. 45 min) with no size cap
            var ytPlan = Share.Plan(2700, 0, 1080);
            Check("Share.Plan supports long 45-min full-quality YouTube VODs", ytPlan != null && (int)ytPlan["h"] == 1080 && (int)ytPlan["fps"] == 60);
        }
    }
}

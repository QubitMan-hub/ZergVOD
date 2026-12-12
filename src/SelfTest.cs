// Headless end-to-end test + resource measurement:
//   ZergVOD.exe --test <seconds> <windowExeRegex> [gameExeForTrack2] [outDir]
using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Collections.Generic;
using System.Text;
using System.Threading;

namespace ZergVOD
{
    static class SelfTest
    {
        /// ZergVOD.exe --test-fallback <seconds> <windowExe> <gameExe> <outDir>
        /// Runs the tray app's restart handling against a recorder. With ZERGVOD_FAKE_BLACK=1 the picture counts as black
        /// (exclusive fullscreen): expect one restart into screen mode and no loop. With ZERGVOD_STRESS_RESTART=1 every
        /// tick asks for a restart: expect the guard to stop after its limit. Never saves settings.
        public static int RunFallback(Config cfg, string[] args)
        {
            int secs = int.Parse(args[1]);
            cfg.CaptureWindowExe = args[2]; cfg.GameExe = args[3]; cfg.OutputDir = args[4];
            cfg.ScreenFallback = true; // in memory only
            var res = new StringBuilder();
            Action<string> say = s => { res.AppendLine(s); Log.Info("test: " + s); };
            if (!Ff.Locate(cfg)) { say("ffmpeg not found"); Write(res); return 2; }
            var rec = new Recorder(cfg);
            if (!rec.Arm()) { say("arm failed: " + rec.LastError); Write(res); return 3; }
            var guard = new RestartGuard();
            int restarts = 0; bool tripped = false;
            for (int i = 0; i < secs; i++)
            {
                Thread.Sleep(1000);
                if (!rec.Tick()) { say("capture stopped: " + rec.Tail()); rec.Disarm(); Write(res); return 1; }
                if (!rec.RestartWanted) continue;
                if (guard.Allow(Environment.TickCount))
                {
                    restarts++; say("restart " + restarts + " at +" + i + " s (screen mode " + Recorder.ScreenMode + ")");
                    rec.Disarm();
                    if (!rec.Arm()) { say("restart failed: " + rec.LastError); Write(res); return 1; }
                }
                else if (guard.Tripped) { if (!tripped) say("restart limit reached at +" + i + " s"); tripped = true; rec.ClearRestart(); }
            }
            rec.Disarm();
            bool stress = Recorder.StressRestart;
            bool pass = stress ? (tripped && restarts <= guard.Max) : (restarts <= 2 && !tripped);
            if (Recorder.FakeBlack && !stress) pass = restarts == 1 && Recorder.ScreenMode && !tripped;
            say("restarts: " + restarts + ", limit reached: " + tripped + ", screen mode: " + Recorder.ScreenMode + " => " + (pass ? "PASS" : "FAIL"));
            Write(res);
            return pass ? 0 : 1;
        }

        /// ZergVOD.exe --test-replay <windowExe> <outDir> [player] [server]
        /// Replays real killboard events (public API) through the real feature code: automatic clips cut from a live
        /// recording (event times moved to 30 s ago), silver pricing (Albion Data Project), and ZvZ battle linking
        /// at the events' real times. Without a player it picks the killer of a recent guild kill. Settings are not saved.
        public static int RunReplay(Config cfg, string[] args)
        {
            cfg.CaptureWindowExe = args[1]; cfg.GameExe = args[1]; cfg.OutputDir = args[2];
            cfg.Server = args.Length > 4 ? args[4] : (string.IsNullOrEmpty(cfg.Server) ? "asia" : cfg.Server);
            cfg.FeatAutoClips = true; cfg.FeatSilver = true; cfg.FeatBattles = true;
            cfg.FeatStats = false; cfg.FeatWebhook = false; cfg.FeatActivities = false; // don't touch the player's stats or Discord
            var res = new StringBuilder();
            Action<string> say = s => { res.AppendLine(s); Log.Info("test: " + s); };
            int fails = 0;
            try
            {
                if (args.Length > 3 && args[3].Length > 0) cfg.PlayerName = args[3];
                else
                {
                    var recent = Albion.Get(cfg, "events?limit=51&offset=0") as System.Collections.IEnumerable;
                    if (recent != null)
                        foreach (var ev in recent)
                        {
                            var k = Json.Get(ev, "Killer");
                            if (Json.Str(k, "GuildId").Length > 0 && Json.Num(ev, "BattleId") > 0) { cfg.PlayerName = Json.Str(k, "Name"); break; }
                        }
                    if (string.IsNullOrEmpty(cfg.PlayerName)) { say("no recent guild kill found on " + cfg.Server); Write(res); return 4; }
                }
                say("player: " + cfg.PlayerName + " on " + cfg.Server);
                lock (Albion.Cache) Albion.Cache.Clear();
                Albion.Poll(cfg);
                List<KeyValuePair<bool, object>> evs;
                lock (Albion.Cache) evs = Albion.Cache.Values.OrderByDescending(x => Albion.Time(x.Value)).ToList();
                say("killboard: " + evs.Count(x => x.Key) + " kills, " + evs.Count(x => !x.Key) + " deaths");
                if (evs.Count == 0) { say("FAIL: no events"); Write(res); return 1; }

                // silver: price the victim's gear of the newest events
                foreach (var e in evs.Take(3))
                {
                    double v = Prices.GearValue(cfg, Json.Get(e.Value, "Victim"));
                    say("silver: " + (e.Key ? "kill" : "death") + " " + Json.Str(e.Value, "EventId") + " gear " + Silver.Short(v) + (v > 0 ? "" : "  (no prices)"));
                }
                if (evs.Take(3).All(e => Prices.GearValue(cfg, Json.Get(e.Value, "Victim")) <= 0)) { say("FAIL: no gear priced"); fails++; }

                // battles: link at the real time of the newest event that was part of a battle
                var inBattle = evs.FirstOrDefault(e => Json.Num(e.Value, "BattleId") > 0);
                if (inBattle.Value != null)
                {
                    Directory.CreateDirectory(cfg.OutputDir);
                    string fake = Path.Combine(cfg.OutputDir, "replay_battle.mp4");
                    DateTime at = Albion.Time(inBattle.Value);
                    Battles.ForSession(cfg, fake, at.AddMinutes(-10), 1200);
                    string bj = Path.Combine(cfg.OutputDir, "replay_battle.battles.json");
                    if (File.Exists(bj))
                    {
                        var list = new System.Web.Script.Serialization.JavaScriptSerializer { MaxJsonLength = int.MaxValue }.DeserializeObject(File.ReadAllText(bj)) as object[];
                        say("battles: " + list.Length + " linked around " + at.ToString("u") + "; first has " + Json.Num(list[0], "players") + " players, " + ((object[])Json.Get(list[0], "deaths")).Length + " guild deaths as chapters");
                    }
                    else { say("battles: none linked (battle " + Json.Num(inBattle.Value, "BattleId") + " may be outside the guild's recent list)"); }
                }
                else say("battles: no event in a battle for this player");

                // automatic clips: live recording, then the two newest events (a kill and a death if there are both) moved to 30 s ago
                if (!Ff.Locate(cfg)) { say("ffmpeg not found"); Write(res); return 2; }
                var rec = new Recorder(cfg);
                if (!rec.Arm()) { say("arm failed: " + rec.LastError); Write(res); return 3; }
                for (int i = 0; i < 70; i++) { Thread.Sleep(1000); rec.Tick(); }
                var pick = new List<KeyValuePair<bool, object>>();
                var kill = evs.FirstOrDefault(x => x.Key); var death = evs.FirstOrDefault(x => !x.Key);
                if (kill.Value != null) pick.Add(kill);
                if (death.Value != null) pick.Add(death);
                lock (Albion.Cache)
                {
                    Albion.Cache.Clear();
                    int n = 0;
                    foreach (var p in pick)
                    {
                        var copy = new Dictionary<string, object>((Dictionary<string, object>)p.Value);
                        copy["TimeStamp"] = DateTime.UtcNow.AddSeconds(-30 + 3 * n++).ToString("o");
                        copy["EventId"] = "replay" + Json.Str(p.Value, "EventId");
                        Albion.Cache[(string)copy["EventId"]] = new KeyValuePair<bool, object>(p.Key, copy);
                    }
                }
                var kb = new Killboard(cfg, rec);
                kb.Process();
                rec.Disarm();
                string clips = Path.Combine(cfg.ResolvedOutputDir, "Clips");
                var made = Directory.Exists(clips) ? Directory.GetFiles(clips, "*_Kill_*.mp4").Concat(Directory.GetFiles(clips, "*_Death_*.mp4")).ToList() : new List<string>();
                foreach (var c in made) say("clip: " + Path.GetFileName(c) + " " + Ff.F(Ff.Duration(c)) + " s");
                if (made.Count != pick.Count) { say("FAIL: expected " + pick.Count + " clips, got " + made.Count); fails++; }
                foreach (var c in made)
                {
                    double d = Ff.Duration(c), want = cfg.HighlightPreSeconds + cfg.HighlightPostSeconds;
                    if (Math.Abs(d - want) > 2.5) { say("FAIL: " + Path.GetFileName(c) + " is " + Ff.F(d) + " s, expected about " + want); fails++; }
                }
            }
            catch (Exception e) { say("FAIL: " + e.Message); fails++; }
            say(fails == 0 ? "PASS" : "FAIL (" + fails + ")");
            Write(res);
            return fails == 0 ? 0 : 1;
        }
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
            string session = null;
            rec.AfterSession = path => session = path;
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
                say(string.Format("ZergVOD CPU {0:0.0}% of all cores, RAM peak {1} MB (private {2} MB)",
                    100 * (me.TotalProcessorTime - meCpu0).TotalSeconds / wall, mePeak / 1048576, me.PrivateMemorySize64 / 1048576));
            }

            sw.Restart();
            string clip = rec.SaveClip(Math.Min(cfg.BufferSeconds, secs));
            say("clip: " + (clip ?? "FAILED " + rec.LastError) + " (" + sw.ElapsedMilliseconds + " ms)");
            rec.StopSession();
            rec.Disarm();
            for (int i = 0; i < 600 && rec.PendingBuilds > 0; i++) Thread.Sleep(100);
            bool saved = rec.PendingBuilds == 0 && File.Exists(session);
            say(saved ? "session file: " + session : "session save FAILED");
            Write(res);
            return clip != null && saved ? 0 : 1;
        }

        static void Write(StringBuilder sb)
        {
            File.WriteAllText(Path.Combine(Program.DataDir, "test.txt"), sb.ToString());
        }
    }
}

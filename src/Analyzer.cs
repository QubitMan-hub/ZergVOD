// VOD review: killboard events -> chapters, per-fight breakdown, highlight clips, HTML + Markdown report.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Text;
using System.Text.RegularExpressions;

namespace ZergVOD
{
    static class Albion
    {
        public static string Host(string server)
        {
            switch ((server ?? "").Trim().ToLowerInvariant())
            {
                case "europe": case "eu": case "ams": return "https://gameinfo-ams.albiononline.com";
                case "asia": case "east": case "sgp": return "https://gameinfo-sgp.albiononline.com";
                default: return "https://gameinfo.albiononline.com";
            }
        }

        static readonly Dictionary<string, string> idCache = new Dictionary<string, string>();

        public static object Get(Config cfg, string path) { return Http.GetJson(cfg, Host(cfg.Server) + "/api/gameinfo/" + path); }

        public static string PlayerId(Config cfg)
        {
            string key = cfg.Server + "|" + cfg.PlayerName.ToLowerInvariant();
            lock (idCache) if (idCache.ContainsKey(key)) return idCache[key];
            var res = Get(cfg, "search?q=" + Uri.EscapeDataString(cfg.PlayerName));
            var players = Json.Get(res, "players") as IEnumerable;
            // names can repeat (deleted or renamed characters): take the exact match with the most fame, the active one
            string best = null; double bestFame = -1;
            if (players != null)
                foreach (var p in players)
                    if (string.Equals(Json.Str(p, "Name"), cfg.PlayerName, StringComparison.OrdinalIgnoreCase))
                    {
                        double fame = Json.Num(p, "KillFame") + Json.Num(p, "DeathFame");
                        if (fame > bestFame) { bestFame = fame; best = Json.Str(p, "Id"); }
                    }
            if (best != null) lock (idCache) idCache[key] = best;
            return best;
        }

        public static DateTime Time(object ev)
        {
            string s = Regex.Replace(Json.Str(ev, "TimeStamp"), @"(\.\d{7})\d+", "$1");
            DateTime t;
            return DateTime.TryParse(s, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal, out t) ? t : DateTime.MinValue;
        }

        /// The killboard only lists a player's last ~10 kills/deaths, so while recording we poll
        /// every few minutes and keep everything here; the analyzer merges this with a fresh fetch.
        public static readonly Dictionary<string, KeyValuePair<bool, object>> Cache = new Dictionary<string, KeyValuePair<bool, object>>();
        static string cacheOwner;

        public static string LastError;

        static void EnsureCacheOwner(Config cfg)
        {
            string key = (cfg.Server ?? "") + "|" + (cfg.PlayerName ?? "");
            lock (Cache)
            {
                if (!string.Equals(cacheOwner, key, StringComparison.OrdinalIgnoreCase))
                {
                    Cache.Clear();
                    cacheOwner = key;
                }
            }
        }

        public static void Poll(Config cfg)
        {
            if (string.IsNullOrEmpty(cfg.PlayerName)) return;
            EnsureCacheOwner(cfg);
            try
            {
                string id = PlayerId(cfg);
                if (id == null)
                {
                    LastError = "Player '" + cfg.PlayerName + "' was not found on " + (cfg.Server ?? "this server");
                    Log.Info("killboard: " + LastError);
                    return;
                }
                LastError = null;
                foreach (var kind in new[] { "kills", "deaths" })
                {
                    for (int attempt = 1; attempt <= 3; attempt++)
                    {
                        try
                        {
                            var arr = Get(cfg, "players/" + id + "/" + kind) as IEnumerable;
                            if (arr != null)
                                lock (Cache)
                                    foreach (var e in arr) Cache[Json.Str(e, "EventId")] = new KeyValuePair<bool, object>(kind == "kills", e);
                            break;
                        }
                        catch (Exception e)
                        {
                            Log.Info("killboard " + kind + " attempt " + attempt + ": " + e.Message);
                            if (attempt == 3) LastError = "Albion killboard didn't answer (" + kind + "): " + e.Message;
                            else System.Threading.Thread.Sleep(3000 * attempt);
                        }
                    }
                }
            }
            catch (Exception e) { LastError = "Albion killboard: " + e.Message; Log.Info("killboard poll: " + e.Message); }
        }

        public static string Item(object eq, string slot)
        {
            string t = Json.Str(eq, slot, "Type");
            return t;
        }

        public static string Pretty(string type)
        {
            if (string.IsNullOrEmpty(type)) return "-";
            var m = Regex.Match(type, @"^T(\d)_(.*?)(?:@(\d))?$");
            if (!m.Success) return type;
            string body = Regex.Replace(m.Groups[2].Value, @"^(2H_|MAIN_|OFF_|HEAD_|ARMOR_|SHOES_|CAPEITEM_|BAG|MOUNT_)", "");
            body = body.Replace("_", " ").ToLowerInvariant();
            body = CultureInfo.InvariantCulture.TextInfo.ToTitleCase(body);
            return "T" + m.Groups[1].Value + "." + (m.Groups[3].Success ? m.Groups[3].Value : "0") + " " + body;
        }
    }

    class Fight
    {
        public bool IsKill;
        public double T;          // seconds into the video
        public DateTime Utc;
        public object Ev;
        public string Title, Verdict, Thumb, Clip;
        public List<string> Notes = new List<string>();
    }

    /// One review build per session at a time; the Recordings window shows the status.
    static class ReviewJobs
    {
        static readonly Dictionary<string, string> status = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

        public static string Status(string sidecar) { lock (status) { string v; return status.TryGetValue(sidecar, out v) ? v : null; } }

        public static string RunNow(Config cfg, string sidecar)
        {
            lock (status) { if (status.ContainsKey(sidecar) && status[sidecar] == "running") return null; status[sidecar] = "running"; }
            string html = null;
            try
            {
                if (string.IsNullOrEmpty(cfg.PlayerName)) { lock (status) status[sidecar] = "Set your character name in Settings first."; return null; }
                html = Analyzer.Run(cfg, sidecar);
            }
            finally
            {
                lock (status) status[sidecar] = html != null ? (Albion.LastError != null ? "partial: " + Albion.LastError : "done") : (status[sidecar] == "running" ? "The review failed - see ZergVOD.log." : status[sidecar]);
            }
            return html;
        }

        public static void Start(Config cfg, string sidecar) { System.Threading.ThreadPool.QueueUserWorkItem(_ => RunNow(cfg, sidecar)); }
    }

    static class Analyzer
    {
        [ThreadStatic] static string silverLine;
        static string Esc(string s) { return System.Net.WebUtility.HtmlEncode(s ?? ""); }
        static string Clock(double t) { var ts = TimeSpan.FromSeconds(Math.Max(0, t)); return ts.TotalHours >= 1 ? ts.ToString(@"h\:mm\:ss") : ts.ToString(@"mm\:ss"); }
        static string N(double v) { return v.ToString("#,0", CultureInfo.InvariantCulture); }

        static string Who(object p)
        {
            string g = Json.Str(p, "GuildName"), a = Json.Str(p, "AllianceName");
            return Json.Str(p, "Name") + (g.Length > 0 ? " [" + g + (a.Length > 0 ? " / " + a : "") + "]" : "");
        }

        /// Returns the HTML report path, or null.
        public static string Run(Config cfg, string sidecar)
        {
            try { return RunInner(cfg, sidecar); }
            catch (Exception e) { Log.Info("analyze failed: " + e); return null; }
        }

        static string RunInner(Config cfg, string sidecar)
        {
            var side = Json.Parse(File.ReadAllText(sidecar));
            string dir = Path.GetDirectoryName(sidecar);
            string video = Path.Combine(dir, Json.Str(side, "video"));
            string name = Path.GetFileNameWithoutExtension(video);
            DateTime start = DateTime.Parse(Json.Str(side, "startUtc"), CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal);
            double dur = Json.Num(side, "durationSeconds");
            if (Ff.Ffmpeg == null) Ff.Locate(cfg);
            if (Ff.Ffmpeg == null) { Log.Info("analyze: FFmpeg not found"); return null; }

            string myId = null;
            if (!string.IsNullOrEmpty(cfg.PlayerName)) { Albion.Poll(cfg); myId = Albion.PlayerId(cfg); }

            // ---- collect fights inside the video window ----
            var fights = new List<Fight>();
            lock (Albion.Cache)
                foreach (var kv in Albion.Cache.Values)
                {
                    DateTime t = Albion.Time(kv.Value);
                    double off = (t - start).TotalSeconds;
                    if (off < -5 || off > dur + 5) continue;
                    fights.Add(new Fight { IsKill = kv.Key, Ev = kv.Value, Utc = t, T = Math.Max(0, Math.Min(dur, off)) });
                }
            fights.Sort((a, b) => a.T.CompareTo(b.T));
            foreach (var f in fights) Describe(f, myId, fights);
            silverLine = null;
            if (cfg.FeatSilver && fights.Count > 0)
            {
                double lost = 0, destroyed = 0;
                foreach (var f in fights)
                {
                    double v = Prices.GearValue(cfg, Json.Get(f.Ev, "Victim"));
                    if (v <= 0) continue;
                    f.Notes.Insert(0, (f.IsKill ? "Gear destroyed: " : "Gear lost: ") + Silver.Short(v) + " silver (market estimate)");
                    if (f.IsKill) destroyed += v; else lost += v;
                }
                if (lost + destroyed > 0) silverLine = "Silver: lost " + Silver.Short(lost) + ", destroyed " + Silver.Short(destroyed) + " (net " + (destroyed >= lost ? "+" : "") + Silver.Short(destroyed - lost) + "). Prices from the Albion Data Project.";
            }

            var markers = new List<KeyValuePair<double, string>>();
            var mk = Json.Get(side, "markers") as IEnumerable;
            if (mk != null) foreach (var m in mk) markers.Add(new KeyValuePair<double, string>(Json.Num(m, "t"), Json.Str(m, "label")));

            // ---- chapters into the MP4 (stream copy, only when enough free disk space exists) ----
            var chapters = new List<KeyValuePair<double, string>>(markers);
            foreach (var f in fights) chapters.Add(new KeyValuePair<double, string>(Math.Max(0, f.T - 3), f.Title));
            if (chapters.Count > 0 && File.Exists(video))
            {
                long vlen = new FileInfo(video).Length, free = Ff.FreeBytes(dir);
                if (free > 0 && free < vlen + (256L << 20))
                {
                    Log.Info("chapter remux skipped: not enough free space (" + (free >> 20) + " MB free for " + (vlen >> 20) + " MB video)");
                }
                else
                {
                    string meta = Path.Combine(dir, name + ".meta.txt"), tmp = Path.Combine(dir, name + ".tmp.mp4");
                    Ff.WriteChapters(meta, chapters, dur);
                    string o;
                    int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -i \"" + video + "\" -i \"" + meta + "\" -map 0:v -map 0:a -map_metadata 0 -map_chapters 1 -c copy -movflags +faststart \"" + tmp + "\"", out o, 30 * 60000);
                    if (rc == 0 && File.Exists(tmp) && new FileInfo(tmp).Length > 0)
                    {
                        string bak = video + ".bak";
                        try
                        {
                            // Skip in-place replace if the video is actively being streamed so playback never breaks.
                            using (var probeLock = new FileStream(video, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { }
                            var origTime = File.GetLastWriteTime(video);
                            if (File.Exists(bak)) File.Delete(bak);
                            File.Move(video, bak);
                            try { File.Move(tmp, video); File.SetLastWriteTime(video, origTime); }
                            catch { File.Move(bak, video); throw; }
                            try { File.Delete(bak); } catch { }
                        }
                        catch (Exception ex) { Log.Info("chapter replace skipped: " + ex.Message); }
                    }
                    else Log.Info("chapter remux failed: " + o);
                    try { File.Delete(meta); if (File.Exists(tmp)) File.Delete(tmp); } catch { }
                }
            }

            // ---- thumbnails + highlight clips (keyframe-accurate stream copy, no re-encode) ----
            string rdir = Path.Combine(dir, name + "_review");
            Directory.CreateDirectory(rdir);
            var reel = new StringBuilder();
            for (int i = 0; i < fights.Count && File.Exists(video); i++)
            {
                var f = fights[i];
                string o;
                string thName = (i + 1).ToString("00") + ".jpg", thPath = Path.Combine(rdir, thName);
                if (Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(Math.Max(0, f.T - 1)) + " -i \"" + video + "\" -frames:v 1 -vf scale=480:-2 -q:v 4 \"" + thPath + "\"", out o, 30000) == 0 && File.Exists(thPath) && new FileInfo(thPath).Length > 0)
                    f.Thumb = thName;
                double s0 = Math.Max(0, f.T - cfg.HighlightPreSeconds);
                double len = Math.Max(1, Math.Min(dur, f.T + cfg.HighlightPostSeconds) - s0);
                f.Clip = (i + 1).ToString("00") + "_" + (f.IsKill ? "kill" : "death") + ".mp4";
                string cp = Path.Combine(rdir, f.Clip);
                if (Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(s0) + " -i \"" + video + "\" -t " + Ff.F(len) + " -map 0:v -map 0:a -c copy -avoid_negative_ts make_zero -movflags +faststart \"" + cp + "\"", out o, 60000) == 0 && File.Exists(cp) && new FileInfo(cp).Length > 0)
                    reel.Append("file '" + cp.Replace("'", "'\\''") + "'\n");
                else f.Clip = null;
            }
            bool hasHighlights = false;
            if (reel.Length > 0)
            {
                string rl = Path.Combine(rdir, "reel.txt"), hl = Path.Combine(rdir, "highlights.mp4"), o;
                File.WriteAllText(rl, reel.ToString());
                hasHighlights = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -f concat -safe 0 -i \"" + rl + "\" -map 0:v -map 0:a -c copy -movflags +faststart \"" + hl + "\"", out o, 120000) == 0 && File.Exists(hl) && new FileInfo(hl).Length > 0;
                try { File.Delete(rl); } catch { }
            }

            var comms = LoadTranscript(Path.Combine(dir, name + ".srt"));
            var sum = Summarize(fights);
            string html = Path.Combine(rdir, "review.html");
            File.WriteAllText(html, Html(cfg, sum, name, video, start, dur, fights, markers, comms, myId, hasHighlights), new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(rdir, "review.md"), Markdown(cfg, sum, name, start, dur, fights, markers), new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(rdir, "review.json"), ReviewJson(cfg, sum, start, dur, fights, markers, comms), new UTF8Encoding(false)); // read by the Recordings window
            Log.Info("review written " + html + " (" + fights.Count + " fights)");
            return html;
        }

        // ---------- per-fight read, the way a coach would narrate it ----------
        static void Describe(Fight f, string myId, List<Fight> all)
        {
            var e = f.Ev;
            var killer = Json.Get(e, "Killer"); var victim = Json.Get(e, "Victim");
            var me = f.IsKill ? killer : victim; var them = f.IsKill ? victim : killer;
            double myIp = Json.Num(me, "AverageItemPower"), theirIp = Json.Num(them, "AverageItemPower");
            int attackers = (int)Json.Num(e, "numberOfParticipants");
            int group = (int)Json.Num(e, "groupMemberCount");
            double fame = Json.Num(e, "TotalVictimKillFame");
            string myWep = Albion.Pretty(Albion.Item(Json.Get(me, "Equipment"), "MainHand"));
            string theirWep = Albion.Pretty(Albion.Item(Json.Get(them, "Equipment"), "MainHand"));

            var parts = (Json.Get(e, "Participants") as IEnumerable ?? new object[0]).Cast<object>().ToList();
            double totalDmg = parts.Sum(p => Json.Num(p, "DamageDone"));
            var top = parts.OrderByDescending(p => Json.Num(p, "DamageDone")).FirstOrDefault();
            var healers = parts.Where(p => Json.Num(p, "SupportHealingDone") > 0).ToList();
            string area = Json.Str(e, "KillArea");
            area = area.Length == 0 ? "" : ", " + CultureInfo.InvariantCulture.TextInfo.ToTitleCase(area.Replace("_", " ").ToLowerInvariant()).Replace("Pve", "PvE").Replace("Gvg", "GvG");
            string size = attackers <= 1 ? "1v1" : attackers <= 3 ? "small-scale (" + attackers + ")" : attackers <= 10 ? "group fight (" + attackers + ")" : "ZvZ (" + attackers + ")";
            double gap = myIp - theirIp;
            string gapTxt = (gap >= 0 ? "+" : "") + N(gap) + " IP";

            if (f.IsKill)
            {
                f.Title = "Kill: " + Json.Str(victim, "Name") + (fame > 0 ? " (" + N(fame) + " fame)" : "");
                string ally = Json.Str(killer, "AllianceName");
                if (ally.Length > 0 && ally == Json.Str(victim, "AllianceName")) f.Notes.Add("Same alliance (" + ally + ") - likely an arena, duel or corrupted dungeon fight" + (fame > 0 ? "." : ", so no fame."));
                f.Notes.Add("Victim: " + Who(victim) + " on " + theirWep + " at " + N(theirIp) + " IP");
                f.Notes.Add("You: " + myWep + " at " + N(myIp) + " IP (" + gapTxt + ")");
                f.Notes.Add("Fight size: " + size + (group > 1 ? ", your group " + group : "") + area);
                double share = -1;
                if (myId != null && totalDmg > 0)
                {
                    var mine = parts.FirstOrDefault(p => Json.Str(p, "Id") == myId);
                    if (mine != null)
                    {
                        share = Json.Num(mine, "DamageDone") / totalDmg;
                        f.Notes.Add("Your damage: " + N(Json.Num(mine, "DamageDone")) + " (" + (100 * share).ToString("0") + "% of total)");
                    }
                }
                if (top != null && attackers > 1 && Json.Str(top, "Id") != myId) f.Notes.Add("Top damage: " + Json.Str(top, "Name") + " " + N(Json.Num(top, "DamageDone")));
                string pct = share >= 0 ? (100 * share).ToString("0") + "%" : "?";
                if (attackers <= 1) f.Verdict = gap < -50 ? "Clean solo kill despite a " + N(-gap) + " IP deficit - strong mechanics." : "Clean solo kill.";
                else if (share >= 0.5) f.Verdict = "You carried this one: " + pct + " of the damage in a " + attackers + "-player fight.";
                else if (attackers >= 5) f.Verdict = "Group pick - coordinated catch; your share was " + pct + ".";
                else if (share >= 0 && share < 0.15) f.Verdict = "Mostly your team's kill (" + pct + " from you) - watch whether you were in range during the burst.";
                else f.Verdict = "Team kill with " + attackers + " players, " + pct + " from you - check how the engage started in the 20 s before.";
            }
            else
            {
                f.Title = "Death: by " + Json.Str(killer, "Name") + (attackers > 1 ? " +" + (attackers - 1) : "");
                f.Notes.Add("Killed by " + Who(killer) + " on " + theirWep + " at " + N(theirIp) + " IP");
                f.Notes.Add("You: " + myWep + " at " + N(myIp) + " IP (" + gapTxt + " vs killer)");
                f.Notes.Add("Fight size: " + size + area + ", fame given " + N(fame));
                if (top != null && totalDmg > 0) f.Notes.Add("Most damage on you: " + Json.Str(top, "Name") + " " + N(Json.Num(top, "DamageDone")) + " (" + (100 * Json.Num(top, "DamageDone") / totalDmg).ToString("0") + "%)");
                if (healers.Count > 0) f.Notes.Add("They had healing: " + string.Join(", ", healers.Select(h => Json.Str(h, "Name") + " " + N(Json.Num(h, "SupportHealingDone"))).ToArray()));
                var prevKill = all.LastOrDefault(x => x.IsKill && x.T < f.T && f.T - x.T < 90);
                if (attackers >= 5) f.Verdict = "Ganked by " + attackers + " - unwinnable once caught. Rewind ~30 s: look for the scout / dismount and your escape options.";
                else if (attackers >= 2) f.Verdict = "Outnumbered " + attackers + "v1" + (healers.Count > 0 ? " with enemy healing" : "") + " - disengage earlier or fight near your group.";
                else if (gap < -100) f.Verdict = "Lost a 1v1 down " + N(-gap) + " IP - the gear gap was a big factor.";
                else f.Verdict = "Lost an even 1v1 vs " + theirWep + " - review cooldown trades in the clip.";
                if (prevKill != null) f.Notes.Add("Died " + (f.T - prevKill.T).ToString("0") + " s after your kill on " + Json.Str(Json.Get(prevKill.Ev, "Victim"), "Name") + " - possible over-stay / greed.");
            }
        }

        static List<KeyValuePair<double, string>> LoadTranscript(string srt)
        {
            var r = new List<KeyValuePair<double, string>>();
            if (!File.Exists(srt)) return r;
            var blocks = Regex.Split(File.ReadAllText(srt).Replace("\r", ""), @"\n\n+");
            foreach (var b in blocks)
            {
                var m = Regex.Match(b, @"(\d+):(\d+):(\d+)[,.](\d+)\s*-->.*?\n([\s\S]*)");
                if (!m.Success) continue;
                double t = int.Parse(m.Groups[1].Value) * 3600 + int.Parse(m.Groups[2].Value) * 60 + int.Parse(m.Groups[3].Value);
                r.Add(new KeyValuePair<double, string>(t, m.Groups[5].Value.Replace("\n", " ").Trim()));
            }
            return r;
        }

        class Summary
        {
            public int Kills, Deaths; public double FameWon, FameLost;
            public List<string> Takeaways = new List<string>();
            public string Nemesis, BestKill;
        }

        static Summary Summarize(List<Fight> fights)
        {
            var s = new Summary();
            var nem = new Dictionary<string, int>();
            double bestFame = 0;
            int ganks = 0, even = 0, gearLoss = 0, greed = 0, twoV1 = 0, healed = 0, healed2v1 = 0;
            foreach (var f in fights)
            {
                double fame = Json.Num(f.Ev, "TotalVictimKillFame");
                int n = (int)Json.Num(f.Ev, "numberOfParticipants");
                if (f.IsKill)
                {
                    s.Kills++; s.FameWon += fame;
                    if (fame > bestFame) { bestFame = fame; s.BestKill = Json.Str(Json.Get(f.Ev, "Victim"), "Name") + " (" + N(fame) + " fame at " + Clock(f.T) + ")"; }
                }
                else
                {
                    s.Deaths++; s.FameLost += fame;
                    foreach (var p in (Json.Get(f.Ev, "Participants") as IEnumerable ?? new object[0]))
                    {
                        string who = Json.Str(p, "Name");
                        if (who.Length > 0) nem[who] = (nem.ContainsKey(who) ? nem[who] : 0) + 1;
                    }
                    bool hadHealer = f.Notes.Any(x => x.StartsWith("They had healing"));
                    if (n >= 3) ganks++; else if (n == 2) { twoV1++; if (hadHealer) healed2v1++; } else if (n <= 1) even++;
                    if (hadHealer) healed++;
                    if (Json.Num(Json.Get(f.Ev, "Victim"), "AverageItemPower") + 100 < Json.Num(Json.Get(f.Ev, "Killer"), "AverageItemPower")) gearLoss++;
                    if (f.Notes.Any(x => x.Contains("over-stay"))) greed++;
                }
            }
            if (nem.Count > 0) { var top = nem.OrderByDescending(k => k.Value).First(); if (top.Value > 1) s.Nemesis = top.Key + " (involved in " + top.Value + " of your deaths)"; }
            if (silverLine != null) s.Takeaways.Add(silverLine);
            if (Albion.LastError != null) s.Takeaways.Add(Albion.LastError + " - fights may be missing; use Review last session again later.");
            if (s.Kills + s.Deaths == 0) s.Takeaways.Add("No killboard events in this session's time window (the killboard can lag a few minutes - re-run Analyze later).");
            if (ganks > 0) s.Takeaways.Add(ganks + " of " + s.Deaths + " deaths were to 3+ players: scouting / pathing is the biggest lever.");
            if (twoV1 > 0) s.Takeaways.Add(twoV1 + " of " + s.Deaths + " deaths were 2v1s" + (healed2v1 > 0 ? " (" + healed2v1 + " with an enemy healer)" : "") + ": when a second player joins, reset or drag them back to your group instead of finishing the duel.");
            else if (healed > 0) s.Takeaways.Add(healed + " death(s) came against enemy healing: kill or out-range the healer before committing.");
            if (gearLoss > 0) s.Takeaways.Add(gearLoss + " death(s) came with a 100+ IP deficit vs the killer: pick fights you can gear-check, or upgrade the weak slots.");
            if (even > 0) s.Takeaways.Add(even + " even-numbers loss(es): watch the clips for cooldown trading and potion timing.");
            if (greed > 0) s.Takeaways.Add(greed + " death(s) within 90 s of a kill: loot fast or reset after a fight.");
            if (s.Kills > 0 && s.Deaths == 0) s.Takeaways.Add("Deathless session - keep doing what you're doing.");
            return s;
        }

        const string Css = @"
:root{color-scheme:dark light;--bg:#141414;--fg:#ececec;--muted:#a6a6a6;--line:#2b2b2b;--kill:#57cd80;--death:#ff7070;--link:#8cc2ff;--tag:#202020}
@media (prefers-color-scheme:light){:root{--bg:#fafafa;--fg:#1b1b1b;--muted:#5e5e5e;--line:#e4e4e4;--kill:#0f7a3f;--death:#c42b2b;--link:#0b5cbd;--tag:#efefef}}
*{box-sizing:border-box}
html{background:var(--bg);color:var(--fg);scrollbar-color:var(--line) var(--bg)}
body{margin:0 auto;max-width:960px;padding:56px 28px 72px;font:15px/1.6 'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif;font-variant-numeric:tabular-nums}
::selection{background:color-mix(in srgb,var(--link) 35%,transparent)}
a{color:var(--link);text-decoration:none;text-underline-offset:3px}
a:hover{text-decoration:underline}
a:focus-visible{outline:2px solid var(--link);outline-offset:3px;border-radius:2px}
h1{font:600 30px/1.3 'Segoe UI Variable Display','Segoe UI',system-ui,sans-serif;letter-spacing:-.01em;margin:0 0 6px}
h2{font-size:17px;font-weight:600;margin:48px 0 12px}
.meta{color:var(--muted);margin:0}
.score{font-size:19px;line-height:1.5;margin:28px 0 6px}
.score b{font-weight:600}.k{color:var(--kill)}.d{color:var(--death)}
.links{margin:0;color:var(--muted)}
ul.take{margin:0;padding-left:20px;max-width:70ch}
ul.take li{margin:4px 0}
ol.fights{list-style:none;margin:0;padding:0}
.fight{display:grid;grid-template-columns:64px 240px 1fr;gap:20px;padding:22px 0;border-top:1px solid var(--line)}
.fight:last-child{border-bottom:1px solid var(--line)}
.fight>*{min-width:0}
.time{color:var(--muted);padding-top:2px}
.shot img{display:block;width:240px;aspect-ratio:16/9;object-fit:cover;border-radius:6px;background:var(--tag)}
.fight h3{font-size:16px;line-height:1.5;font-weight:600;margin:0;display:flex;gap:10px;align-items:baseline;flex-wrap:wrap}
.tag{font-size:12px;line-height:1.6;font-weight:600;letter-spacing:.02em;padding:1px 8px;border-radius:999px;background:var(--tag)}
.sub{color:var(--muted);font-weight:400;font-size:14px}
.verdict{margin:8px 0 10px;max-width:68ch}
.facts{margin:0;padding:0;list-style:none;color:var(--muted);font-size:14px;max-width:72ch}
.facts li{margin:2px 0}
.gear{display:flex;flex-wrap:wrap;align-items:center;gap:6px 8px;margin:10px 0 0;font-size:14px;color:var(--muted)}
.gear img{width:32px;height:32px;flex:none}
.gear span{overflow-wrap:anywhere}
.quote{margin:10px 0 0;padding:0;font-size:14px;color:var(--muted);font-style:italic}
.act{margin:10px 0 0;font-size:14px}
.markers{margin:0;padding:0;list-style:none}.markers li{padding:4px 0}
footer{margin-top:48px;color:var(--muted);font-size:13px}
@media (max-width:720px){body{padding:32px 18px 56px}.fight{grid-template-columns:1fr;gap:10px}.shot img{width:100%;height:auto}}
";

        static string Html(Config cfg, Summary s, string name, string video, DateTime start, double dur, List<Fight> fights, List<KeyValuePair<double, string>> markers, List<KeyValuePair<double, string>> comms, string myId, bool hasHighlights)
        {
            var b = new StringBuilder();
            string srv = cfg.Server ?? "";
            string server = srv.Length > 0 ? char.ToUpper(srv[0]) + srv.Substring(1) : "";
            b.Append("<!DOCTYPE html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\">");
            b.Append("<title>" + Esc(cfg.PlayerName) + " - session review</title><style>" + Css + "</style></head><body><header>");
            b.Append("<h1>Session review</h1><p class=meta>" + Esc(cfg.PlayerName) + " &middot; " + Esc(server) + " &middot; " + start.ToLocalTime().ToString("ddd d MMM yyyy, HH:mm") + " &middot; " + Clock(dur) + "</p>");
            b.Append("<p class=score><b class=k>" + s.Kills + "</b> " + (s.Kills == 1 ? "kill" : "kills") + " &nbsp;&middot;&nbsp; <b class=d>" + s.Deaths + "</b> " + (s.Deaths == 1 ? "death" : "deaths")
                + " &nbsp;&middot;&nbsp; " + N(s.FameWon) + " kill fame &nbsp;&middot;&nbsp; " + N(s.FameLost) + " fame given</p>");
            b.Append("<p class=links><a href=\"../" + Esc(Path.GetFileName(video)) + "\">Watch the full VOD</a>" + (hasHighlights ? " &nbsp;&middot;&nbsp; <a href=\"highlights.mp4\">Highlight reel</a>" : "") + "</p></header><main>");

            b.Append("<h2>Takeaways</h2><ul class=take>");
            foreach (var t in s.Takeaways) b.Append("<li>" + Esc(t) + "</li>");
            if (s.BestKill != null) b.Append("<li>Best kill: " + Esc(s.BestKill) + "</li>");
            if (s.Nemesis != null) b.Append("<li>Nemesis: " + Esc(s.Nemesis) + "</li>");
            b.Append("</ul>");

            if (fights.Count > 0)
            {
                b.Append("<h2>Fights</h2><ol class=fights>");
                foreach (var f in fights)
                {
                    var killer = Json.Get(f.Ev, "Killer"); var victim = Json.Get(f.Ev, "Victim");
                    var me = f.IsKill ? killer : victim; var them = f.IsKill ? victim : killer;
                    int n = (int)Json.Num(f.Ev, "numberOfParticipants");
                    string who = f.IsKill ? Json.Str(victim, "Name") : "Killed by " + Json.Str(killer, "Name") + (n > 1 ? " +" + (n - 1) : "");
                    string guild = Json.Str(them, "GuildName");
                    string link = f.Clip ?? (f.Thumb != null ? "../" + Path.GetFileName(video) : null);
                    b.Append("<li class=fight><div class=time>" + Clock(f.T) + "</div><div class=shot>");
                    if (f.Thumb != null) b.Append("<a href=\"" + Esc(link) + "\"><img src=\"" + f.Thumb + "\" width=240 height=135 alt=\"Frame at " + Clock(f.T) + ": " + Esc(who) + "\"></a>");
                    b.Append("</div><div><h3><span class=\"tag " + (f.IsKill ? "k" : "d") + "\">" + (f.IsKill ? "Kill" : "Death") + "</span>" + Esc(who)
                        + "<span class=sub>" + Esc(string.Join(" \u00b7 ", new[] { guild, Json.Num(f.Ev, "TotalVictimKillFame") > 0 ? N(Json.Num(f.Ev, "TotalVictimKillFame")) + " fame" : "" }.Where(x => x.Length > 0).ToArray())) + "</span></h3>");
                    b.Append("<p class=verdict>" + Esc(f.Verdict) + "</p><ul class=facts>");
                    foreach (var note in f.Notes) b.Append("<li>" + Esc(note) + "</li>");
                    b.Append("</ul><p class=gear>" + Gear(me) + "<span>vs</span>" + Gear(them) + "</p>");
                    foreach (var c in comms.Where(c => c.Key >= f.T - 20 && c.Key <= f.T + 5))
                        b.Append("<p class=quote>" + Clock(c.Key) + " &ldquo;" + Esc(c.Value) + "&rdquo;</p>");
                    b.Append("<p class=act>" + (f.Clip != null ? "<a href=\"" + f.Clip + "\">Watch clip</a> &nbsp;&middot;&nbsp; " : "")
                        + "<a href=\"https://albiononline.com/killboard/kill/" + Json.Str(f.Ev, "EventId") + "\">Killboard</a></p></div></li>");
                }
                b.Append("</ol>");
            }
            if (markers.Count > 0)
            {
                b.Append("<h2>Markers</h2><ul class=markers>");
                foreach (var m in markers) b.Append("<li><span class=sub>" + Clock(m.Key) + "</span> &nbsp; " + Esc(m.Value) + "</li>");
                b.Append("</ul>");
            }
            b.Append("</main><footer>Built by ZergVOD from the public Albion killboard. Every fight is also a chapter in the VOD.</footer></body></html>");
            return b.ToString();
        }

        /// Machine-readable review for the in-app Recordings window.
        static string ReviewJson(Config cfg, Summary s, DateTime start, double dur, List<Fight> fights, List<KeyValuePair<double, string>> markers, List<KeyValuePair<double, string>> comms)
        {
            var take = new List<string>(s.Takeaways);
            if (s.BestKill != null) take.Add("Best kill: " + s.BestKill);
            if (s.Nemesis != null) take.Add("Nemesis: " + s.Nemesis);
            var d = new Dictionary<string, object>();
            d["player"] = cfg.PlayerName; d["server"] = cfg.Server; d["startUtc"] = start.ToString("o"); d["duration"] = dur;
            d["kills"] = s.Kills; d["deaths"] = s.Deaths; d["fameWon"] = s.FameWon; d["fameLost"] = s.FameLost;
            d["takeaways"] = take;
            d["fights"] = fights.Select(f =>
            {
                var killer = Json.Get(f.Ev, "Killer"); var victim = Json.Get(f.Ev, "Victim");
                int n = (int)Json.Num(f.Ev, "numberOfParticipants");
                var them = f.IsKill ? victim : killer;
                double fame = Json.Num(f.Ev, "TotalVictimKillFame");
                string guild = Json.Str(them, "GuildName");
                return new Dictionary<string, object>
                {
                    { "t", f.T }, { "kill", f.IsKill },
                    { "who", f.IsKill ? Json.Str(victim, "Name") : "Killed by " + Json.Str(killer, "Name") + (n > 1 ? " +" + (n - 1) : "") },
                    { "sub", string.Join(" \u00b7 ", new[] { guild, fame > 0 ? N(fame) + " fame" : "" }.Where(x => x.Length > 0).ToArray()) },
                    { "verdict", f.Verdict }, { "notes", f.Notes }, { "clip", f.Clip }, { "thumb", f.Thumb },
                    { "me", Side(f.IsKill ? killer : victim) }, { "them", Side(them) },
                    { "eventId", Json.Str(f.Ev, "EventId") },
                    { "comms", comms.Where(c => c.Key >= f.T - 20 && c.Key <= f.T + 5).Select(c => Clock(c.Key) + "  " + c.Value).ToList() }
                };
            }).ToList();
            d["markers"] = markers.Select(m => new Dictionary<string, object> { { "t", m.Key }, { "label", m.Value } }).ToList();
            return new System.Web.Script.Serialization.JavaScriptSerializer { MaxJsonLength = int.MaxValue }.Serialize(d);
        }

        static Dictionary<string, object> Side(object p)
        {
            string w = Albion.Item(Json.Get(p, "Equipment"), "MainHand");
            return new Dictionary<string, object> { { "name", Json.Str(p, "Name") }, { "weapon", w.Length > 0 ? Albion.Pretty(w) : "" }, { "icon", w }, { "ip", Json.Num(p, "AverageItemPower") } };
        }

        /// Weapon icon + name for the gear line (icons load from Albion's public render service).
        static string Gear(object p)
        {
            string w = Albion.Item(Json.Get(p, "Equipment"), "MainHand");
            string img = w.Length > 0 ? "<img src=\"https://render.albiononline.com/v1/item/" + Uri.EscapeDataString(w) + ".png?size=64\" width=32 height=32 alt=\"\" loading=lazy>" : "";
            return img + "<span>" + Esc(Json.Str(p, "Name")) + (w.Length > 0 ? ", " + Esc(Albion.Pretty(w)) : "") + "</span>";
        }

        static string Markdown(Config cfg, Summary s, string name, DateTime start, double dur, List<Fight> fights, List<KeyValuePair<double, string>> markers)
        {
            var b = new StringBuilder();
            b.Append("# " + name + "\n\n" + cfg.PlayerName + " - " + cfg.Server + " - " + start.ToLocalTime().ToString("yyyy-MM-dd HH:mm") + " - " + Clock(dur) + "\n\n");
            b.Append("**" + s.Kills + " kills / " + s.Deaths + " deaths** - kill fame " + N(s.FameWon) + ", fame given " + N(s.FameLost) + "\n\n## Takeaways\n\n");
            foreach (var t in s.Takeaways) b.Append("- " + t + "\n");
            if (s.BestKill != null) b.Append("- Best kill: " + s.BestKill + "\n");
            if (s.Nemesis != null) b.Append("- Nemesis: " + s.Nemesis + "\n");
            b.Append("\n## Fights\n\n");
            foreach (var f in fights)
            {
                b.Append("### " + Clock(f.T) + " - " + f.Title + "\n\n> " + f.Verdict + "\n\n");
                foreach (var n in f.Notes) b.Append("- " + n + "\n");
                b.Append("\n");
            }
            if (markers.Count > 0) { b.Append("## Markers\n\n"); foreach (var m in markers) b.Append("- " + Clock(m.Key) + " " + m.Value + "\n"); }
            return b.ToString();
        }
    }
}
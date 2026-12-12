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

namespace GankCam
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

        public static object Get(Config cfg, string path)
        {
            ServicePointManager.SecurityProtocol |= (SecurityProtocolType)3072; // TLS 1.2
            var req = (HttpWebRequest)WebRequest.Create(Host(cfg.Server) + "/api/gameinfo/" + path);
            req.UserAgent = "GankCam";
            req.Timeout = 60000; req.ReadWriteTimeout = 60000;
            req.AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate;
            using (var resp = req.GetResponse())
            using (var sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
                return Json.Parse(sr.ReadToEnd());
        }

        public static string PlayerId(Config cfg)
        {
            string key = cfg.Server + "|" + cfg.PlayerName.ToLowerInvariant();
            lock (idCache) if (idCache.ContainsKey(key)) return idCache[key];
            var res = Get(cfg, "search?q=" + Uri.EscapeDataString(cfg.PlayerName));
            var players = Json.Get(res, "players") as IEnumerable;
            if (players != null)
                foreach (var p in players)
                    if (string.Equals(Json.Str(p, "Name"), cfg.PlayerName, StringComparison.OrdinalIgnoreCase))
                    {
                        string id = Json.Str(p, "Id");
                        lock (idCache) idCache[key] = id;
                        return id;
                    }
            return null;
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

        public static string LastError;

        public static void Poll(Config cfg)
        {
            if (string.IsNullOrEmpty(cfg.PlayerName)) return;
            try
            {
                string id = PlayerId(cfg);
                if (id == null) { Log.Info("killboard: player '" + cfg.PlayerName + "' not found on " + cfg.Server); return; }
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

    static class Analyzer
    {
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

            var markers = new List<KeyValuePair<double, string>>();
            var mk = Json.Get(side, "markers") as IEnumerable;
            if (mk != null) foreach (var m in mk) markers.Add(new KeyValuePair<double, string>(Json.Num(m, "t"), Json.Str(m, "label")));

            // ---- chapters into the MP4 (stream copy) ----
            var chapters = new List<KeyValuePair<double, string>>(markers);
            foreach (var f in fights) chapters.Add(new KeyValuePair<double, string>(Math.Max(0, f.T - 3), f.Title));
            if (chapters.Count > 0 && File.Exists(video))
            {
                string meta = Path.Combine(dir, name + ".meta.txt"), tmp = Path.Combine(dir, name + ".tmp.mp4");
                Ff.WriteChapters(meta, chapters, dur);
                string o;
                int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -i \"" + video + "\" -i \"" + meta + "\" -map 0:v -map 0:a -map_metadata 0 -map_chapters 1 -c copy -movflags +faststart \"" + tmp + "\"", out o, 30 * 60000);
                if (rc == 0) { File.Delete(video); File.Move(tmp, video); } else Log.Info("chapter remux failed: " + o);
                try { File.Delete(meta); if (File.Exists(tmp)) File.Delete(tmp); } catch { }
            }

            // ---- thumbnails + highlight clips (keyframe-accurate stream copy, no re-encode) ----
            string rdir = Path.Combine(dir, name + "_review");
            Directory.CreateDirectory(rdir);
            var reel = new StringBuilder();
            for (int i = 0; i < fights.Count && File.Exists(video); i++)
            {
                var f = fights[i];
                string o;
                f.Thumb = (i + 1).ToString("00") + ".jpg";
                Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(Math.Max(0, f.T - 1)) + " -i \"" + video + "\" -frames:v 1 -vf scale=480:-2 -q:v 4 \"" + Path.Combine(rdir, f.Thumb) + "\"", out o, 30000);
                double s0 = Math.Max(0, f.T - cfg.HighlightPreSeconds), len = cfg.HighlightPreSeconds + cfg.HighlightPostSeconds;
                f.Clip = (i + 1).ToString("00") + "_" + (f.IsKill ? "kill" : "death") + ".mp4";
                string cp = Path.Combine(rdir, f.Clip);
                if (Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(s0) + " -i \"" + video + "\" -t " + Ff.F(len) + " -map 0:v -map 0:a -c copy -avoid_negative_ts make_zero -movflags +faststart \"" + cp + "\"", out o, 60000) == 0)
                    reel.Append("file '" + cp.Replace("'", "'\\''") + "'\n");
                else f.Clip = null;
            }
            if (reel.Length > 0)
            {
                string rl = Path.Combine(rdir, "reel.txt"), o;
                File.WriteAllText(rl, reel.ToString());
                Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -f concat -safe 0 -i \"" + rl + "\" -map 0:v -map 0:a -c copy -movflags +faststart \"" + Path.Combine(rdir, "highlights.mp4") + "\"", out o, 120000);
                File.Delete(rl);
            }

            var comms = LoadTranscript(Path.Combine(dir, name + ".srt"));
            string html = Path.Combine(rdir, "review.html");
            File.WriteAllText(html, Html(cfg, name, video, start, dur, fights, markers, comms, myId), new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(rdir, "review.md"), Markdown(cfg, name, start, dur, fights, markers), new UTF8Encoding(false));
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
            string size = attackers <= 1 ? "1v1" : attackers <= 3 ? "small-scale (" + attackers + ")" : attackers <= 10 ? "group fight (" + attackers + ")" : "ZvZ (" + attackers + ")";
            double gap = myIp - theirIp;
            string gapTxt = (gap >= 0 ? "+" : "") + N(gap) + " IP";

            if (f.IsKill)
            {
                f.Title = "Kill: " + Json.Str(victim, "Name") + " (" + N(fame) + " fame)";
                f.Notes.Add("Victim: " + Who(victim) + " on " + theirWep + " at " + N(theirIp) + " IP");
                f.Notes.Add("You: " + myWep + " at " + N(myIp) + " IP (" + gapTxt + ")");
                f.Notes.Add("Fight size: " + size + (group > 1 ? ", your group " + group : ""));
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
                f.Notes.Add("Fight size: " + size + ", fame given " + N(fame));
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
            int ganks = 0, even = 0, gearLoss = 0, greed = 0;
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
                        nem[who] = (nem.ContainsKey(who) ? nem[who] : 0) + 1;
                    }
                    if (n >= 3) ganks++; else if (n <= 1) even++;
                    if (Json.Num(Json.Get(f.Ev, "Victim"), "AverageItemPower") + 100 < Json.Num(Json.Get(f.Ev, "Killer"), "AverageItemPower")) gearLoss++;
                    if (f.Notes.Any(x => x.Contains("over-stay"))) greed++;
                }
            }
            if (nem.Count > 0) { var top = nem.OrderByDescending(k => k.Value).First(); if (top.Value > 1) s.Nemesis = top.Key + " (involved in " + top.Value + " of your deaths)"; }
            if (Albion.LastError != null) s.Takeaways.Add(Albion.LastError + " - fights may be missing; use Review last session again later.");
            if (s.Kills + s.Deaths == 0) s.Takeaways.Add("No killboard events in this session's time window (the killboard can lag a few minutes - re-run Analyze later).");
            if (ganks > 0) s.Takeaways.Add(ganks + " of " + s.Deaths + " deaths were to 3+ players: scouting / pathing is the biggest lever.");
            if (gearLoss > 0) s.Takeaways.Add(gearLoss + " death(s) came with a 100+ IP deficit vs the killer: pick fights you can gear-check, or upgrade the weak slots.");
            if (even > 0) s.Takeaways.Add(even + " even-numbers loss(es): watch the clips for cooldown trading and potion timing.");
            if (greed > 0) s.Takeaways.Add(greed + " death(s) within 90 s of a kill: loot fast or reset after a fight.");
            if (s.Kills > 0 && s.Deaths == 0) s.Takeaways.Add("Deathless session - keep doing what you're doing.");
            return s;
        }

        static string Html(Config cfg, string name, string video, DateTime start, double dur, List<Fight> fights, List<KeyValuePair<double, string>> markers, List<KeyValuePair<double, string>> comms, string myId)
        {
            var s = Summarize(fights);
            var b = new StringBuilder();
            b.Append("<!DOCTYPE html><html><head><meta charset=utf-8><title>GankCam review - " + Esc(name) + "</title><style>");
            b.Append("body{font:15px/1.5 'Segoe UI',system-ui,sans-serif;background:#111418;color:#e6e6e6;max-width:980px;margin:32px auto;padding:0 20px}");
            b.Append("h1{font-size:22px;margin:0}h2{font-size:17px;margin:28px 0 10px;color:#fff}.sub{color:#8a93a0}");
            b.Append(".stats{display:flex;gap:12px;flex-wrap:wrap;margin:18px 0}.stat{background:#1b2027;border-radius:8px;padding:10px 16px;min-width:110px}.stat b{display:block;font-size:22px}");
            b.Append(".f{display:flex;gap:16px;background:#1b2027;border-radius:10px;padding:14px;margin:12px 0;border-left:4px solid #3a7}.f.d{border-color:#d55}");
            b.Append(".f img.t{width:300px;border-radius:6px;flex:none}.f h3{margin:0 0 4px;font-size:16px}.v{color:#ffd479;margin:6px 0}ul{margin:4px 0;padding-left:18px}a{color:#7ab8ff}");
            b.Append(".ic{width:40px;height:40px;vertical-align:middle}.q{color:#9fb3c8;font-style:italic;font-size:13px}</style></head><body>");
            b.Append("<h1>" + Esc(name) + "</h1><div class=sub>" + Esc(cfg.PlayerName) + " &middot; " + Esc(cfg.Server) + " &middot; " + start.ToLocalTime().ToString("ddd d MMM yyyy HH:mm") + " &middot; " + Clock(dur) + "</div>");
            b.Append("<div class=stats><div class=stat><b>" + s.Kills + "</b>kills</div><div class=stat><b>" + s.Deaths + "</b>deaths</div><div class=stat><b>" + N(s.FameWon) + "</b>kill fame</div><div class=stat><b>" + N(s.FameLost) + "</b>fame given</div><div class=stat><b>" + markers.Count + "</b>markers</div></div>");
            b.Append("<p><a href=\"../" + Esc(Path.GetFileName(video)) + "\">Full VOD</a>" + (fights.Any(f => f.Clip != null) ? " &middot; <a href=\"highlights.mp4\">Highlight reel</a>" : "") + "</p>");
            b.Append("<h2>Takeaways</h2><ul>");
            foreach (var t in s.Takeaways) b.Append("<li>" + Esc(t) + "</li>");
            if (s.BestKill != null) b.Append("<li>Best kill: " + Esc(s.BestKill) + "</li>");
            if (s.Nemesis != null) b.Append("<li>Nemesis: " + Esc(s.Nemesis) + "</li>");
            b.Append("</ul><h2>Fights</h2>");
            foreach (var f in fights)
            {
                var me = Json.Get(f.Ev, f.IsKill ? "Killer" : "Victim"); var them = Json.Get(f.Ev, f.IsKill ? "Victim" : "Killer");
                b.Append("<div class=\"f" + (f.IsKill ? "" : " d") + "\">");
                if (f.Thumb != null) b.Append("<a href=\"" + (f.Clip ?? f.Thumb) + "\"><img class=t src=\"" + f.Thumb + "\"></a>");
                b.Append("<div><h3>" + Clock(f.T) + " &middot; " + Esc(f.Title) + "</h3>");
                b.Append(Icon(me) + " <span class=sub>vs</span> " + Icon(them));
                b.Append("<div class=v>" + Esc(f.Verdict) + "</div><ul>");
                foreach (var n in f.Notes) b.Append("<li>" + Esc(n) + "</li>");
                b.Append("</ul>");
                var said = comms.Where(c => c.Key >= f.T - 20 && c.Key <= f.T + 5).ToList();
                foreach (var c in said) b.Append("<div class=q>" + Clock(c.Key) + " &ldquo;" + Esc(c.Value) + "&rdquo;</div>");
                b.Append("<div class=sub><a href=\"https://albiononline.com/killboard/kill/" + Json.Str(f.Ev, "EventId") + "\">killboard</a>" + (f.Clip != null ? " &middot; <a href=\"" + f.Clip + "\">clip</a>" : "") + "</div></div></div>");
            }
            if (markers.Count > 0)
            {
                b.Append("<h2>Your markers</h2><ul>");
                foreach (var m in markers) b.Append("<li>" + Clock(m.Key) + " &middot; " + Esc(m.Value) + "</li>");
                b.Append("</ul>");
            }
            b.Append("<p class=sub>Generated by GankCam from the public Albion killboard. Chapters were added to the VOD.</p></body></html>");
            return b.ToString();
        }

        static string Icon(object p)
        {
            string w = Albion.Item(Json.Get(p, "Equipment"), "MainHand");
            return (w.Length > 0 ? "<img class=ic title=\"" + Esc(Albion.Pretty(w)) + "\" src=\"https://render.albiononline.com/v1/item/" + Uri.EscapeDataString(w) + ".png?size=64\">" : "") + Esc(Json.Str(p, "Name"));
        }

        static string Markdown(Config cfg, string name, DateTime start, double dur, List<Fight> fights, List<KeyValuePair<double, string>> markers)
        {
            var s = Summarize(fights);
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

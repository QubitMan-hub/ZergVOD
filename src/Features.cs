// Optional Albion features. Every one is off by default, and when it is off nothing here runs:
// no polling, no timers, no network. Data comes only from public sources: the official gameinfo API
// (killboard, battles) and the Albion Data Project price API. Nothing reads or touches the game itself.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Web.Script.Serialization;

namespace ZergVOD
{
    /// Plain HTTP with an honest User-Agent, one request at a time and at least a second apart.
    static class Http
    {
        static readonly object gate = new object();
        static DateTime last = DateTime.MinValue;

        public static void Throttle()
        {
            lock (gate)
            {
                double wait = 1000 - (DateTime.UtcNow - last).TotalMilliseconds;
                if (wait > 0) Thread.Sleep((int)wait);
                last = DateTime.UtcNow;
            }
        }

        public static HttpWebRequest Request(Config cfg, string url)
        {
            try { ServicePointManager.SecurityProtocol |= (SecurityProtocolType)3072 | (SecurityProtocolType)12288; } // TLS 1.2 + 1.3
            catch { ServicePointManager.SecurityProtocol |= (SecurityProtocolType)3072; }
            var req = (HttpWebRequest)WebRequest.Create(url);
            req.UserAgent = cfg.UserAgent;
            req.Timeout = 60000; req.ReadWriteTimeout = 60000;
            req.AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate;
            return req;
        }

        public static object GetJson(Config cfg, string url)
        {
            Throttle();
            using (var resp = Request(cfg, url).GetResponse())
            using (var sr = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
                return Json.Parse(sr.ReadToEnd());
        }
    }

    static class Silver
    {
        public static string Short(double v)
        {
            double a = Math.Abs(v);
            string s = a >= 1e6 ? (a / 1e6).ToString("0.0", CultureInfo.InvariantCulture) + "M" : a >= 1e3 ? (a / 1e3).ToString("0", CultureInfo.InvariantCulture) + "k" : a.ToString("0", CultureInfo.InvariantCulture);
            return (v < 0 ? "−" : "") + s;
        }
    }

    /// Item prices from the Albion Data Project (crowd-sourced market data, public API). Cached on disk for 6 hours.
    static class Prices
    {
        static readonly Dictionary<string, double[]> cache = new Dictionary<string, double[]>(); // key -> [price, unix time]
        static bool loaded;
        static string PathOf { get { return Path.Combine(Program.DataDir, "prices.json"); } }

        static string Host(string server)
        {
            switch ((server ?? "").ToLowerInvariant())
            {
                case "asia": return "https://east.albion-online-data.com";
                case "europe": return "https://europe.albion-online-data.com";
                default: return "https://west.albion-online-data.com";
            }
        }

        static double Now { get { return (DateTime.UtcNow - new DateTime(1970, 1, 1)).TotalSeconds; } }

        internal static Dictionary<string, double[]> ParseCache(string json)
        {
            var res = new Dictionary<string, double[]>();
            var d = Json.Parse(json) as Dictionary<string, object>;
            if (d == null) return res;
            foreach (var kv in d)
            {
                var a = kv.Value as IList;
                if (a != null && a.Count == 2)
                    res[kv.Key] = new[] { Convert.ToDouble(a[0], CultureInfo.InvariantCulture), Convert.ToDouble(a[1], CultureInfo.InvariantCulture) };
            }
            return res;
        }

        static void Load()
        {
            if (loaded) return;
            loaded = true;
            try
            {
                foreach (var kv in ParseCache(File.ReadAllText(PathOf))) cache[kv.Key] = kv.Value;
            }
            catch { }
        }

        static void Save()
        {
            try
            {
                var keep = cache.Where(kv => Now - kv.Value[1] < 7 * 86400).ToDictionary(kv => kv.Key, kv => (object)kv.Value);
                File.WriteAllText(PathOf, new JavaScriptSerializer().Serialize(keep));
            }
            catch { }
        }

        /// Total market value of what a player wore (equipment slots), in silver. 0 if unknown.
        public static double GearValue(Config cfg, object player)
        {
            var eq = Json.Get(player, "Equipment") as Dictionary<string, object>;
            if (eq == null) return 0;
            var items = new List<KeyValuePair<string, int>>();
            foreach (var slot in eq)
            {
                if (slot.Key == "Potion" || slot.Key == "Food") continue; // consumables: small and noisy
                string type = Json.Str(slot.Value, "Type");
                if (type.Length == 0) continue;
                int q = (int)Json.Num(slot.Value, "Quality"); if (q < 1) q = 1;
                items.Add(new KeyValuePair<string, int>(type, q));
            }
            if (items.Count == 0) return 0;
            lock (cache)
            {
                Load();
                var missing = items.Where(i => { double[] v; return !cache.TryGetValue(cfg.Server + "|" + i.Key + "|" + i.Value, out v) || Now - v[1] > 6 * 3600; }).ToList();
                if (missing.Count > 0)
                {
                    try
                    {
                        string ids = string.Join(",", missing.Select(m => m.Key).Distinct().ToArray());
                        var arr = Http.GetJson(cfg, Host(cfg.Server) + "/api/v2/stats/prices/" + Uri.EscapeDataString(ids).Replace("%2C", ",").Replace("%40", "@") + ".json?qualities=1,2,3,4,5") as IEnumerable;
                        var seen = new Dictionary<string, List<double>>();
                        if (arr != null)
                            foreach (var r in arr)
                            {
                                double p = Json.Num(r, "sell_price_min");
                                if (p <= 0) continue;
                                string k = Json.Str(r, "item_id") + "|" + (int)Json.Num(r, "quality");
                                if (!seen.ContainsKey(k)) seen[k] = new List<double>();
                                seen[k].Add(p);
                            }
                        foreach (var m in missing)
                        {
                            // the cheapest-city median is a fair "what it costs to replace" estimate; fall back to any quality
                            List<double> l;
                            if (!seen.TryGetValue(m.Key + "|" + m.Value, out l))
                                l = seen.Where(kv => kv.Key.StartsWith(m.Key + "|")).SelectMany(kv => kv.Value).ToList();
                            double price = 0;
                            if (l != null && l.Count > 0) { l.Sort(); price = l[l.Count / 2]; }
                            cache[cfg.Server + "|" + m.Key + "|" + m.Value] = new[] { price, Now };
                        }
                        Save();
                    }
                    catch (Exception e) { Log.Info("prices: " + e.Message); }
                }
                double total = 0;
                foreach (var i in items) { double[] v; if (cache.TryGetValue(cfg.Server + "|" + i.Key + "|" + i.Value, out v)) total += v[0]; }
                return total;
            }
        }
    }

    /// Weak-spot stats: one small record per kill/death, kept across sessions in stats.json (local only).
    static class Stats
    {
        static readonly object gate = new object();
        static Dictionary<string, object> data;
        static string PathOf { get { return Path.Combine(Program.DataDir, "stats.json"); } }

        static Dictionary<string, object> Data()
        {
            if (data != null) return data;
            try { data = Json.Parse(File.ReadAllText(PathOf)) as Dictionary<string, object>; } catch { }
            if (data == null) data = new Dictionary<string, object>();
            return data;
        }

        public static void Add(Config cfg, object ev, bool kill, string activity, double silver)
        {
            string id = Json.Str(ev, "EventId");
            if (id.Length == 0) return;
            lock (gate)
            {
                var d = Data();
                if (d.ContainsKey(id)) return;
                var killer = Json.Get(ev, "Killer"); var victim = Json.Get(ev, "Victim");
                var me = kill ? killer : victim; var foe = kill ? victim : killer;
                d[id] = new Dictionary<string, object>
                {
                    { "utc", Albion.Time(ev).ToString("o") }, { "kill", kill },
                    { "mine", Albion.Pretty(Albion.Item(Json.Get(me, "Equipment"), "MainHand")) }, { "myIp", Math.Round(Json.Num(me, "AverageItemPower")) },
                    { "foe", Albion.Pretty(Albion.Item(Json.Get(foe, "Equipment"), "MainHand")) }, { "foeIp", Math.Round(Json.Num(foe, "AverageItemPower")) },
                    { "foeName", Json.Str(foe, "Name") },
                    { "size", Math.Max(1, (int)Json.Num(ev, "numberOfParticipants")) + Math.Max(0, (int)Json.Num(ev, "groupMemberCount") - 1) },
                    { "activity", activity }, { "silver", Math.Round(silver) }
                };
                try
                {
                    string tmp = PathOf + ".tmp." + System.Threading.Thread.CurrentThread.ManagedThreadId;
                    File.WriteAllText(tmp, new JavaScriptSerializer { MaxJsonLength = int.MaxValue }.Serialize(d));
                    if (File.Exists(PathOf)) { try { File.Replace(tmp, PathOf, null); } catch { File.Copy(tmp, PathOf, true); try { File.Delete(tmp); } catch { } } }
                    else File.Move(tmp, PathOf);
                }
                catch { }
            }
        }

        static bool IsKill(Dictionary<string, object> r)
        {
            object v;
            return r != null && r.TryGetValue("kill", out v) && v is bool && (bool)v;
        }

        static object Row(string label, IEnumerable<Dictionary<string, object>> g)
        {
            int k = g.Count(IsKill), d = g.Count(r => !IsKill(r));
            return new Dictionary<string, object> { { "label", label }, { "kills", k }, { "deaths", d } };
        }

        /// Aggregates for the Stats page.
        public static object Summary()
        {
            List<Dictionary<string, object>> rows;
            lock (gate) rows = Data().Values.OfType<Dictionary<string, object>>().ToList();
            Func<Dictionary<string, object>, string, double> num = (r, k) => r.ContainsKey(k) && r[k] != null ? Convert.ToDouble(r[k], CultureInfo.InvariantCulture) : 0;
            Func<Dictionary<string, object>, string, string> str = (r, k) => r.ContainsKey(k) && r[k] != null ? r[k].ToString() : "";
            rows.Sort((a, b) => string.Compare(str(a, "utc"), str(b, "utc"), StringComparison.Ordinal));
            var deaths = rows.Where(r => !IsKill(r)).ToList();
            var res = new Dictionary<string, object>();
            res["total"] = rows.Count;
            res["kills"] = rows.Count - deaths.Count;
            res["deaths"] = deaths.Count;
            res["since"] = rows.Count > 0 ? str(rows[0], "utc") : null;
            res["byFoeWeapon"] = rows.Where(r => str(r, "foe") != "-" && str(r, "foe") != "").GroupBy(r => str(r, "foe"))
                .Select(g => Row(g.Key, g)).OrderByDescending(x => (int)((Dictionary<string, object>)x)["deaths"]).ThenBy(x => (int)((Dictionary<string, object>)x)["kills"]).Take(10).ToList();
            res["byGear"] = rows.Where(r => num(r, "myIp") > 0 && num(r, "foeIp") > 0).GroupBy(r =>
            {
                double diff = num(r, "myIp") - num(r, "foeIp");
                return diff <= -100 ? "0|They had 100+ more item power" : diff >= 100 ? "2|You had 100+ more item power" : "1|Within 100 item power";
            }).OrderBy(g => g.Key).Select(g => Row(g.Key.Substring(2), g)).ToList();
            res["bySize"] = rows.GroupBy(r =>
            {
                double n = num(r, "size");
                return n <= 2 ? "0|1v1 and duos" : n <= 5 ? "1|Small groups (3-5)" : n <= 20 ? "2|Medium fights (6-20)" : "3|Big fights (20+)";
            }).OrderBy(g => g.Key).Select(g => Row(g.Key.Substring(2), g)).ToList();
            res["repeatKillers"] = deaths.Where(r => str(r, "foeName").Length > 0).GroupBy(r => str(r, "foeName")).Where(g => g.Count() >= 2)
                .OrderByDescending(g => g.Count()).Take(8).Select(g => new Dictionary<string, object> { { "label", g.Key }, { "deaths", g.Count() }, { "weapon", str(g.Last(), "foe") } }).ToList();
            res["byBuild"] = rows.Where(r => str(r, "mine") != "-" && str(r, "mine") != "").GroupBy(r => str(r, "mine")).Select(g => Row(g.Key, g))
                .OrderByDescending(x => (int)((Dictionary<string, object>)x)["kills"] + (int)((Dictionary<string, object>)x)["deaths"]).Take(10).ToList();
            res["byActivity"] = rows.Where(r => str(r, "activity").Length > 0).GroupBy(r => Activities.Name(str(r, "activity"))).Select(g => Row(g.Key, g)).ToList();
            double lost = deaths.Sum(r => num(r, "silver")), destroyed = rows.Where(IsKill).Sum(r => num(r, "silver"));
            res["silver"] = lost + destroyed > 0 ? new Dictionary<string, object> { { "lost", lost }, { "destroyed", destroyed } } : null;
            return res;
        }
    }

    /// Activity presets: clip length and whether a session starts by itself.
    static class Activities
    {
        public static readonly string[] Keys = { "open", "hellgate", "corrupted", "mists", "arena" };
        static readonly string[] Names = { "Open world", "Hellgates", "Corrupted dungeons", "Mists", "Crystal arenas" };
        static readonly int[] Clip = { 0, 60, 60, 120, 90 };       // 0 = your clip length setting
        static readonly bool[] AutoSession = { false, true, true, false, true };

        public static string Name(string key) { int i = Array.IndexOf(Keys, key); return i >= 0 ? Names[i] : key; }
        public static int ClipSeconds(Config cfg)
        {
            int i = cfg.FeatActivities ? Array.IndexOf(Keys, cfg.Activity) : -1;
            return i > 0 && Clip[i] > 0 ? Clip[i] : cfg.BufferSeconds;
        }
        public static bool StartsSession(Config cfg) { int i = cfg.FeatActivities ? Array.IndexOf(Keys, cfg.Activity) : -1; return i >= 0 && AutoSession[i]; }
        public static string[] All { get { return Names; } }
    }

    /// Watches your own killboard while recording (only if a feature needs it) and acts on new kills/deaths
    /// after the fact: automatic clips, stats, the Discord card. Nothing is shown during play.
    class Killboard
    {
        readonly Config cfg;
        readonly Recorder rec;
        readonly HashSet<string> done = new HashSet<string>();
        DateTime nextUtc = DateTime.MinValue;
        int busy;

        public Killboard(Config cfg, Recorder rec) { this.cfg = cfg; this.rec = rec; }

        public bool Needed { get { return !string.IsNullOrEmpty(cfg.PlayerName) && (cfg.FeatAutoClips || cfg.FeatStats || cfg.FeatWebhook || cfg.FeatReview); } }

        /// Called from the 2 s UI timer. Polls every 60 s when clips or the webhook are on, else every 4 min (for the review).
        public void Tick()
        {
            if (!rec.Armed || !Needed || DateTime.UtcNow < nextUtc) return;
            bool fast = cfg.FeatAutoClips || cfg.FeatWebhook || cfg.FeatStats;
            nextUtc = DateTime.UtcNow.AddSeconds(fast ? 60 : 240);
            if (Interlocked.CompareExchange(ref busy, 1, 0) != 0) return;
            ThreadPool.QueueUserWorkItem(_ =>
            {
                try { Albion.Poll(cfg); if (fast) Process(); }
                catch (Exception e) { Log.Info("killboard watch: " + e.Message); }
                finally { busy = 0; }
            });
        }

        /// Acts on cached killboard events that are now recorded (public for the replay test).
        public void Process()
        {
            List<KeyValuePair<string, KeyValuePair<bool, object>>> evs;
            lock (Albion.Cache) evs = Albion.Cache.Select(kv => new KeyValuePair<string, KeyValuePair<bool, object>>(kv.Key, kv.Value)).ToList();
            DateTime since = rec.UtcAt(0);
            foreach (var e in evs.OrderBy(x => Albion.Time(x.Value.Value)))
            {
                bool kill = e.Value.Key; var ev = e.Value.Value;
                DateTime at = Albion.Time(ev);
                if (done.Contains(e.Key)) continue;
                if (at < since) { if (cfg.FeatStats) Stats.Add(cfg, ev, kill, null, cfg.FeatSilver ? Prices.GearValue(cfg, Json.Get(ev, "Victim")) : 0); done.Add(e.Key); continue; }
                double t = rec.StreamTime(at);
                if (cfg.FeatAutoClips && rec.StreamTime(DateTime.UtcNow) < t + cfg.HighlightPostSeconds + 2) continue; // not recorded yet
                done.Add(e.Key);
                var victim = Json.Get(ev, "Victim"); var killer = Json.Get(ev, "Killer");
                double silver = cfg.FeatSilver ? Prices.GearValue(cfg, victim) : 0;
                string activity = cfg.FeatActivities ? cfg.Activity : null;
                Log.Info("killboard event " + e.Key + ": " + (kill ? "kill of " + Json.Str(victim, "Name") : "death to " + Json.Str(killer, "Name")) + " at " + at.ToString("HH:mm:ss") + "Z"
                    + (cfg.FeatSilver ? ", gear " + Silver.Short(silver) + " silver" : "") + (cfg.FeatAutoClips ? ", clip" : "") + (cfg.FeatStats ? ", stats" : "") + (cfg.FeatWebhook ? ", webhook" : ""));
                if (cfg.FeatStats) Stats.Add(cfg, ev, kill, activity, silver);
                string clip = null;
                if (cfg.FeatAutoClips)
                {
                    string who = kill ? Json.Str(victim, "Name") : Json.Str(killer, "Name");
                    string label = (kill ? "Kill: " + who : "Death: by " + who) + (silver > 0 ? " · " + (kill ? "+" : "") + Silver.Short(kill ? silver : -silver) + " silver" : "");
                    string name = "Albion_" + at.ToLocalTime().ToString("yyyy-MM-dd_HH-mm-ss") + "_" + (kill ? "Kill_" : "Death_") + Regex.Replace(who, @"[^\w]", "");
                    clip = rec.SaveRange(t - cfg.HighlightPreSeconds, t + cfg.HighlightPostSeconds, name, label);
                    Log.Info("auto clip " + (clip ?? "skipped: " + rec.LastError));
                }
                if (cfg.FeatWebhook && (kill ? cfg.WebhookKills : cfg.WebhookDeaths)) Webhook.Post(cfg, ev, kill, clip, silver);
            }
        }
    }

    /// Optional: posts a kill/death card (and the clip, shrunk to fit) to a Discord webhook you paste in Settings.
    static class Webhook
    {
        public static bool Valid(string url)
        {
            return Regex.IsMatch(url ?? "", @"^https://(discord\.com|discordapp\.com|ptb\.discord\.com|canary\.discord\.com)/api/webhooks/\d+/[\w-]+$");
        }

        static readonly object postLock = new object();
        static readonly Queue<Action> postQueue = new Queue<Action>();
        static bool postRunning;

        static void EnqueuePost(Action work)
        {
            lock (postLock)
            {
                postQueue.Enqueue(work);
                if (postRunning) return;
                postRunning = true;
            }
            ThreadPool.QueueUserWorkItem(_ =>
            {
                while (true)
                {
                    Action next;
                    lock (postLock)
                    {
                        if (postQueue.Count == 0) { postRunning = false; return; }
                        next = postQueue.Dequeue();
                    }
                    try { next(); } catch { }
                }
            });
        }

        public static void Post(Config cfg, object ev, bool kill, string clip, double silver)
        {
            if (!Valid(cfg.WebhookUrl)) return;
            EnqueuePost(() =>
            {
                if (clip != null && File.Exists(clip))
                {
                    double dur = Ff.Duration(clip);
                    if (dur >= 1)
                    {
                        string req = "{\"start\":0,\"end\":" + Ff.F(dur) + ",\"limitMB\":10,\"tracks\":[0],\"height\":1080}";
                        ShareJob job = null;
                        // Wait briefly if another multi-kill webhook clip or manual Share is currently encoding.
                        for (int i = 0; i < 60 && job == null; i++)
                        {
                            job = Share.Start(cfg, clip, req, Path.Combine(cfg.ResolvedOutputDir, "Shared"), small => Send(cfg, ev, kill, small, silver), () => Send(cfg, ev, kill, null, silver));
                            if (job == null) Thread.Sleep(500);
                        }
                        if (job != null)
                        {
                            for (int i = 0; i < 240 && job.State == "running"; i++) Thread.Sleep(500);
                            return;
                        }
                    }
                }
                Send(cfg, ev, kill, null, silver);
            });
        }

        static void Send(Config cfg, object ev, bool kill, string file, double silver)
        {
            try
            {
                var killer = Json.Get(ev, "Killer"); var victim = Json.Get(ev, "Victim");
                string id = Json.Str(ev, "EventId");
                string main = Albion.Item(Json.Get(victim, "Equipment"), "MainHand");
                var fields = new List<object>
                {
                    new Dictionary<string, object> { { "name", "Killer" }, { "value", Line(killer) }, { "inline", true } },
                    new Dictionary<string, object> { { "name", "Victim" }, { "value", Line(victim) }, { "inline", true } },
                    new Dictionary<string, object> { { "name", "Fame" }, { "value", Json.Num(ev, "TotalVictimKillFame").ToString("#,0", CultureInfo.InvariantCulture) }, { "inline", true } }
                };
                if (silver > 0) fields.Add(new Dictionary<string, object> { { "name", "Gear value" }, { "value", Silver.Short(silver) + " silver (Albion Data Project prices)" }, { "inline", false } });
                var embed = new Dictionary<string, object>
                {
                    { "title", (kill ? "Kill: " + Json.Str(victim, "Name") : "Death: " + Json.Str(victim, "Name") + " killed by " + Json.Str(killer, "Name")) },
                    { "url", "https://albiononline.com/killboard/kill/" + id },
                    { "color", kill ? 0x3FB950 : 0xE5534B },
                    { "timestamp", Albion.Time(ev).ToString("o") },
                    { "fields", fields },
                    { "footer", new Dictionary<string, object> { { "text", "ZergVOD · data from the public Albion killboard" } } }
                };
                if (main.Length > 0) embed["thumbnail"] = new Dictionary<string, object> { { "url", "https://render.albiononline.com/v1/item/" + Uri.EscapeDataString(main) + ".png?size=128" } };
                string payload = new JavaScriptSerializer().Serialize(new Dictionary<string, object> { { "username", "ZergVOD" }, { "embeds", new[] { embed } } });

                string boundary = "zergvod" + Guid.NewGuid().ToString("N");
                Http.Throttle();
                var req = Http.Request(cfg, cfg.WebhookUrl);
                req.Method = "POST";
                req.ContentType = "multipart/form-data; boundary=" + boundary;
                using (var body = req.GetRequestStream())
                {
                    Action<string> w = s => { var b = Encoding.UTF8.GetBytes(s); body.Write(b, 0, b.Length); };
                    w("--" + boundary + "\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n" + payload + "\r\n");
                    if (file != null && File.Exists(file) && new FileInfo(file).Length < 10 * 1024 * 1024)
                    {
                        w("--" + boundary + "\r\nContent-Disposition: form-data; name=\"files[0]\"; filename=\"" + Path.GetFileName(file).Replace("\"", "") + "\"\r\nContent-Type: video/mp4\r\n\r\n");
                        using (var f = File.OpenRead(file)) f.CopyTo(body);
                        w("\r\n");
                    }
                    w("--" + boundary + "--\r\n");
                }
                using (req.GetResponse()) { }
                Log.Info("webhook posted " + id);
            }
            catch (Exception e) { Log.Info("webhook: " + e.Message); }
        }

        static string Line(object p)
        {
            string g = Json.Str(p, "GuildName");
            return Json.Str(p, "Name") + (g.Length > 0 ? " [" + g + "]" : "") + "\n" + Albion.Pretty(Albion.Item(Json.Get(p, "Equipment"), "MainHand")) + " · " + Math.Round(Json.Num(p, "AverageItemPower")) + " IP";
        }
    }

    /// ZvZ: finds official battle reports overlapping a session and writes <video>.battles.json for the Recordings window.
    static class Battles
    {
        public static void ForSession(Config cfg, string video, DateTime startUtc, double dur)
        {
            try
            {
                string pid = Albion.PlayerId(cfg);
                if (pid == null) return;
                var me = Albion.Get(cfg, "players/" + pid);
                string gid = Json.Str(me, "GuildId");
                if (gid.Length == 0) { Log.Info("battles: no guild"); return; }
                var list = Albion.Get(cfg, "battles?range=week&offset=0&limit=20&sort=recent&guildId=" + gid) as IEnumerable;
                var outp = new List<object>();
                if (list != null)
                    foreach (var b in list)
                    {
                        DateTime s = Parse(Json.Str(b, "startTime")), e = Parse(Json.Str(b, "endTime"));
                        if (e < startUtc || s > startUtc.AddSeconds(dur)) continue;
                        string bid = Json.Str(b, "id");
                        var guilds = new List<object>();
                        var gd = Json.Get(b, "guilds") as Dictionary<string, object>;
                        if (gd != null) foreach (var g in gd.Values)
                                guilds.Add(new Dictionary<string, object> { { "name", Json.Str(g, "name") }, { "alliance", Json.Str(g, "alliance") }, { "kills", Json.Num(g, "kills") }, { "deaths", Json.Num(g, "deaths") }, { "mine", Json.Str(g, "id") == gid } });
                        var ad = Json.Get(b, "alliances") as Dictionary<string, object>;
                        var alliances = new List<object>();
                        if (ad != null) foreach (var a in ad.Values)
                                alliances.Add(new Dictionary<string, object> { { "name", Json.Str(a, "name") }, { "kills", Json.Num(a, "kills") }, { "deaths", Json.Num(a, "deaths") } });
                        var deaths = new List<object>();
                        for (int off = 0; off < 200; off += 50)
                        {
                            var evs = Albion.Get(cfg, "events/battle/" + bid + "?offset=" + off + "&limit=50") as ICollection;
                            if (evs == null) break;
                            foreach (var ev in evs)
                            {
                                var v = Json.Get(ev, "Victim");
                                if (Json.Str(v, "GuildId") != gid) continue;
                                deaths.Add(new Dictionary<string, object>
                                {
                                    { "t", Math.Round((Albion.Time(ev) - startUtc).TotalSeconds, 1) }, { "name", Json.Str(v, "Name") },
                                    { "by", Json.Str(Json.Get(ev, "Killer"), "Name") }, { "byGuild", Json.Str(Json.Get(ev, "Killer"), "GuildName") },
                                    { "weapon", Albion.Pretty(Albion.Item(Json.Get(v, "Equipment"), "MainHand")) }, { "eventId", Json.Str(ev, "EventId") }
                                });
                            }
                            if (evs.Count < 50) break;
                        }
                        outp.Add(new Dictionary<string, object>
                        {
                            { "id", bid }, { "t", Math.Round((s - startUtc).TotalSeconds, 1) }, { "end", Math.Round((e - startUtc).TotalSeconds, 1) },
                            { "kills", Json.Num(b, "totalKills") }, { "fame", Json.Num(b, "totalFame") },
                            { "players", (Json.Get(b, "players") as ICollection ?? new object[0]).Count },
                            { "guilds", guilds.OrderByDescending(g => (double)((Dictionary<string, object>)g)["kills"]).Take(8).ToList() },
                            { "alliances", alliances.OrderByDescending(g => (double)((Dictionary<string, object>)g)["kills"]).Take(6).ToList() },
                            { "deaths", deaths.OrderBy(d => (double)((Dictionary<string, object>)d)["t"]).ToList() }
                        });
                    }
                string path = Path.Combine(Path.GetDirectoryName(video), Path.GetFileNameWithoutExtension(video) + ".battles.json");
                if (outp.Count > 0) File.WriteAllText(path, new JavaScriptSerializer { MaxJsonLength = int.MaxValue }.Serialize(outp));
                Log.Info("battles: " + outp.Count + " for " + video);
            }
            catch (Exception e) { Log.Info("battles: " + e.Message); }
        }

        static DateTime Parse(string s)
        {
            DateTime t;
            s = Regex.Replace(s ?? "", @"(\.\d{7})\d+", "$1");
            return DateTime.TryParse(s, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal, out t) ? t : DateTime.MinValue;
        }
    }

    /// Storage: a total cap, session retention, starred items, and the optional "shrink old sessions".
    /// Everything it removes goes to the Recycle Bin.
    static class Storage
    {
        static readonly object gate = new object();
        static string StarPath { get { return Path.Combine(Program.DataDir, "starred.json"); } }
        static HashSet<string> starred;

        static HashSet<string> Starred()
        {
            if (starred != null) return starred;
            starred = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            try { var a = Json.Parse(File.ReadAllText(StarPath)) as IEnumerable; if (a != null) foreach (var x in a) starred.Add(x.ToString()); } catch { }
            return starred;
        }

        public static bool IsStarred(string path) { lock (gate) return Starred().Contains(Path.GetFileName(path)); }

        public static void SetStar(string path, bool on)
        {
            lock (gate)
            {
                var s = Starred();
                if (on) s.Add(Path.GetFileName(path)); else s.Remove(Path.GetFileName(path));
                try { File.WriteAllText(StarPath, new JavaScriptSerializer().Serialize(s.ToArray())); } catch { }
            }
        }

        /// The default cap: 10% of the drive's free space, at least 20 GB.
        public static int DefaultLimitGB(Config cfg)
        {
            long free = Ff.FreeBytes(cfg.ResolvedOutputDir.Length > 0 && Directory.Exists(cfg.ResolvedOutputDir) ? cfg.ResolvedOutputDir : Environment.GetFolderPath(Environment.SpecialFolder.MyVideos));
            return Math.Max(20, (int)(free / 10 / 1000000000L));
        }

        public static long LimitBytes(Config cfg) { return (cfg.StorageLimitGB > 0 ? cfg.StorageLimitGB : DefaultLimitGB(cfg)) * 1000000000L; }

        static IEnumerable<FileInfo> Videos(Config cfg, string sub)
        {
            var d = new DirectoryInfo(Path.Combine(cfg.ResolvedOutputDir, sub));
            return d.Exists ? d.GetFiles("*.mp4") : Enumerable.Empty<FileInfo>();
        }

        /// Bytes ZergVOD's recordings use (sessions, clips, shared copies, callouts).
        public static long Used(Config cfg)
        {
            long n = 0;
            foreach (var sub in new[] { "Sessions", "Clips", "Shared", "Callouts" })
            {
                var d = new DirectoryInfo(Path.Combine(cfg.ResolvedOutputDir, sub));
                if (!d.Exists) continue;
                try { foreach (var f in d.GetFiles("*", SearchOption.AllDirectories)) n += f.Length; } catch { }
            }
            return n;
        }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        struct SHFILEOPSTRUCT64 { public IntPtr hwnd; public uint wFunc; public string pFrom; public string pTo; public ushort fFlags; public bool fAnyOperationsAborted; public IntPtr hNameMappings; public string lpszProgressTitle; }
        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, CharSet = System.Runtime.InteropServices.CharSet.Unicode, Pack = 1)]
        struct SHFILEOPSTRUCT32 { public IntPtr hwnd; public uint wFunc; public string pFrom; public string pTo; public ushort fFlags; public bool fAnyOperationsAborted; public IntPtr hNameMappings; public string lpszProgressTitle; }
        [System.Runtime.InteropServices.DllImport("shell32.dll", EntryPoint = "SHFileOperationW", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern int SHFileOperation64(ref SHFILEOPSTRUCT64 op);
        [System.Runtime.InteropServices.DllImport("shell32.dll", EntryPoint = "SHFileOperationW", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern int SHFileOperation32(ref SHFILEOPSTRUCT32 op);

        static bool SilentRecyclePath(string path)
        {
            if (string.IsNullOrEmpty(path) || (!File.Exists(path) && !Directory.Exists(path))) return true;
            // FO_DELETE=3; FOF_SILENT(0x4) | FOF_NOCONFIRMATION(0x10) | FOF_ALLOWUNDO(0x40) | FOF_NOERRORUI(0x400) = 0x0454
            const ushort flags = 0x0454;
            string pFrom = Path.GetFullPath(path) + "\0\0";
            int rc;
            if (IntPtr.Size == 8)
            {
                var op = new SHFILEOPSTRUCT64 { wFunc = 3, pFrom = pFrom, fFlags = flags };
                rc = SHFileOperation64(ref op);
            }
            else
            {
                var op = new SHFILEOPSTRUCT32 { wFunc = 3, pFrom = pFrom, fFlags = flags };
                rc = SHFileOperation32(ref op);
            }
            return rc == 0;
        }

        static long DirSize(string dir)
        {
            if (!Directory.Exists(dir)) return 0;
            long n = 0;
            try { foreach (var f in new DirectoryInfo(dir).GetFiles("*", SearchOption.AllDirectories)) n += f.Length; } catch { }
            return n;
        }

        public static void Recycle(string video)
        {
            string dir = Path.GetDirectoryName(video), stem = Path.GetFileNameWithoutExtension(video);
            if (File.Exists(video) && !SilentRecyclePath(video))
                throw new IOException("Could not move " + Path.GetFileName(video) + " to the Recycle Bin (file may be in use).");
            foreach (var ext in new[] { ".session.json", ".draw.json", ".battles.json" })
                SilentRecyclePath(Path.Combine(dir, stem + ext));
            SilentRecyclePath(Path.Combine(dir, stem + "_review"));
            SetStar(video, false);
        }

        /// Old sessions past their keep time, then oldest-first (sessions before clips) until under the cap. Starred items stay.
        /// Returns how many items were moved to the Recycle Bin.
        public static int Enforce(Config cfg, string protect)
        {
            int n = 0;
            lock (gate)
            {
                try
                {
                    // Clean up any stale *.mp4.bak files left behind by interrupted chapter remuxes.
                    string sessDir = Path.Combine(cfg.ResolvedOutputDir, "Sessions");
                    if (Directory.Exists(sessDir))
                        foreach (var bak in Directory.GetFiles(sessDir, "*.mp4.bak"))
                            try { if ((DateTime.UtcNow - File.GetLastWriteTimeUtc(bak)).TotalMinutes > 10) File.Delete(bak); } catch { }
                    var now = DateTime.Now;
                    if (cfg.SessionKeepDays > 0)
                        foreach (var f in Videos(cfg, "Sessions").ToList())
                            if (!IsStarred(f.FullName) && !Same(f.FullName, protect) && (now - f.LastWriteTime).TotalDays > cfg.SessionKeepDays)
                            {
                                try { Recycle(f.FullName); n++; Log.Info("retention: recycled " + f.Name); } catch (Exception ex) { Log.Info("retention: " + ex.Message); }
                            }
                    long limit = LimitBytes(cfg), used = Used(cfg);
                    if (used > limit)
                    {
                        var order = Videos(cfg, "Sessions").OrderBy(f => f.LastWriteTime)
                            .Concat(Videos(cfg, "Shared").OrderBy(f => f.LastWriteTime))
                            .Concat(Videos(cfg, "Clips").OrderBy(f => f.LastWriteTime)).ToList();
                        foreach (var f in order)
                        {
                            if (used <= limit) break;
                            if (IsStarred(f.FullName) || Same(f.FullName, protect)) continue;
                            long len = f.Length + DirSize(Path.Combine(f.DirectoryName, Path.GetFileNameWithoutExtension(f.Name) + "_review"));
                            try { Recycle(f.FullName); n++; used -= len; Log.Info("storage cap: recycled " + f.Name); }
                            catch (Exception ex) { Log.Info("storage cap: " + ex.Message); }
                        }
                    }
                }
                catch (Exception e) { Log.Info("storage: " + e.Message); }
            }
            return n;
        }

        static bool Same(string a, string b) { return b != null && string.Equals(Path.GetFullPath(a), Path.GetFullPath(b), StringComparison.OrdinalIgnoreCase); }

        // ---------- shrink old sessions (optional) ----------
        [System.Runtime.InteropServices.DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LASTINPUTINFO p);
        struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }

        public static double IdleSeconds()
        {
            var li = new LASTINPUTINFO { cbSize = 8 };
            return GetLastInputInfo(ref li) ? (unchecked((uint)Environment.TickCount - li.dwTime)) / 1000.0 : 0;
        }

        static int shrinking;
        static readonly Dictionary<string, KeyValuePair<long, string>> codecCache = new Dictionary<string, KeyValuePair<long, string>>(StringComparer.OrdinalIgnoreCase);

        /// Re-encodes one old H.264 session to AV1 (if supported) or HEVC when the PC is on AC power, idle,
        /// and Albion is not running. Aborts immediately if Albion launches or the PC is used.
        public static void MaybeShrink(Config cfg, bool recording)
        {
            if (!cfg.ShrinkOldSessions || recording || Interlocked.CompareExchange(ref shrinking, 1, 0) != 0) return;
            ThreadPool.QueueUserWorkItem(_ =>
            {
                System.Diagnostics.Process p = null;
                string tmp = null;
                try
                {
                    if (System.Windows.Forms.SystemInformation.PowerStatus.PowerLineStatus != System.Windows.Forms.PowerLineStatus.Online || IdleSeconds() < 600) return;
                    if (ProcessScan.FindMatchingPids(cfg.GameExe).Count > 0) return;
                    if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) return;
                    string targetCodec;
                    string enc = ArchivalEncoder(cfg.Quality + 2, out targetCodec);
                    if (enc == null) return;
                    var f = Videos(cfg, "Sessions").Where(v => (DateTime.Now - v.LastWriteTime).TotalDays >= cfg.ShrinkAfterDays && !v.Name.EndsWith(".tmp.mp4") && !IsStarred(v.FullName)).OrderBy(v => v.LastWriteTime)
                        .FirstOrDefault(v => CachedCodec(v) == "h264");
                    if (f == null) return;
                    tmp = Path.Combine(f.DirectoryName, Path.GetFileNameWithoutExtension(f.Name) + ".tmp.mp4");
                    string tag = targetCodec == "hevc" ? " -tag:v hvc1" : "";
                    Log.Info("shrink: " + f.Name + " -> " + targetCodec + " with " + enc);
                    var psi = new System.Diagnostics.ProcessStartInfo(Ff.Ffmpeg, "-hide_banner -loglevel error -y -i \"" + f.FullName + "\" -map 0:v -map 0:a -map_metadata 0 -map_chapters 0 -c copy -c:v " + enc + tag + " -movflags +faststart \"" + tmp + "\"")
                    { UseShellExecute = false, CreateNoWindow = true };
                    p = System.Diagnostics.Process.Start(psi);
                    Job.Assign(p);
                    try { p.PriorityClass = System.Diagnostics.ProcessPriorityClass.Idle; } catch { }
                    while (!p.WaitForExit(2000))
                        if (IdleSeconds() < 60 || System.Windows.Forms.SystemInformation.PowerStatus.PowerLineStatus != System.Windows.Forms.PowerLineStatus.Online || ProcessScan.FindMatchingPids(cfg.GameExe).Count > 0)
                        { try { p.Kill(); } catch { } p.WaitForExit(); Log.Info("shrink: paused (PC active or Albion launched)"); return; }
                    if (p.ExitCode != 0 || !File.Exists(tmp)) { lock (codecCache) codecCache[f.FullName] = new KeyValuePair<long, string>(f.LastWriteTimeUtc.Ticks, "skip"); return; }
                    double a = Ff.Duration(f.FullName), b = Ff.Duration(tmp);
                    if (Math.Abs(a - b) > 0.5 || Streams(tmp) != Streams(f.FullName) || new FileInfo(tmp).Length >= f.Length)
                    {
                        Log.Info("shrink: check failed (" + a + " vs " + b + "), kept original");
                        lock (codecCache) codecCache[f.FullName] = new KeyValuePair<long, string>(f.LastWriteTimeUtc.Ticks, "skip");
                        return;
                    }
                    var stamp = f.LastWriteTime;
                    long before = f.Length, after = new FileInfo(tmp).Length;
                    lock (gate)
                    {
                        if (!SilentRecyclePath(f.FullName)) { Log.Info("shrink: original is in use, skipped"); return; }
                        File.Move(tmp, f.FullName);
                        tmp = null;
                        File.SetLastWriteTime(f.FullName, stamp); // keep its place in the list and the retention clock
                    }
                    lock (codecCache) codecCache[f.FullName] = new KeyValuePair<long, string>(stamp.ToUniversalTime().Ticks, targetCodec);
                    Log.Info("shrink: " + f.Name + " " + (before >> 20) + " MB -> " + (after >> 20) + " MB (" + targetCodec + ")");
                }
                catch (Exception e) { Log.Info("shrink: " + e.Message); }
                finally { if (tmp != null) TryDelete(tmp); if (p != null) p.Dispose(); shrinking = 0; }
            });
        }

        static string CachedCodec(FileInfo f)
        {
            long stamp = f.LastWriteTimeUtc.Ticks;
            lock (codecCache)
            {
                KeyValuePair<long, string> hit;
                if (codecCache.TryGetValue(f.FullName, out hit) && hit.Key == stamp) return hit.Value;
            }
            string c = Codec(f.FullName);
            if (!string.IsNullOrEmpty(c)) lock (codecCache) codecCache[f.FullName] = new KeyValuePair<long, string>(stamp, c);
            return c;
        }

        static void TryDelete(string f) { try { File.Delete(f); } catch { } }

        static string ArchivalEncoder(int q, out string codec)
        {
            codec = "hevc";
            try
            {
                string path = Path.Combine(Program.DataDir, "encoder.txt");
                if (!File.Exists(path)) return null;
                var pipes = new List<string>();
                foreach (var line in File.ReadAllLines(path))
                {
                    var kv = line.Split('|');
                    if (kv.Length == 2 && !kv[0].StartsWith("screenmask/")) pipes.Add(kv[1].Trim());
                }
                // Prefer hardware AV1 when the GPU supports it (plays natively in Edge/Windows 11, smallest files)
                string av1 = pipes.FirstOrDefault(x => x.StartsWith("av1-"));
                if (av1 != null)
                {
                    codec = "av1";
                    int aq = (q + 2) * 4;
                    if (av1.Contains("-nvenc")) return "av1_nvenc -preset p6 -rc vbr -cq " + (q + 2) + " -b:v 0";
                    if (av1.Contains("-qsv")) return "av1_qsv -preset slower -global_quality " + aq;
                    if (av1.Contains("-amf")) return "av1_amf -quality quality -rc cqp -qp_i " + aq + " -qp_p " + (aq + 8);
                }
                if (!Ff.HevcPlayable()) return null;
                string hevc = pipes.FirstOrDefault(x => x.StartsWith("hevc-"));
                string src = hevc ?? pipes.FirstOrDefault() ?? "";
                if (src.Contains("-nvenc")) return "hevc_nvenc -preset p6 -rc vbr -cq " + q + " -b:v 0";
                if (src.Contains("-qsv")) return "hevc_qsv -preset slower -global_quality " + q;
                if (src.Contains("-amf")) return "hevc_amf -quality quality -rc cqp -qp_i " + q + " -qp_p " + (q + 2);
            }
            catch { }
            return null;
        }

        static string Codec(string f)
        {
            string o;
            Ff.Run(Ff.Ffprobe, "-v error -select_streams v:0 -show_entries stream=codec_name -of default=nw=1:nk=1 \"" + f + "\"", out o, 15000);
            return o.Trim();
        }

        static int Streams(string f)
        {
            string o;
            // Count only video + audio streams (ignore mov_text chapter streams that MP4 muxing adds/normalizes).
            Ff.Run(Ff.Ffprobe, "-v error -show_entries stream=codec_type -of csv=p=0 \"" + f + "\"", out o, 15000);
            return o.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries).Count(t => t == "video" || t == "audio");
        }
    }
}

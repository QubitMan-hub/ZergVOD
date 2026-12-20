// In-app Recordings window: a tiny loopback HTTP server + an Edge app window (Edge ships with Windows).
// Nothing runs until the window is first opened; then the server idles at ~0 CPU.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;

namespace ZergVOD
{
    class Library
    {
        readonly Config cfg;
        readonly Func<string> status;
        TcpListener listener;
        int port;
        string token;
        string pendingSelect;
        int listEpoch;
        bool samePort;
        DateTime lastPing = DateTime.MinValue;
        readonly object startLock = new object();
        readonly object storageLock = new object();
        readonly Semaphore thumbGate = new Semaphore(4, 4); // up to 4 ffmpeg thumbnailers at once for snappy grid loads
        readonly Dictionary<string, Dictionary<string, object>> meta = new Dictionary<string, Dictionary<string, object>>(StringComparer.OrdinalIgnoreCase);
        readonly Dictionary<string, Dictionary<string, string>> notes = new Dictionary<string, Dictionary<string, string>>(StringComparer.OrdinalIgnoreCase);
        static string ToJson(object o) { return new JavaScriptSerializer { MaxJsonLength = int.MaxValue }.Serialize(o); }
        string MetaPath { get { return Path.Combine(Program.DataDir, "library.json"); } }
        string NotesPath { get { return Path.Combine(Program.DataDir, "notes.json"); } }
        string ThumbDir { get { return Path.Combine(Program.DataDir, "thumbs"); } }

        readonly Action<Action> onUi;
        public Action OpenSettings = delegate { };
        public Func<bool> Recording = () => false;
        public Func<int> PendingSaves = () => 0;
        public Action Quit = delegate { };
        public Library(Config cfg, Func<string> status, Action<Action> onUi) { this.cfg = cfg; this.status = status; this.onUi = onUi; }

        public void StartListening() { try { EnsureStarted(); } catch (Exception e) { Log.Info("library listen: " + e.Message); } }
        public void StopListening() { lock (startLock) { try { if (listener != null) { listener.Stop(); listener = null; } } catch { } } }

        /// Puts a file on the clipboard the way Explorer does, so Ctrl+V in Discord attaches it.
        void CopyFile(string path)
        {
            onUi(() =>
            {
                try
                {
                    var sc = new System.Collections.Specialized.StringCollection();
                    sc.Add(path);
                    var data = new System.Windows.Forms.DataObject();
                    data.SetFileDropList(sc);
                    System.Windows.Forms.Clipboard.SetDataObject(data, true, 5, 100);
                }
                catch (Exception e) { Log.Info("clipboard: " + e.Message); }
            });
        }

        string Root { get { return cfg.ResolvedOutputDir; } }

        void EnsureStarted()
        {
            lock (startLock)
            {
                if (listener != null) return;
                try
                {
                    var saved = Json.Parse(File.ReadAllText(MetaPath)) as Dictionary<string, object>;
                    if (saved != null) foreach (var kv in saved) { var d = kv.Value as Dictionary<string, object>; if (d != null) meta[kv.Key] = d; }
                }
                catch { }
                LoadNotes();
                // Same port and secret across restarts (kept in the user's own LocalAppData), so an open
                // Recordings window simply reconnects when ZergVOD restarts.
                string keyFile = Path.Combine(Program.DataDir, "viewer.key");
                int want = 0;
                try { var k = File.ReadAllText(keyFile).Split('|'); want = int.Parse(k[0]); token = k[1]; } catch { }
                if (string.IsNullOrEmpty(token) || token.Length < 32) token = Guid.NewGuid().ToString("N") + Guid.NewGuid().ToString("N");
                // Retry the saved port briefly on quick restarts/updates so any already-open Recordings window stays connected.
                if (want > 0)
                {
                    for (int attempt = 0; attempt < 8 && listener == null; attempt++)
                    {
                        try
                        {
                            // no ReuseAddress: on Windows it would let us bind on top of a socket that is still listening
                            var l = new TcpListener(IPAddress.Loopback, want);
                            l.Start();
                            listener = l;
                        }
                        catch (SocketException) { if (attempt < 7) Thread.Sleep(100); }
                    }
                }
                if (listener == null) { listener = new TcpListener(IPAddress.Loopback, 0); listener.Start(); }
                // Not inheritable: otherwise Edge and ffmpeg, started by us, keep the port open after we quit,
                // and a restarted ZergVOD (an update) would find the page talking to a dead socket.
                SetHandleInformation(listener.Server.Handle, 1 /* HANDLE_FLAG_INHERIT */, 0);
                port = ((IPEndPoint)listener.LocalEndpoint).Port;
                samePort = port == want;
                try { File.WriteAllText(keyFile, port + "|" + token); } catch { }
                var t = new Thread(() =>
                {
                    while (true)
                    {
                        TcpClient c;
                        try { c = listener.AcceptTcpClient(); } catch { return; }
                        ThreadPool.QueueUserWorkItem(_ => Handle(c));
                    }
                }) { IsBackground = true, Name = "library-http" };
                t.Start();
                Log.Info("library on 127.0.0.1:" + port);
            }
        }

        // ---------- window ----------
        delegate bool EnumProc(IntPtr h, IntPtr l);
        [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder sb, int n);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
        [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
        [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
        [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
        [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, int msg, IntPtr w, IntPtr l);
        [DllImport("kernel32.dll")] static extern bool SetHandleInformation(IntPtr h, int mask, int flags);
        [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
        [DllImport("kernel32.dll", SetLastError = true)] static extern bool CloseHandle(IntPtr h);
        [DllImport("kernel32.dll", SetLastError = true)] static extern bool ReadProcessMemory(IntPtr hProc, IntPtr addr, byte[] buf, int size, out IntPtr read);
        [DllImport("ntdll.dll")] static extern int NtQueryInformationProcess(IntPtr hProc, int cls, out PROCESS_BASIC_INFORMATION pbi, int len, out int retLen);
        [StructLayout(LayoutKind.Sequential)] struct PROCESS_BASIC_INFORMATION { public IntPtr Reserved1, PebBaseAddress, Reserved2_0, Reserved2_1, UniqueProcessId, Reserved3; }

        /// Reads another same-user 64-bit process's command line via its PEB (fast, ~1 ms, zero WMI).
        static string ReadCommandLine(int pid)
        {
            IntPtr h = OpenProcess(0x0410 /* PROCESS_QUERY_INFORMATION | PROCESS_VM_READ */, false, pid);
            if (h == IntPtr.Zero) return null;
            try
            {
                PROCESS_BASIC_INFORMATION pbi; int ret;
                if (NtQueryInformationProcess(h, 0, out pbi, Marshal.SizeOf(typeof(PROCESS_BASIC_INFORMATION)), out ret) != 0 || pbi.PebBaseAddress == IntPtr.Zero) return null;
                var ptrBuf = new byte[8]; IntPtr read;
                // 64-bit PEB: ProcessParameters pointer is at offset 0x20; RTL_USER_PROCESS_PARAMETERS.CommandLine UNICODE_STRING is at offset 0x70 (Length:2, MaxLen:2, Pad:4, Buffer:8)
                if (!ReadProcessMemory(h, IntPtr.Add(pbi.PebBaseAddress, 0x20), ptrBuf, 8, out read)) return null;
                IntPtr procParams = new IntPtr(BitConverter.ToInt64(ptrBuf, 0));
                if (procParams == IntPtr.Zero) return null;
                var us = new byte[16];
                if (!ReadProcessMemory(h, IntPtr.Add(procParams, 0x70), us, 16, out read)) return null;
                int len = BitConverter.ToUInt16(us, 0);
                IntPtr strPtr = new IntPtr(BitConverter.ToInt64(us, 8));
                if (len <= 0 || len > 16384 || strPtr == IntPtr.Zero) return null;
                var chars = new byte[len];
                if (!ReadProcessMemory(h, strPtr, chars, len, out read)) return null;
                return Encoding.Unicode.GetString(chars);
            }
            catch { return null; }
            finally { CloseHandle(h); }
        }

        /// Terminates any orphaned/windowless Edge processes still holding our private ZergVOD\window profile lock,
        /// so launching Edge --app never silently hands off to a dead windowless browser process.
        /// Never touches the user's normal Edge browser.
        static void KillOrphanedViewer(string profile)
        {
            var killed = new List<Process>();
            try
            {
                foreach (var p in Process.GetProcessesByName("msedge"))
                {
                    try
                    {
                        string cmd = ReadCommandLine(p.Id);
                        if (cmd != null && cmd.IndexOf(profile, StringComparison.OrdinalIgnoreCase) >= 0)
                        {
                            p.Kill();
                            killed.Add(p);
                        }
                        else p.Dispose();
                    }
                    catch { try { p.Dispose(); } catch { } }
                }
                foreach (var p in killed)
                {
                    try { p.WaitForExit(1500); } catch { }
                    try { p.Dispose(); } catch { }
                }
            }
            catch { }
        }

        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hWnd, out int pid);
        volatile bool viewerSeen;

        static IntPtr FindViewer(out bool errorPage)
        {
            IntPtr found = IntPtr.Zero;
            bool err = false;
            string profile = Path.Combine(Program.DataDir, "window");
            EnumWindows((h, l) =>
            {
                if (!IsWindowVisible(h)) return true;
                var t = new StringBuilder(256); GetWindowText(h, t, 256);
                var c = new StringBuilder(64); GetClassName(h, c, 64);
                string title = t.ToString();
                if (c.ToString().StartsWith("Chrome_WidgetWin"))
                {
                    if (title == "ZergVOD") { found = h; err = false; return false; }
                    if (title == "127.0.0.1" || title.StartsWith("127.0.0.1:"))
                    {
                        // Never match or close an unrelated Edge/Chrome window visiting another local dev server.
                        int wpid;
                        GetWindowThreadProcessId(h, out wpid);
                        string cmd = ReadCommandLine(wpid);
                        if (!string.IsNullOrEmpty(cmd) && cmd.IndexOf(profile, StringComparison.OrdinalIgnoreCase) >= 0)
                        { found = h; err = true; }
                    }
                }
                return true;
            }, IntPtr.Zero);
            errorPage = err;
            return found;
        }
        static IntPtr FindViewer() { bool ignored; return FindViewer(out ignored); }

        static string FindEdge()
        {
            foreach (var root in new[] { Microsoft.Win32.Registry.LocalMachine, Microsoft.Win32.Registry.CurrentUser })
                try
                {
                    using (var k = root.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\msedge.exe"))
                    { var v = k == null ? null : k.GetValue("") as string; if (v != null && File.Exists(v)) return v; }
                }
                catch { }
            foreach (var p in new[] { Environment.GetEnvironmentVariable("ProgramFiles(x86)"), Environment.GetEnvironmentVariable("ProgramFiles") })
                if (p != null && File.Exists(Path.Combine(p, @"Microsoft\Edge\Application\msedge.exe"))) return Path.Combine(p, @"Microsoft\Edge\Application\msedge.exe");
            return null;
        }

        /// Opens (or focuses) the Recordings window, optionally selecting a file.
        public void Open(string selectPath)
        {
            EnsureStarted();
            string id = selectPath != null ? Id(selectPath) : null;
            bool viewerError;
            IntPtr w = FindViewer(out viewerError);
            if (w != IntPtr.Zero && !viewerError && (samePort || viewerSeen || (DateTime.UtcNow - lastPing).TotalSeconds < 10)) // the open window polls this port and will pick it up
            {
                Interlocked.Exchange(ref pendingSelect, id); // the open page picks this up on its next poll
                if (IsIconic(w)) ShowWindow(w, 9);
                SetForegroundWindow(w);
                return;
            }
            string url = "http://127.0.0.1:" + port + "/?t=" + token + (id != null ? "#" + id : "");
            string edge = FindEdge();
            if (edge == null) { Process.Start(url); return; }
            // a fresh profile: the old "viewer" one came over from GankCam with its icon cached
            string profile = Path.Combine(Program.DataDir, "window");
            if (w == IntPtr.Zero) try { var old = Path.Combine(Program.DataDir, "viewer"); if (Directory.Exists(old)) Directory.Delete(old, true); } catch { }
            var psi = new ProcessStartInfo(edge, "--app=\"" + url + "\" --new-window --user-data-dir=\"" + profile + "\" --no-first-run --no-default-browser-check --disable-extensions --disable-component-update --disable-background-networking --disable-sync --disable-domain-reliability --no-pings --renderer-process-limit=2 --disable-background-mode"
                + " --disable-features=Translate,msEdgeSidebarV2,msUndersideButton,msShoppingExp,msEdgeCollections,EdgeDiscover,msWebAssist,OptimizationHints,MediaRouter,AutofillServerCommunication,msEdgeStartupBoost --window-size=1400,880") { UseShellExecute = false };
            if (w == IntPtr.Zero)
            {
                // If Edge stayed alive as a windowless background process holding our profile lock, clear it first so the window actually opens.
                KillOrphanedViewer(profile);
                viewerSeen = true;
                Process.Start(psi);
                return;
            }
            // A window left over from a run on another port or showing an error page: close it cleanly before opening a fresh one.
            ThreadPool.QueueUserWorkItem(_ =>
            {
                try
                {
                    PostMessage(w, 0x0010 /* WM_CLOSE */, IntPtr.Zero, IntPtr.Zero);
                    for (int i = 0; i < 40 && FindViewer() != IntPtr.Zero; i++) Thread.Sleep(50);
                    KillOrphanedViewer(profile);
                    Thread.Sleep(200);
                    viewerSeen = true;
                    Process.Start(psi);
                }
                catch (Exception e) { Log.Info("reopen viewer: " + e.Message); }
            });
        }
        // ---------- ids & files ----------
        string Id(string path)
        {
            string rootFull = Path.GetFullPath(Root).TrimEnd('\\', '/') + Path.DirectorySeparatorChar;
            string full = Path.GetFullPath(path);
            string rel = full.StartsWith(rootFull, StringComparison.OrdinalIgnoreCase) ? full.Substring(rootFull.Length) : path;
            return Convert.ToBase64String(Encoding.UTF8.GetBytes(rel)).TrimEnd('=').Replace('+', '-').Replace('/', '_');
        }

        string FromId(string id) { return ResolveSafePath(Root, id); }

        internal static string ResolveSafePath(string root, string id)
        {
            if (string.IsNullOrEmpty(root) || string.IsNullOrEmpty(id)) return null;
            try
            {
                string b = id.Replace('-', '+').Replace('_', '/');
                b += new string('=', (4 - b.Length % 4) % 4);
                string rootFull = Path.GetFullPath(root).TrimEnd('\\', '/') + Path.DirectorySeparatorChar;
                string full = Path.GetFullPath(Path.Combine(rootFull, Encoding.UTF8.GetString(Convert.FromBase64String(b))));
                return full.StartsWith(rootFull, StringComparison.OrdinalIgnoreCase) ? full : null; // never outside the recordings folder
            }
            catch { return null; }
        }

        IEnumerable<FileInfo> Videos()
        {
            foreach (var sub in new[] { "Sessions", "Clips" })
            {
                var d = new DirectoryInfo(Path.Combine(Root, sub));
                if (!d.Exists) continue;
                foreach (var f in d.GetFiles("*.mp4")) if (!f.Name.EndsWith(".tmp.mp4")) yield return f;
            }
        }

        static string ReviewDir(string video) { return Path.Combine(Path.GetDirectoryName(video), Path.GetFileNameWithoutExtension(video) + "_review"); }
        static string DrawFile(string video) { return Path.Combine(Path.GetDirectoryName(video), Path.GetFileNameWithoutExtension(video) + ".draw.json"); }
        static string BattlesFile(string video) { return Path.Combine(Path.GetDirectoryName(video), Path.GetFileNameWithoutExtension(video) + ".battles.json"); }

        object storageInfo; DateTime storageAt;
        object StorageInfo()
        {
            lock (storageLock)
            {
                if (storageInfo == null || (DateTime.UtcNow - storageAt).TotalSeconds > 30)
                {
                    storageAt = DateTime.UtcNow;
                    storageInfo = new Dictionary<string, object> { { "used", Storage.Used(cfg) }, { "limit", Storage.LimitBytes(cfg) } };
                }
                return storageInfo;
            }
        }

        static string Sidecar(string video) { return Path.Combine(Path.GetDirectoryName(video), Path.GetFileNameWithoutExtension(video) + ".session.json"); }

        /// Pre-populates metadata and kicks off thumbnail generation the instant a clip or session finishes saving,
        /// so /api/list returns immediately with zero ffprobe delay.
        public void PrewarmMeta(string file, double duration, List<KeyValuePair<double, string>> marks, string[] trackNames)
        {
            if (string.IsNullOrEmpty(file) || !File.Exists(file)) return;
            try
            {
                var fi = new FileInfo(file);
                string stamp = fi.Length + "|" + fi.LastWriteTimeUtc.Ticks;
                var chapters = new List<object>();
                if (marks != null)
                    foreach (var mk in marks) chapters.Add(new Dictionary<string, object> { { "t", mk.Key }, { "title", mk.Value } });
                string[] tn = trackNames != null && trackNames.Length > 0 ? trackNames : AudioEngine.TrackNames;
                var m = new Dictionary<string, object> { { "stamp", stamp }, { "dur", Math.Max(0, duration) }, { "chapters", chapters }, { "audio", tn.Length }, { "trackNames", tn } };
                lock (meta) { meta[fi.FullName] = m; SaveMetaLocked(); }
                Interlocked.Increment(ref listEpoch);
                lock (storageLock) storageInfo = null;
                ThreadPool.QueueUserWorkItem(_ => { try { Thumb(fi.FullName); } catch { } });
            }
            catch { }
        }

        Dictionary<string, object> Meta(FileInfo f) { bool d; return Meta(f, true, out d); }

        Dictionary<string, object> Meta(FileInfo f, bool save, out bool updated)
        {
            updated = false;
            Dictionary<string, object> m;
            string stamp = f.Length + "|" + f.LastWriteTimeUtc.Ticks;
            lock (meta) if (meta.TryGetValue(f.FullName, out m) && (string)m["stamp"] == stamp && m.ContainsKey("trackNames")) return m;
            string o = ""; int rc = -1;
            if (Ff.Ffprobe == null) Ff.Locate(cfg);
            if (Ff.Ffprobe != null)
                rc = Ff.Run(Ff.Ffprobe, "-v error -show_entries format=duration:stream=codec_type:stream_tags=title,handler_name -show_chapters -of json \"" + f.FullName + "\"", out o, 20000, false);
            object j = null;
            if (rc == 0) try { j = Json.Parse(o); } catch { }
            var chapters = new List<object>();
            var ch = Json.Get(j, "chapters") as System.Collections.IEnumerable;
            if (ch != null) foreach (var c in ch) chapters.Add(new Dictionary<string, object> { { "t", Json.Num(c, "start_time") }, { "title", Json.Str(c, "tags", "title") } });
            int audio = 0;
            var trackNames = new List<string>();
            var st = Json.Get(j, "streams") as System.Collections.IEnumerable;
            if (st != null) foreach (var x in st) if (Json.Str(x, "codec_type") == "audio")
                    {
                        string title = Json.Str(x, "tags", "title");
                        if (title.Length == 0)
                        {
                            string hn = Json.Str(x, "tags", "handler_name");
                            if (hn.Length > 0 && !string.Equals(hn, "SoundHandler", StringComparison.OrdinalIgnoreCase)) title = hn;
                        }
                        trackNames.Add(title.Length > 0 ? title : (audio < AudioEngine.TrackNames.Length ? AudioEngine.TrackNames[audio] : "Track " + (audio + 1)));
                        audio++;
                    }
            m = new Dictionary<string, object> { { "stamp", stamp }, { "dur", Json.Num(j, "format", "duration") }, { "chapters", chapters }, { "audio", audio }, { "trackNames", trackNames.ToArray() } };
            // Only cache successful ffprobe results so transient failures can recover on the next load.
            if (j != null)
            {
                lock (meta) { meta[f.FullName] = m; updated = true; if (save) SaveMetaLocked(); }
            }
            return m;
        }

        void SaveMetaLocked()
        {
            try
            {
                string tmp = MetaPath + ".tmp";
                File.WriteAllText(tmp, ToJson(meta));
                if (File.Exists(MetaPath)) { try { File.Replace(tmp, MetaPath, null); } catch { File.Copy(tmp, MetaPath, true); try { File.Delete(tmp); } catch { } } }
                else File.Move(tmp, MetaPath);
            }
            catch { }
        }

        void LoadNotes()
        {
            try
            {
                if (!File.Exists(NotesPath)) return;
                var saved = Json.Parse(File.ReadAllText(NotesPath)) as Dictionary<string, object>;
                if (saved == null) return;
                lock (notes)
                    foreach (var kv in saved)
                    {
                        var d = kv.Value as Dictionary<string, object>;
                        if (d == null) continue;
                        string t = CleanNote(Json.Str(d, "title"), 80), n = CleanNote(Json.Str(d, "note"), 240);
                        if (t.Length > 0 || n.Length > 0) notes[kv.Key] = new Dictionary<string, string> { { "title", t }, { "note", n } };
                    }
            }
            catch { }
        }

        internal static string CleanNote(string s, int maxLen)
        {
            if (string.IsNullOrEmpty(s)) return "";
            s = s.Replace("\r", " ").Replace("\n", " ").Trim();
            return s.Length > maxLen ? s.Substring(0, maxLen).Trim() : s;
        }

        void GetUserNote(string file, out string title, out string note)
        {
            title = ""; note = "";
            if (string.IsNullOrEmpty(file)) return;
            lock (notes)
            {
                Dictionary<string, string> d;
                if (notes.TryGetValue(Path.GetFileName(file), out d))
                {
                    d.TryGetValue("title", out title);
                    d.TryGetValue("note", out note);
                    title = title ?? ""; note = note ?? "";
                }
            }
        }

        void SetUserNote(string file, string title, string note)
        {
            if (string.IsNullOrEmpty(file)) return;
            string key = Path.GetFileName(file);
            title = CleanNote(title, 80);
            note = CleanNote(note, 240);
            lock (notes)
            {
                if (title.Length == 0 && note.Length == 0) notes.Remove(key);
                else notes[key] = new Dictionary<string, string> { { "title", title }, { "note", note } };
                try { File.WriteAllText(NotesPath, ToJson(notes), new UTF8Encoding(false)); } catch { }
            }
        }

        static string ReviewSearchText(object rv)
        {
            if (rv == null) return "";
            var fights = Json.Get(rv, "fights") as System.Collections.IEnumerable;
            if (fights == null) return "";
            var parts = new List<string>();
            foreach (var f in fights)
            {
                string who = Json.Str(f, "who"), w1 = Json.Str(f, "me", "weapon"), w2 = Json.Str(f, "them", "weapon");
                if (who.Length > 0) parts.Add(who);
                if (w1.Length > 0) parts.Add(w1);
                if (w2.Length > 0) parts.Add(w2);
            }
            return string.Join(" ", parts.Distinct(StringComparer.OrdinalIgnoreCase).Take(20).ToArray());
        }

        static object TryReadJson(string path)
        {
            if (!File.Exists(path)) return null;
            try { return Json.Parse(File.ReadAllText(path)); } catch { return null; }
        }

        object Review(string video)
        {
            string p = Path.Combine(ReviewDir(video), "review.json");
            if (!File.Exists(p)) return null;
            try { return Json.Parse(File.ReadAllText(p)); } catch { return null; }
        }

        /// Cheap change detector for the page's poll: count + newest write time of videos and reviews.
        string Version()
        {
            long v = 0; int n = 0;
            foreach (var f in Videos()) { n++; v ^= f.LastWriteTimeUtc.Ticks + f.Length; var r = new FileInfo(Path.Combine(ReviewDir(f.FullName), "review.json")); if (r.Exists) v ^= r.LastWriteTimeUtc.Ticks; }
            foreach (var b in Directory.Exists(Path.Combine(Root, "Sessions")) ? Directory.GetFiles(Path.Combine(Root, "Sessions"), "*.battles.json") : new string[0]) v ^= File.GetLastWriteTimeUtc(b).Ticks;
            return Volatile.Read(ref listEpoch) + "." + n + "." + v.ToString("x");
        }

        // ---------- HTTP (HTTP/1.1 Keep-Alive + TCP_NODELAY) ----------
        void Handle(TcpClient c)
        {
            try
            {
                c.NoDelay = true; // disable Nagle's algorithm on loopback: eliminates 40-200 ms stalls on small API/seek responses
                using (c)
                using (var ns = c.GetStream())
                {
                    byte[] leftover = new byte[0];
                    for (int reqNum = 0; reqNum < 200; reqNum++)
                    {
                        ns.ReadTimeout = reqNum == 0 ? 15000 : 10000;
                        ns.WriteTimeout = 30000;
                        string head = ReadHead(ns, ref leftover);
                        if (head == null) return;
                        var lines = head.Split(new[] { "\r\n" }, StringSplitOptions.None);
                        var req = lines[0].Split(' ');
                        if (req.Length < 2) return;
                        var hdr = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                        foreach (var l in lines.Skip(1)) { int i = l.IndexOf(':'); if (i > 0) hdr[l.Substring(0, i).Trim()] = l.Substring(i + 1).Trim(); }
                        string method = req[0], target = req[1], path = target, query = "";
                        int qi = target.IndexOf('?'); if (qi >= 0) { path = target.Substring(0, qi); query = target.Substring(qi + 1); }
                        var q = new Dictionary<string, string>();
                        foreach (var kv in query.Split('&')) { int i = kv.IndexOf('='); if (i > 0) q[kv.Substring(0, i)] = Uri.UnescapeDataString(kv.Substring(i + 1).Replace('+', ' ')); }

                        string host; hdr.TryGetValue("Host", out host);
                        string tk; if (!q.TryGetValue("t", out tk)) hdr.TryGetValue("X-Token", out tk);
                        // loopback only, exact Host (blocks DNS rebinding), and a per-run secret (blocks other web pages)
                        if (host != "127.0.0.1:" + port || tk != token) { Send(ns, 403, "text/plain", Encoding.UTF8.GetBytes("forbidden"), null, method, false); return; }
                        string connHdr; hdr.TryGetValue("Connection", out connHdr);
                        bool keepAlive = !string.Equals(connHdr, "close", StringComparison.OrdinalIgnoreCase);
                        byte[] body = new byte[0];
                        string cl;
                        if (method == "POST" && hdr.TryGetValue("Content-Length", out cl))
                        {
                            int len;
                            if (!int.TryParse(cl, out len) || len < 0 || len > (32 << 20)) { Send(ns, 403, "text/plain", Encoding.UTF8.GetBytes("invalid length"), null, method, false); return; }
                            body = new byte[len];
                            int got = Math.Min(len, leftover.Length);
                            if (got > 0)
                            {
                                Buffer.BlockCopy(leftover, 0, body, 0, got);
                                int rem = leftover.Length - got;
                                if (rem > 0) { var nl = new byte[rem]; Buffer.BlockCopy(leftover, got, nl, 0, rem); leftover = nl; }
                                else leftover = new byte[0];
                            }
                            while (got < len) { int n = ns.Read(body, got, len - got); if (n <= 0) return; got += n; }
                        }
                        try
                        {
                            if (!Route(ns, method, path, q, hdr, body, keepAlive)) return;
                        }
                        catch (IOException) { return; }
                        catch (Exception ex)
                        {
                            Log.Info("library route " + path + ": " + ex.Message);
                            try { Send(ns, 500, "text/plain", Encoding.UTF8.GetBytes(ex.Message), null, method, false); } catch { }
                            return;
                        }
                        if (!keepAlive) return;
                    }
                }
            }
            catch (IOException) { }
            catch (Exception e) { Log.Info("library http: " + e.Message); }
        }

        static string ReadHead(Stream s, ref byte[] leftover)
        {
            var buf = new byte[4096];
            var all = new MemoryStream(1024);
            if (leftover != null && leftover.Length > 0)
            {
                all.Write(leftover, 0, leftover.Length);
                leftover = new byte[0];
            }
            while (all.Length < 16384)
            {
                byte[] raw = all.GetBuffer();
                int total = (int)all.Length;
                for (int i = 0; i + 3 < total; i++)
                {
                    if (raw[i] == 13 && raw[i + 1] == 10 && raw[i + 2] == 13 && raw[i + 3] == 10)
                    {
                        int bodyOff = i + 4, rem = total - bodyOff;
                        if (rem > 0) { leftover = new byte[rem]; Buffer.BlockCopy(raw, bodyOff, leftover, 0, rem); }
                        return Encoding.ASCII.GetString(raw, 0, i);
                    }
                }
                int n = s.Read(buf, 0, Math.Min(buf.Length, 16384 - total));
                if (n <= 0) return null;
                all.Write(buf, 0, n);
            }
            return null;
        }

        static void Send(Stream s, int code, string type, byte[] body, string extra, string method, bool keepAlive)
        {
            string reason = code == 200 ? "OK" : code == 206 ? "Partial Content" : code == 400 ? "Bad Request" : code == 404 ? "Not Found" : code == 416 ? "Range Not Satisfiable" : code == 500 ? "Internal Server Error" : "Forbidden";
            string conn = keepAlive ? "Connection: keep-alive\r\nKeep-Alive: timeout=10, max=200\r\n" : "Connection: close\r\n";
            string h = "HTTP/1.1 " + code + " " + reason + "\r\nContent-Type: " + type + "\r\nContent-Length: " + body.Length
                + "\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n" + conn + (extra ?? "") + "\r\n";
            var hb = Encoding.ASCII.GetBytes(h);
            s.Write(hb, 0, hb.Length);
            if (method != "HEAD") s.Write(body, 0, body.Length);
        }

        void SendJson(Stream s, object o, bool keepAlive) { Send(s, 200, "application/json; charset=utf-8", Encoding.UTF8.GetBytes(ToJson(o)), null, "GET", keepAlive); }

        bool SendFile(Stream s, string path, string type, Dictionary<string, string> hdr, string method, bool keepAlive) { return SendFile(s, path, type, hdr, method, "private, max-age=3600", keepAlive); }

        bool SendFile(Stream s, string path, string type, Dictionary<string, string> hdr, string method, string cacheControl, bool keepAlive)
        {
            if (path == null || !File.Exists(path)) { Send(s, 404, "text/plain", new byte[0], null, method, keepAlive); return keepAlive; }
            using (var f = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, 1 << 18, FileOptions.SequentialScan))
            {
                long len = f.Length, start = 0, end = len - 1;
                string range; bool partial = hdr.TryGetValue("Range", out range) && range.StartsWith("bytes=");
                if (partial)
                {
                    var r = range.Substring(6).Split(',')[0].Split('-');
                    long v0, v1;
                    if (r[0].Length > 0 && long.TryParse(r[0], out v0) && v0 >= 0)
                    {
                        start = v0;
                        if (r.Length > 1 && r[1].Length > 0 && long.TryParse(r[1], out v1) && v1 >= start) end = Math.Min(v1, len - 1);
                    }
                    else if (r.Length > 1 && r[1].Length > 0 && long.TryParse(r[1], out v1) && v1 > 0) start = Math.Max(0, len - v1);
                    else partial = false;
                    if (partial && start >= len) { Send(s, 416, "text/plain", new byte[0], "Content-Range: bytes */" + len + "\r\n", method, keepAlive); return keepAlive; }
                }
                long count = end - start + 1;
                string conn = keepAlive ? "Connection: keep-alive\r\nKeep-Alive: timeout=10, max=200\r\n" : "Connection: close\r\n";
                string h = "HTTP/1.1 " + (partial ? "206 Partial Content" : "200 OK") + "\r\nContent-Type: " + type + "\r\nContent-Length: " + count
                    + "\r\nAccept-Ranges: bytes\r\nCache-Control: " + cacheControl + "\r\n" + conn
                    + (partial ? "Content-Range: bytes " + start + "-" + end + "/" + len + "\r\n" : "") + "\r\n";
                var hb = Encoding.ASCII.GetBytes(h);
                s.Write(hb, 0, hb.Length);
                if (method == "HEAD") return keepAlive;
                f.Position = start;
                var buf = new byte[1 << 18];
                while (count > 0)
                {
                    int n = f.Read(buf, 0, (int)Math.Min(buf.Length, count));
                    if (n <= 0) return false; // file truncated mid-stream: close connection cleanly
                    s.Write(buf, 0, n);
                    count -= n;
                }
                return keepAlive;
            }
        }

        static byte[] favicon;
        static byte[] Favicon()
        {
            if (favicon != null) return favicon;
            using (var bmp = TrayApp.DrawMark(64, TrayApp.Gold, TrayApp.Gold, false, true))
            using (var ms = new MemoryStream()) { bmp.Save(ms, System.Drawing.Imaging.ImageFormat.Png); favicon = ms.ToArray(); }
            return favicon;
        }

        void ReviewSummary(FileInfo video, Dictionary<string, object> m, out object kills, out object deaths, out string tags, ref bool metaDirty)
        {
            kills = null; deaths = null; tags = "";
            string p = Path.Combine(ReviewDir(video.FullName), "review.json");
            if (!File.Exists(p)) return;
            long stamp = File.GetLastWriteTimeUtc(p).Ticks;
            lock (meta)
            {
                object rs;
                if (m.TryGetValue("revStamp", out rs) && Convert.ToInt64(rs) == stamp)
                {
                    m.TryGetValue("revKills", out kills);
                    m.TryGetValue("revDeaths", out deaths);
                    object rt; tags = m.TryGetValue("revTags", out rt) && rt != null ? rt.ToString() : "";
                    return;
                }
            }
            var rv = Review(video.FullName);
            if (rv == null) return;
            kills = Json.Get(rv, "kills");
            deaths = Json.Get(rv, "deaths");
            tags = ReviewSearchText(rv);
            lock (meta)
            {
                // Replace with a shallow copy so concurrent readers never hit Dictionary.Resize() on the cached instance.
                var copy = new Dictionary<string, object>(m);
                copy["revStamp"] = stamp; copy["revKills"] = kills; copy["revDeaths"] = deaths; copy["revTags"] = tags;
                meta[video.FullName] = copy;
                metaDirty = true;
            }
        }

        bool Route(Stream s, string method, string path, Dictionary<string, string> q, Dictionary<string, string> hdr, byte[] body, bool ka)
        {
            string id; q.TryGetValue("id", out id);
            string file = id != null ? FromId(id) : null;
            switch (path)
            {
                case "/":
                    Updater.CheckSoon(cfg, false);
                    Send(s, 200, "text/html; charset=utf-8", Page(), "Content-Security-Policy: default-src 'self'; img-src 'self' https://render.albiononline.com data:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; connect-src 'self'\r\n", method, ka);
                    return ka;
                case "/favicon.png":
                    Send(s, 200, "image/png", Favicon(), null, method, ka);
                    return ka;
                case "/api/state":
                    lastPing = DateTime.UtcNow;
                    viewerSeen = true;
                    string sel = Interlocked.Exchange(ref pendingSelect, null);
                    SendJson(s, new Dictionary<string, object>
                    {
                        { "v", Version() }, { "select", sel }, { "status", status() }, { "saving", PendingSaves() }, { "player", cfg.PlayerName },
                        { "accent", "#" + (Theme.Accent.ToArgb() & 0xFFFFFF).ToString("x6") },
                        { "hotkeys", new Dictionary<string, object> { { "clip", cfg.HotkeySaveClip }, { "session", cfg.HotkeyToggleSession }, { "marker", cfg.HotkeyMarker } } },
                        { "features", new Dictionary<string, object> { { "review", cfg.FeatReview }, { "draw", cfg.FeatDraw }, { "stats", cfg.FeatStats }, { "battles", cfg.FeatBattles }, { "comms", cfg.FeatComms }, { "silver", cfg.FeatSilver } } },
                        { "storage", StorageInfo() }, { "app", Program.Version },
                        { "update", Updater.Latest == null ? null : new Dictionary<string, object> { { "version", Updater.Latest }, { "status", Updater.Status }, { "notes", Updater.Notes } } }
                    }, ka);
                    return ka;
                case "/api/list":
                    var vids = Videos().OrderByDescending(v => Recorded(v)).ToList();
                    // Pre-probe any uncached videos concurrently (up to 4) so large folders never stall sequentially.
                    var uncached = new List<FileInfo>();
                    lock (meta)
                    {
                        foreach (var vf in vids)
                        {
                            Dictionary<string, object> cm;
                            string st = vf.Length + "|" + vf.LastWriteTimeUtc.Ticks;
                            if (!meta.TryGetValue(vf.FullName, out cm) || (string)cm["stamp"] != st || !cm.ContainsKey("trackNames"))
                                uncached.Add(vf);
                        }
                    }
                    if (uncached.Count > 1)
                        System.Threading.Tasks.Parallel.ForEach(uncached, new System.Threading.Tasks.ParallelOptions { MaxDegreeOfParallelism = 4 }, vf => { bool u; Meta(vf, false, out u); });

                    var list = new List<object>();
                    bool metaDirty = uncached.Count > 0;
                    var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                    foreach (var f in vids)
                    {
                        seen.Add(f.FullName);
                        bool updated;
                        var m = Meta(f, false, out updated);
                        if (updated) metaDirty = true;
                        object kills, deaths; string tags;
                        ReviewSummary(f, m, out kills, out deaths, out tags, ref metaDirty);
                        bool session = f.Directory.Name == "Sessions";
                        string uTitle, uNote;
                        GetUserNote(f.FullName, out uTitle, out uNote);
                        DateTime recUtc = RecordedUtc(f);
                        list.Add(new Dictionary<string, object>
                        {
                            { "id", Id(f.FullName) }, { "kind", session ? "session" : "clip" }, { "name", Path.GetFileNameWithoutExtension(f.Name) },
                            { "title", uTitle }, { "note", uNote }, { "tags", tags },
                            { "when", Recorded(f).ToString("s") }, { "startUtc", recUtc.ToString("o") }, { "dur", m["dur"] }, { "size", f.Length }, { "mt", f.LastWriteTimeUtc.Ticks },
                            { "kills", kills }, { "deaths", deaths },
                            { "job", session ? ReviewJobs.Status(Sidecar(f.FullName)) : null }, { "star", Storage.IsStarred(f.FullName) }
                        });
                    }
                    lock (meta)
                    {
                        var stale = meta.Keys.Where(k => !seen.Contains(k)).ToList();
                        if (stale.Count > 0) { foreach (var k in stale) meta.Remove(k); metaDirty = true; }
                        if (metaDirty) SaveMetaLocked();
                    }
                    SendJson(s, list, ka);
                    return ka;
                case "/api/item":
                    if (file == null || !File.Exists(file)) { Send(s, 404, "text/plain", new byte[0], null, method, ka); return ka; }
                    var fi = new FileInfo(file);
                    var mi = Meta(fi);
                    var rd = ReviewDir(file);
                    object rawNames;
                    string[] tracksArr = mi.TryGetValue("trackNames", out rawNames) && rawNames is System.Collections.IEnumerable
                        ? ((System.Collections.IEnumerable)rawNames).Cast<object>().Select(x => Convert.ToString(x)).ToArray()
                        : AudioEngine.TrackNames.Take(Convert.ToInt32(mi["audio"])).ToArray();
                    string itemTitle, itemNote;
                    GetUserNote(file, out itemTitle, out itemNote);
                    // Silently pre-extract isolated .m4a tracks in a single pass on open so clicking Albion/Discord/Mic/Mixer is 0 ms.
                    if (tracksArr.Length > 1)
                    {
                        string preFile = file;
                        ThreadPool.QueueUserWorkItem(_ => { try { AudioTrack(preFile, 1); } catch { } });
                    }
                    var sideJson = TryReadJson(Sidecar(file));
                    SendJson(s, new Dictionary<string, object>
                    {
                        { "id", id }, { "title", itemTitle }, { "note", itemNote },
                        { "startUtc", RecordedUtc(fi, sideJson).ToString("o") },
                        { "chapters", mi["chapters"] }, { "tracks", tracksArr },
                        { "review", Review(file) }, { "reviewBase", Directory.Exists(rd) ? Id(rd) : null },
                        { "canReview", File.Exists(Sidecar(file)) }, { "job", ReviewJobs.Status(Sidecar(file)) },
                        { "drawings", TryReadJson(DrawFile(file)) },
                        { "talk", cfg.FeatComms ? Json.Get(sideJson, "talk") : null },
                        { "battles", cfg.FeatBattles ? TryReadJson(BattlesFile(file)) : null },
                        { "star", Storage.IsStarred(file) }
                    }, ka);
                    return ka;
                case "/media":
                    string a; int ai;
                    if (q.TryGetValue("a", out a) && int.TryParse(a, out ai) && ai > 0) return SendFile(s, TrackCopy(file, ai), "video/mp4", hdr, method, ka);
                    return SendFile(s, file, file != null && file.EndsWith(".jpg") ? "image/jpeg" : "video/mp4", hdr, method, ka);
                case "/audio":
                    string aa; int aai;
                    if (q.TryGetValue("a", out aa) && int.TryParse(aa, out aai) && aai >= 0) return SendFile(s, AudioTrack(file, aai), "audio/mp4", hdr, method, ka);
                    Send(s, 404, "text/plain", new byte[0], null, method, ka);
                    return ka;
                case "/asset": // a file inside a review folder, e.g. thumbnails and fight clips
                    string name; q.TryGetValue("f", out name);
                    string dir = id != null ? FromId(id) : null;
                    string asset = dir != null && name != null && name.IndexOfAny(new[] { '/', '\\' }) < 0 ? Path.Combine(dir, name) : null;
                    return SendFile(s, asset, name != null && name.EndsWith(".jpg") ? "image/jpeg" : "video/mp4", hdr, method, "no-cache", ka);
                case "/api/sharejob":
                    string jid; q.TryGetValue("job", out jid);
                    var job = jid != null ? Share.Get(jid) : null;
                    if (job == null) { Send(s, 404, "text/plain", new byte[0], null, method, ka); return ka; }
                    SendJson(s, new Dictionary<string, object>
                    {
                        { "state", job.State }, { "progress", job.Progress }, { "error", job.Error }, { "res", job.Res },
                        { "bytes", job.Bytes }, { "out", job.Output != null ? Id(job.Output) : null }, { "name", job.Output != null ? Path.GetFileName(job.Output) : null }
                    }, ka);
                    return ka;
                case "/api/update":
                    if (method != "POST") { SendJson(s, "ok", ka); return ka; }
                    if (Updater.Latest == null) { SendJson(s, "You already have the latest version.", ka); return ka; }
                    if (Recording()) { SendJson(s, "Stop recording first (" + cfg.HotkeyToggleSession + "), then update.", ka); return ka; }
                    Updater.Install(cfg, Quit);
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/checkupdate":
                    if (method != "POST") { SendJson(s, new Dictionary<string, object> { { "result", "latest" } }, ka); return ka; }
                    string chk = Updater.CheckNow(cfg);
                    SendJson(s, new Dictionary<string, object>
                    {
                        { "result", chk },
                        { "app", Program.Version },
                        { "update", Updater.Latest == null ? null : new Dictionary<string, object> { { "version", Updater.Latest }, { "status", Updater.Status }, { "notes", Updater.Notes } } }
                    }, ka);
                    return ka;
                case "/api/settings":
                    if (method == "POST") onUi(OpenSettings);
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/stats":
                    SendJson(s, cfg.FeatStats ? Stats.Summary() : null, ka);
                    return ka;
                case "/api/copytext":
                    if (method != "POST") { Send(s, 405, "text/plain", new byte[0], null, method, ka); return ka; }
                    string ctxt = Encoding.UTF8.GetString(body ?? new byte[0]);
                    onUi(() =>
                    {
                        try
                        {
                            if (!string.IsNullOrEmpty(ctxt))
                                System.Windows.Forms.Clipboard.SetDataObject(ctxt, true, 5, 100);
                        }
                        catch { }
                    });
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/peaks":
                    if (file == null || !File.Exists(file)) { Send(s, 404, "text/plain", new byte[0], null, method, ka); return ka; }
                    SendJson(s, Peaks(file), ka);
                    return ka;
                case "/thumb":
                    return SendFile(s, Thumb(file), "image/jpeg", hdr, method, "no-cache", ka);
            }
            if (method != "POST" || file == null) { Send(s, 404, "text/plain", new byte[0], null, method, ka); return ka; }
            switch (path)
            {
                case "/api/star":
                    string on; q.TryGetValue("on", out on);
                    Storage.SetStar(file, on == "1");
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/analyze":
                    if (!cfg.FeatReview) { SendJson(s, null, ka); return ka; }
                    ReviewJobs.Start(cfg, Sidecar(file));
                    SendJson(s, "started", ka);
                    return ka;
                case "/api/reveal":
                    Process.Start("explorer.exe", "/select,\"" + file + "\"");
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/youtube":
                    if (!File.Exists(file)) { Send(s, 404, "text/plain", new byte[0], null, method, ka); return ka; }
                    // Open YouTube Studio directly on the upload drop dialog and highlight the ready .mp4 in Explorer for 1-drag upload.
                    try { Process.Start(new ProcessStartInfo("https://studio.youtube.com/channel/UC/videos/upload?d=ud") { UseShellExecute = true }); }
                    catch (Exception ye) { Log.Info("youtube open: " + ye.Message); }
                    try { Process.Start("explorer.exe", "/select,\"" + file + "\""); }
                    catch (Exception ee) { Log.Info("youtube reveal: " + ee.Message); }
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/report":
                    var html = Path.Combine(ReviewDir(file), "review.html");
                    if (File.Exists(html)) Process.Start(html);
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/draw": // callouts drawn on the video, kept next to it
                    if (!File.Exists(file)) { Send(s, 404, "text/plain", new byte[0], null, method, ka); return ka; }
                    string dj = Encoding.UTF8.GetString(body);
                    System.Collections.ICollection parsed = null;
                    try { parsed = Json.Parse(dj) as System.Collections.ICollection; } catch { }
                    if (parsed == null) { Send(s, 400, "text/plain", new byte[0], null, method, ka); return ka; }
                    if (parsed.Count == 0) { if (File.Exists(DrawFile(file))) File.Delete(DrawFile(file)); }
                    else File.WriteAllText(DrawFile(file), dj, new UTF8Encoding(false));
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/share":
                    ShareJob sj;
                    try { sj = Share.Start(cfg, file, Encoding.UTF8.GetString(body), Path.Combine(Root, "Shared"), CopyFile); }
                    catch { Send(s, 400, "text/plain", new byte[0], null, method, ka); return ka; }
                    SendJson(s, sj == null ? null : sj.Id, ka);
                    return ka;
                case "/api/copyfile":
                    CopyFile(file);
                    SendJson(s, "ok", ka);
                    return ka;
                case "/api/snapshot": // PNG of a frame + drawing, for Discord
                    string at; q.TryGetValue("at", out at);
                    string cdir = Path.Combine(Root, "Callouts");
                    Directory.CreateDirectory(cdir);
                    string png = Path.Combine(cdir, Path.GetFileNameWithoutExtension(file) + "_" + new string((at ?? "0").Where(char.IsDigit).ToArray()) + ".png");
                    File.WriteAllBytes(png, body);
                    SendJson(s, Id(png), ka);
                    return ka;
                case "/api/meta":
                    Dictionary<string, object> mp = null;
                    try { mp = Json.Parse(Encoding.UTF8.GetString(body)) as Dictionary<string, object>; } catch { }
                    if (mp == null) { Send(s, 400, "text/plain", new byte[0], null, method, ka); return ka; }
                    SetUserNote(file, Json.Str(mp, "title"), Json.Str(mp, "note"));
                    string nt, nn;
                    GetUserNote(file, out nt, out nn);
                    SendJson(s, new Dictionary<string, object> { { "title", nt }, { "note", nn } }, ka);
                    return ka;
                case "/api/delete": // to the Recycle Bin, never permanently
                    Exception delErr = null;
                    for (int attempt = 0; attempt < 5; attempt++)
                    {
                        try { Storage.Recycle(file); delErr = null; break; }
                        catch (Exception ex) { delErr = ex; Thread.Sleep(150); }
                    }
                    if (delErr != null) throw delErr;
                    SetUserNote(file, "", "");
                    lock (meta) { if (meta.Remove(file)) SaveMetaLocked(); }
                    lock (storageLock) storageInfo = null;
                    Interlocked.Increment(ref listEpoch);
                    SendJson(s, "ok", ka);
                    return ka;
            }
            Send(s, 404, "text/plain", new byte[0], null, method, ka);
            return ka;
        }

        static readonly System.Text.RegularExpressions.Regex RecordedRx = new System.Text.RegularExpressions.Regex(@"(\d{4}-\d\d-\d\d_\d\d-\d\d-\d\d)", System.Text.RegularExpressions.RegexOptions.Compiled);
        static DateTime Recorded(FileInfo f)
        {
            var m = RecordedRx.Match(f.Name);
            DateTime d;
            return m.Success && DateTime.TryParseExact(m.Groups[1].Value, "yyyy-MM-dd_HH-mm-ss", CultureInfo.InvariantCulture, DateTimeStyles.AssumeLocal, out d) ? d : f.LastWriteTime;
        }

        DateTime RecordedUtc(FileInfo f, object sideJson = null)
        {
            try
            {
                object sj = sideJson ?? TryReadJson(Sidecar(f.FullName));
                string su = Json.Str(sj, "startUtc");
                DateTime parsed;
                if (!string.IsNullOrEmpty(su) && DateTime.TryParse(su, null, DateTimeStyles.RoundtripKind, out parsed))
                    return parsed.ToUniversalTime();
            }
            catch { }
            return Recorded(f).ToUniversalTime();
        }

        /// Fast lazy caller-audio waveform & auto-engage spike detector (cached per recording).
        /// Decodes the Discord (or TeamSpeak / Mix) track at 400 Hz mono PCM (~150 ms for 30 min, 0% live recording CPU).
        object Peaks(string video)
        {
            try
            {
                if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) return null;
                var fi = new FileInfo(video);
                string key = CacheHash(video + fi.LastWriteTimeUtc.Ticks, 16);
                Directory.CreateDirectory(ThumbDir);
                string cache = Path.Combine(ThumbDir, key + ".peaks.json");
                if (File.Exists(cache)) { var cached = TryReadJson(cache); if (cached != null) return cached; }

                var m = Meta(fi);
                double dur = Convert.ToDouble(m["dur"], CultureInfo.InvariantCulture);
                if (dur < 2) return null;
                object rawNames;
                string[] names = m.TryGetValue("trackNames", out rawNames) && rawNames is System.Collections.IEnumerable
                    ? ((System.Collections.IEnumerable)rawNames).Cast<object>().Select(x => Convert.ToString(x)).ToArray()
                    : AudioEngine.TrackNames;
                int audioCount = Convert.ToInt32(m["audio"]);
                if (audioCount <= 0) return null;
                // Prefer isolated Discord or TeamSpeak track for shot-caller spikes; fall back to Mix (0).
                int trackIdx = 0; string trackLabel = names.Length > 0 ? names[0] : "Mix";
                for (int i = 1; i < Math.Min(audioCount, names.Length); i++)
                {
                    if (names[i].IndexOf("Discord", StringComparison.OrdinalIgnoreCase) >= 0) { trackIdx = i; trackLabel = names[i]; break; }
                    if (names[i].IndexOf("TeamSpeak", StringComparison.OrdinalIgnoreCase) >= 0 && trackIdx == 0) { trackIdx = i; trackLabel = names[i]; }
                }

                var psi = new ProcessStartInfo(Ff.Ffmpeg, "-hide_banner -loglevel error -vn -i \"" + video + "\" -map 0:a:" + trackIdx + " -ac 1 -ar 400 -f s16le pipe:1")
                { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
                byte[] pcm;
                using (var p = Process.Start(psi))
                {
                    Job.Assign(p);
                    // Drain stderr asynchronously so ffmpeg can never deadlock on a full stderr pipe buffer.
                    p.ErrorDataReceived += delegate { };
                    p.BeginErrorReadLine();
                    using (var wd = new System.Threading.Timer(_ => { try { if (!p.HasExited) p.Kill(); } catch { } }, null, 20000, Timeout.Infinite))
                    using (var ms = new MemoryStream(65536))
                    {
                        try { p.StandardOutput.BaseStream.CopyTo(ms); } catch { }
                        if (!p.WaitForExit(5000)) { try { p.Kill(); } catch { } }
                        pcm = ms.ToArray();
                    }
                }
                if (pcm.Length < 400) return null;
                int n = pcm.Length / 2;
                var samples = new short[n];
                Buffer.BlockCopy(pcm, 0, samples, 0, n * 2);
                var result = ComputePeaks(samples, dur, 160, trackLabel);
                try
                {
                    string tmp = cache + "." + Guid.NewGuid().ToString("N") + ".tmp";
                    File.WriteAllText(tmp, ToJson(result), new UTF8Encoding(false));
                    if (File.Exists(cache)) { try { File.Replace(tmp, cache, null); } catch { File.Delete(tmp); } }
                    else File.Move(tmp, cache);
                }
                catch { }
                return result;
            }
            catch (Exception e) { Log.Info("peaks: " + e.Message); return null; }
        }

        internal static Dictionary<string, object> ComputePeaks(short[] samples, double dur, int buckets, string source)
        {
            if (samples == null || samples.Length == 0 || dur <= 0 || buckets <= 0) return null;
            int nb = Math.Min(buckets, Math.Max(16, samples.Length / 4));
            var rms = new double[nb];
            double maxR = 1e-6;
            for (int b = 0; b < nb; b++)
            {
                int i0 = (int)((long)b * samples.Length / nb);
                int i1 = (int)((long)(b + 1) * samples.Length / nb);
                double sum = 0; int cnt = Math.Max(1, i1 - i0);
                for (int i = i0; i < i1; i++) { double v = samples[i] / 32768.0; sum += v * v; }
                rms[b] = Math.Sqrt(sum / cnt);
                if (rms[b] > maxR) maxR = rms[b];
            }
            var bars = new double[nb];
            var sorted = new double[nb];
            for (int b = 0; b < nb; b++) { bars[b] = Math.Round(rms[b] / maxR, 3); sorted[b] = bars[b]; }
            Array.Sort(sorted);
            double med = Math.Max(0.08, sorted[nb / 2]);
            double thresh = Math.Max(0.68, Math.Min(0.92, med * 1.65));

            // Detect top distinct engage spikes (at least 12s apart, max 12 spikes).
            var spikes = new List<Dictionary<string, object>>();
            if (maxR > 0.015)
            {
                var cands = new List<KeyValuePair<int, double>>();
                for (int b = 1; b < nb - 1; b++)
                    if (bars[b] >= thresh && bars[b] >= bars[b - 1] && bars[b] >= bars[b + 1])
                        cands.Add(new KeyValuePair<int, double>(b, bars[b]));
                cands.Sort((a, b) => b.Value.CompareTo(a.Value));
                var picked = new List<double>();
                foreach (var c in cands)
                {
                    if (picked.Count >= 12) break;
                    double t = (c.Key + 0.5) * dur / nb;
                    if (picked.Any(x => Math.Abs(x - t) < 12.0)) continue;
                    picked.Add(t);
                    spikes.Add(new Dictionary<string, object> { { "t", Math.Round(t, 1) }, { "v", c.Value } });
                }
                spikes.Sort((a, b) => ((double)a["t"]).CompareTo((double)b["t"]));
            }
            return new Dictionary<string, object> { { "source", source }, { "bars", bars }, { "spikes", spikes } };
        }

        readonly object trackLock = new object();
        readonly Dictionary<string, object> trackKeyLocks = new Dictionary<string, object>(StringComparer.OrdinalIgnoreCase);

        object LockForTrack(string key)
        {
            lock (trackKeyLocks)
            {
                object lk;
                if (!trackKeyLocks.TryGetValue(key, out lk)) { lk = new object(); trackKeyLocks[key] = lk; }
                return lk;
            }
        }

        static string CacheHash(string s, int chars)
        {
            using (var sha = SHA256.Create())
                return BitConverter.ToString(sha.ComputeHash(Encoding.UTF8.GetBytes(s))).Replace("-", "").Substring(0, chars);
        }

        /// Audio-only stream copy (.m4a) for instant track switching without copying gigabytes of video.
        /// Extracts ALL audio tracks of the video in a single ffmpeg pass (1x disk read instead of 4x when opening Mixer),
        /// serialized per video so concurrent Mixer track requests share the single extraction.
        string AudioTrack(string video, int track)
        {
            if (video == null || !File.Exists(video)) return null;
            if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) return null;
            var fi = new FileInfo(video);
            string dir = Path.Combine(Program.DataDir, "tracks");
            string key = CacheHash(video + fi.LastWriteTimeUtc.Ticks, 16);
            string outp = Path.Combine(dir, key + "_a" + track + ".m4a");
            if (File.Exists(outp) && new FileInfo(outp).Length > 0)
            {
                try { File.SetLastWriteTimeUtc(outp, DateTime.UtcNow); } catch { }
                return outp;
            }
            lock (LockForTrack(key))
            {
                if (File.Exists(outp) && new FileInfo(outp).Length > 0)
                {
                    try { File.SetLastWriteTimeUtc(outp, DateTime.UtcNow); } catch { }
                    return outp;
                }
                Directory.CreateDirectory(dir);
                lock (trackLock)
                {
                    // Clean up old legacy video copies and keep the 20 newest lightweight .m4a tracks
                    foreach (var old in Directory.GetFiles(dir, "*.mp4")) try { File.Delete(old); } catch { }
                    var cached = new DirectoryInfo(dir).GetFiles("*.m4a").OrderByDescending(x => x.LastWriteTimeUtc).Skip(19).ToList();
                    foreach (var old in cached) try { old.Delete(); } catch { }
                }
                int count = 0;
                try { count = Convert.ToInt32(Meta(fi)["audio"]); } catch { }
                var targets = new List<int>();
                if (track >= 1 && count > 1)
                {
                    for (int i = 1; i < count; i++)
                    {
                        string p = Path.Combine(dir, key + "_a" + i + ".m4a");
                        if (!File.Exists(p) || new FileInfo(p).Length == 0) targets.Add(i);
                    }
                }
                if (!targets.Contains(track)) targets.Add(track);

                string tag = Guid.NewGuid().ToString("N").Substring(0, 6);
                var tmps = new Dictionary<int, string>();
                var sb = new StringBuilder("-hide_banner -loglevel error -y -i \"" + video + "\"");
                foreach (int idx in targets)
                {
                    string dst = Path.Combine(dir, key + "_a" + idx + ".m4a");
                    string tmp = dst + "." + tag + ".tmp.m4a";
                    tmps[idx] = tmp;
                    sb.Append(" -vn -map 0:a:" + idx + " -c:a copy -map_chapters -1 -movflags +faststart \"" + tmp + "\"");
                }
                string o;
                try
                {
                    int rc = Ff.Run(Ff.Ffmpeg, sb.ToString(), out o, 60000, false);
                    if (rc == 0)
                    {
                        foreach (var kv in tmps)
                        {
                            string dst = Path.Combine(dir, key + "_a" + kv.Key + ".m4a");
                            if (File.Exists(kv.Value) && new FileInfo(kv.Value).Length > 0)
                            {
                                try { if (File.Exists(dst)) File.Delete(dst); File.Move(kv.Value, dst); } catch { }
                            }
                        }
                    }
                }
                finally { foreach (var tmp in tmps.Values) try { if (File.Exists(tmp)) File.Delete(tmp); } catch { } }
            }
            return File.Exists(outp) && new FileInfo(outp).Length > 0 ? outp : null;
        }

        /// Video + one chosen audio track, stream-copied once and cached (fallback for /media?a=N).
        string TrackCopy(string video, int track)
        {
            if (video == null || !File.Exists(video)) return null;
            if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) return null;
            var fi = new FileInfo(video);
            string dir = Path.Combine(Program.DataDir, "tracks");
            string key = CacheHash(video + fi.LastWriteTimeUtc.Ticks, 16);
            string outp = Path.Combine(dir, key + "_" + track + ".mp4");
            lock (trackLock)
            {
                if (File.Exists(outp) && new FileInfo(outp).Length > 0) return outp;
                Directory.CreateDirectory(dir);
                foreach (var old in Directory.GetFiles(dir, "*.mp4")) try { File.Delete(old); } catch { } // keep disk use to one video copy without wiping .m4a cache
                string tmp = outp + "." + Guid.NewGuid().ToString("N").Substring(0, 6) + ".tmp.mp4", o;
                try
                {
                    int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -i \"" + video + "\" -map 0:v:0 -map 0:a:" + track + " -c copy -map_chapters -1 -movflags +faststart \"" + tmp + "\"", out o, 120000, false);
                    if (rc == 0 && File.Exists(tmp) && new FileInfo(tmp).Length > 0)
                    {
                        try { if (File.Exists(outp)) File.Delete(outp); File.Move(tmp, outp); } catch { }
                    }
                }
                finally { try { if (File.Exists(tmp)) File.Delete(tmp); } catch { } }
            }
            return File.Exists(outp) && new FileInfo(outp).Length > 0 ? outp : null;
        }

        string Thumb(string video)
        {
            if (video == null || !File.Exists(video)) return null;
            if (Ff.Ffmpeg == null && !Ff.Locate(cfg)) return null;
            var fi = new FileInfo(video);
            string key = CacheHash(video + fi.LastWriteTimeUtc.Ticks, 20);
            string jpg = Path.Combine(ThumbDir, key + ".jpg");
            if (File.Exists(jpg) && new FileInfo(jpg).Length > 0) return jpg;
            Directory.CreateDirectory(ThumbDir);
            thumbGate.WaitOne();
            string tmp = jpg + "." + Guid.NewGuid().ToString("N").Substring(0, 6) + ".tmp.jpg";
            try
            {
                if (File.Exists(jpg) && new FileInfo(jpg).Length > 0) return jpg;
                double dur = Convert.ToDouble(Meta(fi)["dur"], CultureInfo.InvariantCulture);
                string o;
                int rc = Ff.Run(Ff.Ffmpeg, "-hide_banner -loglevel error -y -ss " + Ff.F(Math.Min(dur * 0.4, 30)) + " -i \"" + video + "\" -frames:v 1 -vf scale=320:-2 -q:v 5 \"" + tmp + "\"", out o, 20000, false);
                if (rc == 0 && File.Exists(tmp) && new FileInfo(tmp).Length > 0)
                {
                    try { if (!File.Exists(jpg)) File.Move(tmp, jpg); } catch { }
                }
            }
            finally
            {
                try { if (File.Exists(tmp)) File.Delete(tmp); } catch { }
                thumbGate.Release();
            }
            return File.Exists(jpg) && new FileInfo(jpg).Length > 0 ? jpg : null;
        }

        static byte[] page;
        static byte[] Page()
        {
            if (page != null) return page;
            using (var st = Assembly.GetExecutingAssembly().GetManifestResourceStream("ZergVOD.library.html"))
            using (var ms = new MemoryStream()) { st.CopyTo(ms); page = ms.ToArray(); }
            return page;
        }
    }
}

using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Media;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

[assembly: System.Reflection.AssemblyTitle("ZergVOD")]
[assembly: System.Reflection.AssemblyVersion("1.3.0.0")]

namespace ZergVOD
{
    static class Program
    {
        public const string Version = "1.3.0";
        // Settings live in %APPDATA%, logs and caches in %LOCALAPPDATA%: the exe folder stays just ZergVOD.exe.
        public static readonly string ConfigDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "ZergVOD");
        public static readonly string DataDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ZergVOD");
        public static string ConfigPath { get { return Path.Combine(ConfigDir, "settings.json"); } }

        const string OldName = "GankCam"; // this app's name before 1.3

        /// Moves settings, data, the default recordings folder and the startup entry over from the old name, once.
        static void MigrateOldName(Config cfg)
        {
            if (string.IsNullOrEmpty(cfg.OutputDir))
            {
                string videos = Environment.GetFolderPath(Environment.SpecialFolder.MyVideos);
                string old = Path.Combine(videos, OldName), now = Path.Combine(videos, "ZergVOD");
                if (Directory.Exists(old) && !Directory.Exists(now))
                {
                    try { Directory.Move(old, now); Log.Info("moved recordings to " + now); }
                    catch (Exception e) { cfg.OutputDir = old; cfg.Save(ConfigPath); Log.Info("kept recordings in " + old + ": " + e.Message); }
                }
            }
            try
            {
                using (var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", true))
                    if (k != null && k.GetValue(OldName) != null)
                    {
                        k.DeleteValue(OldName);
                        k.SetValue("ZergVOD", "\"" + Application.ExecutablePath + "\"");
                    }
            }
            catch { }
        }

        static void MoveDir(string old, string now)
        {
            if (!Directory.Exists(old) || Directory.Exists(now)) return;
            try { Directory.Move(old, now); } catch { }
        }

        [STAThread]
        static int Main(string[] args)
        {
            Mutex older;
            bool oldRunning = Mutex.TryOpenExisting(OldName + ".SingleInstance", out older);
            if (older != null) older.Dispose();
            if (!oldRunning) // its files are in use while it runs
            {
                MoveDir(Path.Combine(Path.GetDirectoryName(ConfigDir), OldName), ConfigDir);
                MoveDir(Path.Combine(Path.GetDirectoryName(DataDir), OldName), DataDir);
            }
            Directory.CreateDirectory(ConfigDir); Directory.CreateDirectory(DataDir);
            Log.FilePath = Path.Combine(DataDir, "ZergVOD.log");
            string legacy = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, OldName + ".json"); // v1 kept it next to the exe
            if (File.Exists(legacy) && !File.Exists(ConfigPath)) { try { File.Move(legacy, ConfigPath); } catch { } }
            bool firstRun = !File.Exists(ConfigPath);
            var cfg = Config.Load(ConfigPath);

            if (args.Length >= 2 && args[0] == "--analyze")
            {
                Ff.Locate(cfg);
                return Analyzer.Run(cfg, args[1]) != null ? 0 : 1;
            }
            if (args.Length >= 1 && args[0] == "--test") return SelfTest.Run(cfg, args);
            if (args.Length >= 1 && args[0] == "--test-fallback") return SelfTest.RunFallback(cfg, args);
            if (args.Length >= 1 && args[0] == "--test-replay") return SelfTest.RunReplay(cfg, args);

            bool created;
            using (var mutex = new Mutex(true, "ZergVOD.SingleInstance", out created))
            {
                if (!created) { MessageBox.Show("ZergVOD is already running (see the tray).", "ZergVOD"); return 0; }
                if (oldRunning)
                {
                    MessageBox.Show(OldName + " (this app's old name) is still running. Right-click its tray icon, choose Quit, then start ZergVOD again.", "ZergVOD");
                    return 0;
                }
                MigrateOldName(cfg);
                Application.EnableVisualStyles();
                Application.SetCompatibleTextRenderingDefault(false);
                int si = Array.IndexOf(args, "--settings");
                if (si >= 0 && si + 1 < args.Length) int.TryParse(args[si + 1], out SettingsForm.StartPage);
                var app = new TrayApp(cfg, firstRun || si >= 0);
                if (Array.IndexOf(args, "--menu") >= 0) app.PreviewMenu(); // design check: pops the tray menu
                int ri = Array.IndexOf(args, "--recordings");
                if (ri >= 0) app.OpenRecordings(ri + 1 < args.Length ? args[ri + 1] : null);
                Application.Run(app);
            }
            return 0;
        }
    }

    class HotkeyWindow : NativeWindow, IDisposable
    {
        [DllImport("user32.dll")] static extern bool RegisterHotKey(IntPtr h, int id, int mods, int vk);
        [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr h, int id);
        public Action<int> Pressed = delegate { };
        int count;

        public HotkeyWindow() { CreateHandle(new CreateParams()); }

        public static bool Parse(string s, out int mods, out int vk)
        {
            mods = 0; vk = 0;
            if (string.IsNullOrEmpty(s) || s == "None") return false;
            foreach (var raw in s.Split('+'))
            {
                string p = raw.Trim().ToLowerInvariant();
                if (p == "ctrl" || p == "control") mods |= 2;
                else if (p == "alt") mods |= 1;
                else if (p == "shift") mods |= 4;
                else if (p == "win") mods |= 8;
                else { try { vk = (int)(Keys)Enum.Parse(typeof(Keys), raw.Trim(), true); } catch { return false; } }
            }
            return vk != 0;
        }

        public bool Register(int id, string combo)
        {
            int m, vk;
            if (!Parse(combo, out m, out vk)) return false;
            count = Math.Max(count, id);
            return RegisterHotKey(Handle, id, m | 0x4000 /*MOD_NOREPEAT*/, vk);
        }

        public void UnregisterAll() { for (int i = 1; i <= count; i++) UnregisterHotKey(Handle, i); }

        protected override void WndProc(ref Message m)
        {
            if (m.Msg == 0x0312) Pressed(m.WParam.ToInt32());
            base.WndProc(ref m);
        }

        public void Dispose() { UnregisterAll(); DestroyHandle(); }
    }

    class TrayApp : ApplicationContext
    {
        [DllImport("user32.dll")] static extern bool DestroyIcon(IntPtr h);

        readonly Config cfg;
        readonly Recorder rec;
        readonly NotifyIcon tray;
        readonly HotkeyWindow keys;
        readonly System.Windows.Forms.Timer timer;
        readonly SynchronizationContext ui;
        ToolStripMenuItem miStatus, miClip, miSession, miMarker, miArm;
        readonly Library lib;
        readonly Killboard kb;
        ToolStripMenuItem miActivity;
        int nextHousekeeping;
        string toastOpens; // file to open when the current toast is clicked
        bool manualArm, busy, gameSeen;
        int lastIconState = -1, retryAt;

        public TrayApp(Config cfg, bool firstRun)
        {
            this.cfg = cfg;
            ui = SynchronizationContext.Current ?? new WindowsFormsSynchronizationContext();
            rec = new Recorder(cfg);
            rec.Notify = (msg, err) => ui.Post(_ => { Toast(msg, err); if (!err && rec.LastSaved != null) toastOpens = rec.LastSaved; }, null);
            lib = new Library(cfg, StatusText, a => ui.Post(_ => a(), null));
            kb = new Killboard(cfg, rec);
            rec.AfterSession = AfterSession;
            Ff.Locate(cfg);

            var menu = new ContextMenuStrip { Renderer = new MenuRenderer(), ShowImageMargin = false, Font = Theme.Body, Padding = new Padding(0, 4, 0, 4) };
            menu.HandleCreated += (s, e) => Theme.ApplyFrame(menu.Handle, true);
            miStatus = new ToolStripMenuItem("ZergVOD") { Tag = Theme.SubText, Padding = new Padding(0, 4, 0, 4) };
            miClip = new ToolStripMenuItem("Save clip", null, (s, e) => SaveClip());
            miSession = new ToolStripMenuItem("Record session", null, (s, e) => ToggleSession());
            miMarker = new ToolStripMenuItem("Add marker", null, (s, e) => Marker());
            miArm = new ToolStripMenuItem("Start buffer now", null, (s, e) => ToggleArm());
            miActivity = new ToolStripMenuItem("Activity");
            for (int i = 0; i < Activities.Keys.Length; i++)
            {
                string key = Activities.Keys[i];
                miActivity.DropDownItems.Add(new ToolStripMenuItem(Activities.All[i], null, (s, e) => SetActivity(key)) { Tag = key, Padding = new Padding(4, 3, 4, 3) });
            }
            miActivity.DropDown.Renderer = new MenuRenderer();
            miActivity.DropDown.Font = Theme.Body;
            menu.Items.AddRange(new ToolStripItem[] {
                miStatus, new ToolStripMenuItem("Recordings", null, (s, e) => OpenRecordings(null)) { Font = new Font(Theme.Body, FontStyle.Bold) },
                new ToolStripSeparator(), miClip, miSession, miMarker, miActivity, new ToolStripSeparator(), miArm,
                new ToolStripMenuItem("Settings...", null, (s, e) => ShowSettings()),
                new ToolStripSeparator(),
                new ToolStripMenuItem("Exit", null, (s, e) => Quit()) });
            menu.Opening += (s, e) => RefreshMenu();
            foreach (ToolStripItem it in menu.Items) if (it is ToolStripMenuItem && it != miStatus) it.Padding = new Padding(4, 3, 4, 3);

            tray = new NotifyIcon { ContextMenuStrip = menu, Visible = true, Text = "ZergVOD" };
            tray.DoubleClick += (s, e) => OpenRecordings(null);
            tray.BalloonTipClicked += (s, e) => { if (toastOpens != null) OpenRecordings(toastOpens); };
            tray.BalloonTipClosed += (s, e) => toastOpens = null;
            SetIcon(0);

            keys = new HotkeyWindow();
            keys.Pressed = id => { if (id == 1) SaveClip(); else if (id == 2) ToggleSession(); else if (id == 3) Marker(); };
            RegisterKeys();

            timer = new System.Windows.Forms.Timer { Interval = 5000 };
            timer.Tick += (s, e) => Tick();
            timer.Start();

            ThreadPool.QueueUserWorkItem(_ =>
            {
                Sessions.Recover(cfg, rec.Notify, AfterSession); // a session cut short by a crash or power loss
                Storage.Enforce(cfg, null);
            });
            nextHousekeeping = Environment.TickCount + 10 * 60000;
            if (!cfg.FirstRunDone) ShowSettings(true);
            else if (firstRun || Ff.Ffmpeg == null) ShowSettings();
            else Toast("Running in the tray. It starts recording when Albion opens.\n" + cfg.HotkeySaveClip + " saves the last " + cfg.BufferSeconds + " s.", false);
        }

        public void PreviewMenu()
        {
            var t = new System.Windows.Forms.Timer { Interval = 800 };
            t.Tick += (s, e) => { t.Stop(); tray.ContextMenuStrip.Show(new Point(400, 300)); };
            t.Start();
        }

        void RegisterKeys()
        {
            keys.UnregisterAll();
            var bad = new System.Collections.Generic.List<string>();
            if (!keys.Register(1, cfg.HotkeySaveClip)) bad.Add(cfg.HotkeySaveClip);
            if (!keys.Register(2, cfg.HotkeyToggleSession)) bad.Add(cfg.HotkeyToggleSession);
            if (!keys.Register(3, cfg.HotkeyMarker)) bad.Add(cfg.HotkeyMarker);
            bad.RemoveAll(b => string.IsNullOrEmpty(b) || b == "None");
            if (bad.Count > 0) Toast("Hotkey unavailable (used by another app?): " + string.Join(", ", bad.ToArray()), true);
        }

        public void OpenRecordings(string select)
        {
            try { lib.Open(select); } catch (Exception e) { Log.Info("recordings: " + e); Toast("Couldn't open Recordings: " + e.Message, true); }
        }

        void Toast(string msg, bool error)
        {
            toastOpens = null;
            tray.BalloonTipTitle = "ZergVOD";
            tray.BalloonTipText = msg;
            tray.BalloonTipIcon = error ? ToolTipIcon.Warning : ToolTipIcon.None;
            tray.ShowBalloonTip(3000);
        }

        void SetIcon(int state) // 0 idle, 1 buffering, 2 session
        {
            if (state == lastIconState) return;
            lastIconState = state;
            var old = tray.Icon;
            tray.Icon = MakeIcon(state, SystemInformation.SmallIconSize.Width);
            if (old != null) old.Dispose();
            tray.Text = state == 2 ? "ZergVOD - recording session" : state == 1 ? "ZergVOD - buffer on" : "ZergVOD - waiting for Albion";
        }

        /// Lens mark drawn at the native tray size: a ring in the taskbar's text colour, the dot carries state.
        public static Icon MakeIcon(int state, int size)
        {
            using (var bmp = new Bitmap(size, size))
            using (var g = Graphics.FromImage(bmp))
            {
                g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
                g.Clear(Color.Transparent);
                float w = Math.Max(1.5f, size / 10f), pad = w / 2 + size / 32f;
                Color ink = Theme.TaskbarLight ? Color.FromArgb(32, 32, 32) : Color.FromArgb(240, 240, 240);
                using (var ring = new Pen(ink, w)) g.DrawEllipse(ring, pad, pad, size - 2 * pad, size - 2 * pad);
                Color c = state == 2 ? Color.FromArgb(240, 68, 68) : state == 1 ? Color.FromArgb(58, 196, 108) : Color.FromArgb(Theme.TaskbarLight ? 150 : 140, ink);
                float d = size * 0.42f;
                using (var br = new SolidBrush(c)) g.FillEllipse(br, (size - d) / 2, (size - d) / 2, d, d);
                IntPtr h = bmp.GetHicon();
                var ico = (Icon)Icon.FromHandle(h).Clone();
                DestroyIcon(h);
                return ico;
            }
        }

        static string Friendly(string enc)
        {
            if (enc.StartsWith("qsv")) return "Intel Quick Sync";
            if (enc.StartsWith("nvenc")) return "NVIDIA NVENC";
            if (enc.StartsWith("amf")) return "AMD AMF";
            if (enc == "mf") return "Media Foundation";
            if (enc == "x264") return "x264 on CPU";
            return enc;
        }

        string StatusText()
        {
            if (rec.Armed) return (rec.InSession ? "Recording session" : "Keeping the last " + Clip(cfg.BufferSeconds)) + "  ·  " + Friendly(rec.EncoderName);
            if (Ff.Ffmpeg == null) return "FFmpeg missing - open Settings";
            return "Waiting for Albion";
        }

        static string Clip(int s) { return s % 60 == 0 ? (s / 60) + (s == 60 ? " minute" : " minutes") : s + " seconds"; }

        void RefreshMenu()
        {
            miStatus.Text = StatusText();
            miStatus.Tag = !rec.Armed ? Theme.SubText : rec.InSession ? Theme.Rec : Theme.Live;
            miClip.ShortcutKeyDisplayString = cfg.HotkeySaveClip;
            miSession.Text = rec.InSession ? "Stop session recording" : "Record session";
            miSession.ShortcutKeyDisplayString = cfg.HotkeyToggleSession;
            miMarker.ShortcutKeyDisplayString = cfg.HotkeyMarker;
            miClip.Enabled = miMarker.Enabled = rec.Armed;
            miArm.Text = rec.Armed ? "Stop buffer" : "Start buffer now";
            miArm.Visible = !(rec.Armed && gameSeen); // only offer manual control when Albion isn't driving it
        }

        void Background(Action a)
        {
            ThreadPool.QueueUserWorkItem(_ =>
            {
                try { a(); } catch (Exception e) { Log.Info("error: " + e); ui.Post(x => Toast(e.Message, true), null); }
            });
        }

        readonly RestartGuard guard = new RestartGuard();
        bool guardWarned;
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string cls, string title);
        [DllImport("kernel32.dll")] static extern bool SetProcessWorkingSetSize(IntPtr proc, IntPtr min, IntPtr max);
        int nextFullScan, startedAt = Environment.TickCount;
        bool trimmedAtStart;

        /// Is Albion running? While recording: an exact process check every tick (2 s), to notice it closing.
        /// While waiting: Albion is a Unity game, so first a cheap window-class lookup every 5 s, and a full
        /// process scan only when a Unity window exists or every 30 s (covers a renamed or non-Unity game exe).
        bool GameRunning()
        {
            if (rec.Armed) return ProcessScan.FindRoot(cfg.GameExe) != 0;
            bool unity = FindWindow("UnityWndClass", null) != IntPtr.Zero;
            if (!unity && Environment.TickCount - nextFullScan < 0) return false;
            nextFullScan = Environment.TickCount + 30000;
            return ProcessScan.FindRoot(cfg.GameExe) != 0;
        }

        /// Idle: give back memory the UI and startup used (Windows pages it back in if it is needed again).
        static void TrimMemory()
        {
            GC.Collect(); GC.WaitForPendingFinalizers(); GC.Collect();
            try { SetProcessWorkingSetSize(System.Diagnostics.Process.GetCurrentProcess().Handle, (IntPtr)(-1), (IntPtr)(-1)); } catch { }
        }

        void Tick()
        {
            if (busy) return;
            bool running = GameRunning();
            if (!rec.Tick() && (running || manualArm))
            {
                retryAt = Environment.TickCount + 5000; // window may not exist yet: retry
            }
            if (cfg.AutoArm && Ff.Ffmpeg != null)
            {
                if (running && !rec.Armed && Environment.TickCount - retryAt >= 0) { gameSeen = true; Arm(); }
                else if (!running && gameSeen && rec.Armed && !manualArm) { gameSeen = false; Disarm(); guard.Reset(); guardWarned = false; }
            }
            kb.Tick();
            if (rec.RestartWanted && !busy && !guard.Allow(Environment.TickCount))
            {
                // backing off: try again on a later tick. Once over the limit: stop restarting, say so once
                if (guard.Tripped)
                {
                    rec.ClearRestart();
                    if (!guardWarned)
                    {
                        guardWarned = true;
                        Log.Info("restart limit reached (" + guard.Max + " in 10 min): not restarting again until Albion restarts");
                        Toast("The recorder had to restart too often, so ZergVOD stopped restarting it and keeps recording as it is.", true);
                    }
                }
            }
            else if (rec.RestartWanted && !busy)
            {
                busy = true; // window resized, windowed again, or fullscreen detected: restart capture
                Background(() =>
                {
                    try
                    {
                        bool resume = rec.ResumeSession; rec.ResumeSession = false;
                        rec.Disarm();
                        if (rec.Arm() && resume) rec.StartSession();
                    }
                    finally { busy = false; }
                });
            }
            if (Environment.TickCount - nextHousekeeping >= 0)
            {
                nextHousekeeping = Environment.TickCount + 10 * 60000;
                Background(() => Storage.Enforce(cfg, null));
                Storage.MaybeShrink(cfg, rec.Armed);
                if (!rec.Armed && Application.OpenForms.Count == 0) TrimMemory();
            }
            SetIcon(!rec.Armed ? 0 : rec.InSession ? 2 : 1);
            // waiting for Albion: tick every 5 s and keep memory trimmed; recording: every 2 s
            int want = rec.Armed || busy ? 2000 : 5000;
            if (!trimmedAtStart && !rec.Armed && Environment.TickCount - startedAt > 15000 && Application.OpenForms.Count == 0) { trimmedAtStart = true; TrimMemory(); }
            if (timer.Interval != want) { timer.Interval = want; if (want == 5000) TrimMemory(); }
        }

        void Arm()
        {
            busy = true;
            Background(() =>
            {
                try
                {
                    if (!rec.Arm()) { retryAt = Environment.TickCount + 30000; ui.Post(_ => Toast(rec.LastError, true), null); }
                    else { Log.Info("armed"); if (Activities.StartsSession(cfg) && !rec.InSession) rec.StartSession(); }
                }
                finally { busy = false; }
            });
        }

        void Disarm()
        {
            busy = true;
            Background(() => { try { rec.Disarm(); } finally { busy = false; } });
        }

        void ToggleArm()
        {
            if (rec.Armed) { manualArm = false; Disarm(); }
            else { manualArm = true; Arm(); }
        }

        void SaveClip()
        {
            if (!rec.Armed) { Toast("Buffer isn't running yet.", true); return; }
            Background(() =>
            {
                string p = rec.SaveClip(Activities.ClipSeconds(cfg));
                if (p != null && cfg.ClipSound) SystemSounds.Asterisk.Play();
                ui.Post(_ => { Toast(p != null ? "Clip saved - click to watch" : rec.LastError, p == null); toastOpens = p; }, null);
            });
        }

        void ToggleSession()
        {
            if (rec.InSession)
            {
                Background(() => rec.StopSession());
                Toast("Session stopped - saving...", false);
            }
            else
            {
                if (busy) return;
                busy = true;
                Background(() =>
                {
                    try
                    {
                        if (!rec.Armed)
                        {
                            if (!rec.Arm()) { ui.Post(_ => Toast(rec.LastError, true), null); return; }
                            manualArm = true;
                        }
                        if (rec.StartSession()) ui.Post(_ =>
                        {
                            if (cfg.ClipSound) SystemSounds.Beep.Play();
                            Toast("Session recording started", false);
                        }, null);
                    }
                    finally { busy = false; }
                });
            }
        }

        void Marker()
        {
            if (!rec.Armed) return;
            rec.AddMarker();
            if (cfg.ClipSound) SystemSounds.Exclamation.Play();
        }

        void AfterSession(string video)
        {
            string sidecar = Path.Combine(Path.GetDirectoryName(video), Path.GetFileNameWithoutExtension(video) + ".session.json");
            try
            {
                if (cfg.FeatBattles && !string.IsNullOrEmpty(cfg.PlayerName) && File.Exists(sidecar))
                {
                    var side = Json.Parse(File.ReadAllText(sidecar));
                    DateTime st;
                    if (DateTime.TryParse(Json.Str(side, "startUtc"), null, System.Globalization.DateTimeStyles.RoundtripKind, out st))
                        Battles.ForSession(cfg, video, st.ToUniversalTime(), Json.Num(side, "durationSeconds"));
                }
                if (cfg.FeatReview && !string.IsNullOrEmpty(cfg.PlayerName) && File.Exists(sidecar)) ReviewJobs.RunNow(cfg, sidecar);
            }
            catch (Exception e) { Log.Info("after session: " + e.Message); }
            Storage.Enforce(cfg, video);
        }

        void SetActivity(string key)
        {
            cfg.Activity = key;
            cfg.Save(Program.ConfigPath);
            if (Activities.StartsSession(cfg) && rec.Armed && !rec.InSession) { if (rec.StartSession()) Toast(Activities.Name(key) + ": recording the session", false); }
            else Toast(Activities.Name(key) + ": clips are " + Activities.ClipSeconds(cfg) + " s", false);
        }

        SettingsForm open;
        void ShowSettings() { ShowSettings(false); }
        void ShowSettings(bool welcome)
        {
            if (open != null) { open.Activate(); return; }
            keys.UnregisterAll(); // so pressing a hotkey in a box records it instead of firing it
            open = new SettingsForm(cfg, StatusText(), welcome);
            open.Icon = MakeIcon(rec.Armed ? (rec.InSession ? 2 : 1) : 0, 32);
            open.FormClosed += (s, e) =>
            {
                bool saved = open.DialogResult == DialogResult.OK;
                bool restart = open.NeedsRestart;
                open = null;
                if (!saved) { if (welcome) { cfg.FirstRunDone = true; if (cfg.StorageLimitGB == 0) cfg.StorageLimitGB = Storage.DefaultLimitGB(cfg); cfg.Save(Program.ConfigPath); } RegisterKeys(); return; }
                cfg.Save(Program.ConfigPath);
                RegisterKeys();
                Ff.Locate(cfg);
                if (restart) rec.ResetEncoder();
                if (restart && rec.Armed && !rec.InSession)
                {
                    busy = true;
                    Background(() =>
                {
                    try
                    {
                        bool resume = rec.ResumeSession; rec.ResumeSession = false;
                        rec.Disarm();
                        if (rec.Arm() && resume) rec.StartSession();
                    }
                    finally { busy = false; }
                });
                }
                Toast(welcome ? "All set. ZergVOD starts recording when Albion opens." : "Settings saved", false);
            };
            open.Show();
        }

        void Quit()
        {
            timer.Stop();
            tray.Visible = false;
            if (rec.InSession) rec.StopSession();
            rec.Disarm();
            keys.Dispose();
            for (int i = 0; i < 1200 && rec.PendingBuilds > 0; i++) Thread.Sleep(250); // let a session finish saving
            ExitThread();
        }
    }
}

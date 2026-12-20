using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Media;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

[assembly: System.Reflection.AssemblyTitle("ZergVOD")]
[assembly: System.Reflection.AssemblyProduct("ZergVOD")]
[assembly: System.Reflection.AssemblyDescription("Featherweight Albion Online recorder and VOD reviewer")]
[assembly: System.Reflection.AssemblyVersion("4.0.2.0")]
[assembly: System.Reflection.AssemblyFileVersion("4.0.2.0")]

namespace ZergVOD
{
    static class Program
    {
        public const string Version = "4.0.2";
        [DllImport("user32.dll")] static extern bool AllowSetForegroundWindow(int dwProcessId);
        // Settings live in %APPDATA%, logs and caches in %LOCALAPPDATA%: the exe folder stays just ZergVOD.exe.
        public static readonly string ConfigDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "ZergVOD");
        public static readonly string DataDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ZergVOD");
        public static string ConfigPath { get { return Path.Combine(ConfigDir, "settings.json"); } }

        const string OldName = "GankCam"; // this app's name before 1.3, only used to move old settings over

        /// Moves settings, data, the default recordings folder and the startup entry over from the old name, once.
        static void MigrateOldName(Config cfg)
        {
            try { File.Delete(Path.Combine(DataDir, OldName + ".log")); } catch { }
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
                {
                    if (k != null && k.GetValue(OldName) != null)
                    {
                        k.DeleteValue(OldName);
                        k.SetValue("ZergVOD", "\"" + Application.ExecutablePath + "\" --background");
                    }
                    var cur = k == null ? null : k.GetValue("ZergVOD") as string;
                    if (cur != null && !cur.Contains("--background")) k.SetValue("ZergVOD", cur + " --background"); // 1.3/1.4 entries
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
            // CI and release checks: no settings, no window, nothing written outside the given files
            if (args.Length >= 2 && args[0] == "--unit") return UnitTests.Run(args[1]);
            if (args.Length >= 3 && args[0] == "--verify-signature") return Signature.VerifyFile(args[1], args[2]) ? 0 : 1;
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
            if (args.Length >= 2 && args[0] == "--write-icon") { TrayApp.WriteAppIcon(args[1]); if (args.Length >= 3) TrayApp.WriteMarkPng(args[2], 512); return 0; }
            if (args.Length >= 1 && args[0] == "--test") return SelfTest.Run(cfg, args);
            if (args.Length >= 1 && args[0] == "--test-fallback") return SelfTest.RunFallback(cfg, args);
            if (args.Length >= 1 && args[0] == "--test-replay") return SelfTest.RunReplay(cfg, args);

            Updater.AfterUpdate(args);
            Installer.AfterInstall(args);
            bool created;
            using (var mutex = new Mutex(true, "ZergVOD.SingleInstance", out created))
            using (var show = new EventWaitHandle(false, EventResetMode.AutoReset, "ZergVOD.Show"))
            {
                if (!created) { try { AllowSetForegroundWindow(-1); } catch { } show.Set(); return 0; } // already running: it opens Recordings and brings it to front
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
                bool afterInstall = Array.IndexOf(args, "--after-install") >= 0;
                var app = new TrayApp(cfg, firstRun || si >= 0, afterInstall);
                if (Array.IndexOf(args, "--menu") >= 0) app.PreviewMenu(); // design check: pops the tray menu
                int ri = Array.IndexOf(args, "--recordings");
                if (ri >= 0) app.OpenRecordings(ri + 1 < args.Length ? args[ri + 1] : null);
                // opened from the Desktop or Start menu (not by Windows at sign-in, not the first run): show Recordings
                else if (!firstRun && !afterInstall && si < 0 && Array.IndexOf(args, "--background") < 0) app.OpenRecordings(null);
                // a second launch while running opens Recordings here instead of showing a message
                bool exiting = false;
                new Thread(() => { try { while (!exiting && show.WaitOne()) if (!exiting) app.OpenRecordingsSoon(); } catch (ObjectDisposedException) { } }) { IsBackground = true, Name = "show" }.Start();
                Application.Run(app);
                exiting = true;
                try { show.Set(); } catch { }
            }
            return 0;
        }
    }

    enum HotkeyRegisterResult { Invalid, Registered, Fallback, Failed }

    class HotkeyWindow : NativeWindow, IDisposable
    {
        const int WM_HOTKEY = 0x0312;
        const int WM_APP_HOTKEY = 0x8001;
        const int WH_KEYBOARD_LL = 13;
        const int WM_KEYDOWN = 0x0100, WM_KEYUP = 0x0101, WM_SYSKEYDOWN = 0x0104, WM_SYSKEYUP = 0x0105;
        internal const int MOD_ALT = 1, MOD_CONTROL = 2, MOD_SHIFT = 4, MOD_WIN = 8, MOD_NOREPEAT = 0x4000;

        [DllImport("user32.dll", SetLastError = true)] static extern bool RegisterHotKey(IntPtr h, int id, int mods, int vk);
        [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr h, int id);
        delegate IntPtr LowLevelKeyboardProc(int nCode, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll", SetLastError = true)] static extern IntPtr SetWindowsHookEx(int idHook, LowLevelKeyboardProc lpfn, IntPtr hMod, uint dwThreadId);
        [DllImport("user32.dll")] static extern bool UnhookWindowsHookEx(IntPtr hhk);
        [DllImport("user32.dll")] static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll")] static extern short GetAsyncKeyState(int vKey);
        [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hWnd, int msg, IntPtr wParam, IntPtr lParam);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetModuleHandle(string lpModuleName);

        class FallbackEntry { public int Id, Mods, Vk, DownTick; public bool Down; }
        class PrimaryCombo { public int Id, Mods, Vk; }

        public Action<int> Pressed = delegate { };
        public int LastErrorCode { get; private set; }
        readonly Dictionary<int, int> regMap = new Dictionary<int, int>(); // OS hotkey id -> logical id (1/2/3)
        readonly List<PrimaryCombo> primaries = new List<PrimaryCombo>();
        readonly List<FallbackEntry> fallbacks = new List<FallbackEntry>();
        readonly LowLevelKeyboardProc hookProc; // kept alive in a field so GC never collects the native callback
        IntPtr hook;

        public HotkeyWindow()
        {
            hookProc = OnLowLevelKey;
            CreateHandle(new CreateParams());
        }

        public static bool Parse(string s, out int mods, out int vk)
        {
            mods = 0; vk = 0;
            if (string.IsNullOrEmpty(s) || s == "None") return false;
            foreach (var raw in s.Split('+'))
            {
                string p = raw.Trim().ToLowerInvariant();
                if (p == "ctrl" || p == "control") mods |= MOD_CONTROL;
                else if (p == "alt") mods |= MOD_ALT;
                else if (p == "shift") mods |= MOD_SHIFT;
                else if (p == "win") mods |= MOD_WIN;
                else { try { vk = (int)(Keys)Enum.Parse(typeof(Keys), raw.Trim(), true); } catch { return false; } }
            }
            return vk != 0;
        }

        /// Matches when all required modifiers are down. Extra Shift or Ctrl held during combat (or AltGr -> Ctrl+Alt)
        /// is tolerated so combat inputs never silently drop Alt+F10 / Alt+F9, while extra Alt or Win is rejected.
        internal static bool ModifiersMatch(int requiredMods, int activeMods)
        {
            if ((activeMods & requiredMods) != requiredMods) return false;
            int extra = activeMods & ~requiredMods;
            return (extra & (MOD_ALT | MOD_WIN)) == 0;
        }

        static int CurrentModifiers(bool altDownFlag)
        {
            int m = altDownFlag ? MOD_ALT : 0;
            if ((GetAsyncKeyState(0x12 /*VK_MENU*/) & 0x8000) != 0) m |= MOD_ALT;
            if ((GetAsyncKeyState(0x11 /*VK_CONTROL*/) & 0x8000) != 0) m |= MOD_CONTROL;
            if ((GetAsyncKeyState(0x10 /*VK_SHIFT*/) & 0x8000) != 0) m |= MOD_SHIFT;
            if (((GetAsyncKeyState(0x5B /*VK_LWIN*/) | GetAsyncKeyState(0x5C /*VK_RWIN*/)) & 0x8000) != 0) m |= MOD_WIN;
            return m;
        }

        static int ModBitCount(int m)
        {
            int n = 0;
            if ((m & MOD_ALT) != 0) n++;
            if ((m & MOD_CONTROL) != 0) n++;
            if ((m & MOD_SHIFT) != 0) n++;
            if ((m & MOD_WIN) != 0) n++;
            return n;
        }

        bool HasPrimaryCollision(int mods, int vk, int skipId)
        {
            for (int i = 0; i < primaries.Count; i++)
                if (primaries[i].Id != skipId && primaries[i].Vk == vk && primaries[i].Mods == mods) return true;
            return false;
        }

        public HotkeyRegisterResult Register(int id, string combo) { return RegisterPrimary(id, combo, true); }

        /// Registers primary hotkey only (call RegisterToleranceVariants() after all primaries are registered so
        /// subset modifiers like Alt+F10 and Ctrl+Alt+F10 never self-collide).
        public HotkeyRegisterResult RegisterPrimary(int id, string combo, bool addToleranceNow = false)
        {
            LastErrorCode = 0;
            int m, vk;
            if (!Parse(combo, out m, out vk)) return HotkeyRegisterResult.Invalid;
            primaries.Add(new PrimaryCombo { Id = id, Mods = m, Vk = vk });
            if (RegisterHotKey(Handle, id, m | MOD_NOREPEAT, vk))
            {
                regMap[id] = id;
                if (addToleranceNow) RegisterToleranceFor(id, m, vk);
                return HotkeyRegisterResult.Registered;
            }
            LastErrorCode = Marshal.GetLastWin32Error();
            // Another app (e.g. NVIDIA Overlay / ShadowPlay on Alt+F10) already owns the global hotkey.
            // Install a read-only pass-through WH_KEYBOARD_LL observer only for conflicted keys (never blocks keys).
            var entry = new FallbackEntry { Id = id, Mods = m, Vk = vk };
            fallbacks.Add(entry);
            if (hook == IntPtr.Zero)
            {
                hook = SetWindowsHookEx(WH_KEYBOARD_LL, hookProc, IntPtr.Zero, 0);
                if (hook == IntPtr.Zero) hook = SetWindowsHookEx(WH_KEYBOARD_LL, hookProc, GetModuleHandle(null), 0);
            }
            if (hook != IntPtr.Zero) return HotkeyRegisterResult.Fallback;
            fallbacks.Remove(entry);
            return HotkeyRegisterResult.Failed;
        }

        /// Registers best-effort +Shift/+Ctrl/+Shift+Ctrl combat modifier tolerance for all registered primary
        /// hotkeys, skipping any combination that collides with another configured primary hotkey.
        public void RegisterToleranceVariants()
        {
            for (int i = 0; i < primaries.Count; i++)
            {
                var p = primaries[i];
                if (regMap.ContainsKey(p.Id)) RegisterToleranceFor(p.Id, p.Mods, p.Vk);
            }
        }

        void RegisterToleranceFor(int id, int m, int vk)
        {
            if ((m & MOD_SHIFT) == 0 && !HasPrimaryCollision(m | MOD_SHIFT, vk, id)
                && RegisterHotKey(Handle, id + 10, m | MOD_SHIFT | MOD_NOREPEAT, vk)) regMap[id + 10] = id;
            if ((m & MOD_CONTROL) == 0 && !HasPrimaryCollision(m | MOD_CONTROL, vk, id)
                && RegisterHotKey(Handle, id + 20, m | MOD_CONTROL | MOD_NOREPEAT, vk)) regMap[id + 20] = id;
            if ((m & (MOD_SHIFT | MOD_CONTROL)) == 0 && !HasPrimaryCollision(m | MOD_SHIFT | MOD_CONTROL, vk, id)
                && RegisterHotKey(Handle, id + 30, m | MOD_SHIFT | MOD_CONTROL | MOD_NOREPEAT, vk)) regMap[id + 30] = id;
        }

        IntPtr OnLowLevelKey(int nCode, IntPtr wParam, IntPtr lParam)
        {
            if (nCode >= 0 && fallbacks.Count > 0)
            {
                int msg = wParam.ToInt32();
                bool down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                bool up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                if (down || up)
                {
                    int vk = Marshal.ReadInt32(lParam);
                    int flags = Marshal.ReadInt32(lParam, 8);
                    int now = Environment.TickCount;
                    if (up)
                    {
                        for (int i = 0; i < fallbacks.Count; i++)
                            if (fallbacks[i].Vk == vk) fallbacks[i].Down = false;
                    }
                    else
                    {
                        int active = CurrentModifiers((flags & 0x20) != 0);
                        // Pick only the single most-specific matching fallback, and skip if a more-specific registered primary owns active.
                        FallbackEntry best = null;
                        int bestBits = -1;
                        for (int i = 0; i < fallbacks.Count; i++)
                        {
                            var f = fallbacks[i];
                            if (f.Vk != vk) continue;
                            if (f.Down && unchecked((uint)(now - f.DownTick)) < 1500) continue;
                            if (!ModifiersMatch(f.Mods, active)) continue;
                            int bits = ModBitCount(f.Mods);
                            if (bits > bestBits) { best = f; bestBits = bits; }
                        }
                        if (best != null)
                        {
                            bool shadowedByPrimary = false;
                            for (int i = 0; i < primaries.Count; i++)
                            {
                                var p = primaries[i];
                                if (p.Id != best.Id && p.Vk == vk && ModifiersMatch(p.Mods, active) && ModBitCount(p.Mods) > bestBits)
                                { shadowedByPrimary = true; break; }
                            }
                            if (!shadowedByPrimary)
                            {
                                best.Down = true;
                                best.DownTick = now;
                                PostMessage(Handle, WM_APP_HOTKEY, (IntPtr)best.Id, IntPtr.Zero);
                            }
                        }
                    }
                }
            }
            return CallNextHookEx(hook, nCode, wParam, lParam);
        }

        public void UnregisterAll()
        {
            foreach (int osId in regMap.Keys) UnregisterHotKey(Handle, osId);
            regMap.Clear();
            primaries.Clear();
            fallbacks.Clear();
            if (hook != IntPtr.Zero) { UnhookWindowsHookEx(hook); hook = IntPtr.Zero; }
        }

        protected override void WndProc(ref Message m)
        {
            if (m.Msg == WM_HOTKEY)
            {
                int logical;
                if (regMap.TryGetValue(m.WParam.ToInt32(), out logical)) Pressed(logical);
            }
            else if (m.Msg == WM_APP_HOTKEY)
            {
                Pressed(m.WParam.ToInt32());
            }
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
        readonly StatusHud hud;
        ToolStripMenuItem miActivity;
        readonly Font boldMenuFont;
        int nextHousekeeping;
        string toastOpens; // file to open when the current toast is clicked
        bool manualArm, gameSeen;
        int busy, pendingToggle;
        int lastIconState = -1;
        DateTime retryAtUtc = DateTime.MinValue;

        public TrayApp(Config cfg, bool firstRun, bool afterInstall)
        {
            this.cfg = cfg;
            ui = SynchronizationContext.Current ?? new WindowsFormsSynchronizationContext();
            hud = new StatusHud(cfg);
            rec = new Recorder(cfg);
            rec.Notify = (msg, err) => ui.Post(_ => { Toast(msg, err); if (!err && rec.LastSaved != null) toastOpens = rec.LastSaved; }, null);
            lib = new Library(cfg, StatusText, a => ui.Post(_ => a(), null));
            lib.OpenSettings = () => ShowSettings();
            lib.Recording = () => rec.InSession || rec.Armed;
            lib.PendingSaves = () => rec.PendingSaves;
            lib.Quit = () => ui.Post(_ => Quit(), null);
            // Always listen on loopback while ZergVOD runs (~0 CPU, ~40 KB RAM) so open/reloaded Recordings windows never hit ERR_CONNECTION_REFUSED.
            lib.StartListening();
            Updater.Start(cfg);
            kb = new Killboard(cfg, rec);
            rec.AfterSession = AfterSession;
            rec.OnSaved = (path, dur, marks, trackNames, isSession) =>
            {
                lib.PrewarmMeta(path, dur, marks, trackNames);
                ui.Post(_ => { hud.Flash(isSession ? "Saved" : "Clip saved", StatusHud.Green, 2200); }, null);
            };
            Ff.Locate(cfg);
            Microsoft.Win32.SystemEvents.SessionEnding += OnSessionEnding;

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
            boldMenuFont = new Font(Theme.Body, FontStyle.Bold);
            menu.Items.AddRange(new ToolStripItem[] {
                miStatus, new ToolStripMenuItem("Recordings", null, (s, e) => OpenRecordings(null)) { Font = boldMenuFont },
                new ToolStripSeparator(), miClip, miSession, miMarker, miActivity, new ToolStripSeparator(), miArm,
                new ToolStripMenuItem("Settings...", null, (s, e) => ShowSettings()),
                new ToolStripMenuItem("Check for updates", null, (s, e) => CheckUpdatesNow()),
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
                Sfx.Preload();
                if (Ff.Ffmpeg != null) try { Ff.PickEncoder(cfg, false); } catch { }
                Sessions.Recover(cfg, rec.Notify, AfterSession); // a session cut short by a crash or power loss
                Storage.Enforce(cfg, null);
            });
            nextHousekeeping = Environment.TickCount + 10 * 60000;
            if (!cfg.FirstRunDone) ShowSettings(true);
            else if (afterInstall) Toast("All set. " + StartHint(), false);
            else if (firstRun || Ff.Ffmpeg == null) ShowSettings();
            else Toast(StartHint(), false);
        }

        void OnSessionEnding(object sender, Microsoft.Win32.SessionEndingEventArgs e)
        {
            try
            {
                if (rec.InSession) rec.StopSession();
                rec.Disarm();
            }
            catch { }
        }

        /// What starts a recording, in words that match the current setting.
        string StartHint()
        {
            return cfg.AutoArm
                ? "While Albion is open, ZergVOD keeps the last " + Clip(cfg.BufferSeconds) + ": " + cfg.HotkeySaveClip + " saves it, " + cfg.HotkeyToggleSession + " records a session."
                : "Nothing records until you press " + cfg.HotkeyToggleSession + ". While recording, " + cfg.HotkeySaveClip + " saves the last " + Clip(cfg.BufferSeconds) + ".";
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
            var bad = new List<string>();
            var shared = new List<string>();
            RegisterOne(1, "clip", cfg.HotkeySaveClip, bad, shared);
            RegisterOne(2, "session", cfg.HotkeyToggleSession, bad, shared);
            RegisterOne(3, "marker", cfg.HotkeyMarker, bad, shared);
            keys.RegisterToleranceVariants();
            if (bad.Count > 0) Toast("Hotkey unavailable (used by another app?): " + string.Join(", ", bad.ToArray()), true);
            else if (shared.Count > 0) Log.Info("hotkeys using pass-through fallback (shared with another app): " + string.Join(", ", shared.ToArray()));
        }

        void RegisterOne(int id, string label, string combo, List<string> bad, List<string> shared)
        {
            if (string.IsNullOrEmpty(combo) || combo == "None") return;
            var res = keys.RegisterPrimary(id, combo, false);
            if (res == HotkeyRegisterResult.Registered) Log.Info("hotkey " + label + " (" + combo + "): registered");
            else if (res == HotkeyRegisterResult.Fallback)
            {
                shared.Add(combo);
                Log.Info("hotkey " + label + " (" + combo + "): in use by another app (err " + keys.LastErrorCode + "), using keyboard fallback");
            }
            else if (res == HotkeyRegisterResult.Failed)
            {
                bad.Add(combo);
                Log.Info("hotkey " + label + " (" + combo + "): failed (err " + keys.LastErrorCode + ")");
            }
        }

        public void OpenRecordingsSoon() { ui.Post(_ => OpenRecordings(null), null); }

        public void OpenRecordings(string select)
        {
            Updater.CheckSoon(cfg, false);
            try { lib.Open(select); } catch (Exception e) { Log.Info("recordings: " + e); Toast("Couldn't open Recordings: " + e.Message, true); }
        }

        void CheckUpdatesNow()
        {
            ThreadPool.QueueUserWorkItem(_ =>
            {
                string res = Updater.CheckNow(cfg);
                ui.Post(__ =>
                {
                    if (res.StartsWith("update:"))
                    {
                        Toast("ZergVOD " + res.Substring(7) + " is available! Opening Recordings to update.", false);
                        OpenRecordings(null);
                    }
                    else if (res.StartsWith("error:")) Toast("Couldn't check for updates (" + res.Substring(6) + ").", true);
                    else Toast("ZergVOD " + Program.Version + " is already up to date.", false);
                }, null);
            });
        }

        void Toast(string msg, bool error)
        {
            toastOpens = null;
            if (string.IsNullOrEmpty(msg)) return;
            tray.BalloonTipTitle = "ZergVOD";
            tray.BalloonTipText = msg.Length > 255 ? msg.Substring(0, 252) + "..." : msg;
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
            string tip = state == 2 ? "ZergVOD - recording" : state == 1 ? "ZergVOD - keeping the last " + Clip(cfg.BufferSeconds) : cfg.AutoArm ? "ZergVOD - waiting for Albion" : "ZergVOD - press " + cfg.HotkeyToggleSession + " to record";
            tray.Text = tip.Length > 63 ? tip.Substring(0, 60) + "..." : tip;
        }

        /// The ZergVOD mark: crossed swords (ZvZ) with a camera lens where they cross. In the tray the mark takes the
        /// taskbar's text colour and the lens carries the state: grey = waiting, green = buffering, red = session.
        public static Icon MakeIcon(int state, int size)
        {
            Color ink = Theme.TaskbarLight ? Color.FromArgb(32, 32, 32) : Color.FromArgb(240, 240, 240);
            Color c = state == 2 ? Color.FromArgb(240, 68, 68) : state == 1 ? Color.FromArgb(58, 196, 108) : Color.FromArgb(Theme.TaskbarLight ? 140 : 150, ink);
            using (var bmp = DrawMark(size, ink, c, state == 2, false))
            {
                IntPtr h = bmp.GetHicon();
                var ico = (Icon)Icon.FromHandle(h).Clone();
                DestroyIcon(h);
                return ico;
            }
        }

        public static readonly Color Gold = Color.FromArgb(226, 176, 74), Night = Color.FromArgb(20, 22, 28);

        public static Bitmap DrawMark(int size, Color ink, Color centre, bool recDot, bool tile)
        {
            var bmp = new Bitmap(size, size, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
            using (var g = Graphics.FromImage(bmp))
            {
                g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
                g.Clear(Color.Transparent);
                float s = size, o = 0;
                if (tile)
                {
                    float rad = s * 0.22f;
                    using (var path = new System.Drawing.Drawing2D.GraphicsPath())
                    {
                        path.AddArc(0, 0, rad * 2, rad * 2, 180, 90); path.AddArc(s - rad * 2 - 1, 0, rad * 2, rad * 2, 270, 90);
                        path.AddArc(s - rad * 2 - 1, s - rad * 2 - 1, rad * 2, rad * 2, 0, 90); path.AddArc(0, s - rad * 2 - 1, rad * 2, rad * 2, 90, 90);
                        path.CloseFigure();
                        using (var br = new SolidBrush(Night)) g.FillPath(br, path);
                    }
                    o = s * 0.06f; s -= 2 * o;
                }
                float cx = o + s / 2, cy = o + s / 2;
                // ZvZ: two crossed swords, with a camera lens where they cross. The lens centre carries the state.
                using (var oldTf = g.Transform)
                {
                    for (int k = 0; k < 2; k++)
                    {
                        g.TranslateTransform(cx, cy);
                        g.RotateTransform(k == 0 ? 45 : -45);
                        float len = s * 1.22f, bw = Math.Max(1.6f, s * 0.09f), tip = s * 0.14f;
                        float top = -len / 2, bottom = len / 2, guardY = bottom - s * 0.24f;
                        using (var br = new SolidBrush(ink))
                        {
                            // blade with a point
                            g.FillPolygon(br, new[] { new PointF(-bw / 2, top + tip), new PointF(0, top), new PointF(bw / 2, top + tip),
                                new PointF(bw / 2, guardY), new PointF(-bw / 2, guardY) });
                            // crossguard, grip, pommel
                            float gw = s * 0.30f, gh = Math.Max(1.5f, s * 0.07f);
                            g.FillRectangle(br, -gw / 2, guardY, gw, gh);
                            g.FillRectangle(br, -bw * 0.4f, guardY + gh, bw * 0.8f, s * 0.11f);
                            float pm = Math.Max(1.8f, s * 0.10f);
                            g.FillEllipse(br, -pm / 2, guardY + gh + s * 0.10f, pm, pm);
                        }
                        g.Transform = oldTf;
                    }
                }
                // the lens: a ring cut out of the swords, then the state in the middle
                float lr = s * 0.23f;
                using (var cut = new SolidBrush(tile ? Night : Color.Transparent))
                {
                    if (tile) g.FillEllipse(cut, cx - lr, cy - lr, lr * 2, lr * 2);
                    else { g.CompositingMode = System.Drawing.Drawing2D.CompositingMode.SourceCopy; g.FillEllipse(cut, cx - lr, cy - lr, lr * 2, lr * 2); g.CompositingMode = System.Drawing.Drawing2D.CompositingMode.SourceOver; }
                }
                float rw = Math.Max(1.5f, s * 0.075f), rr = lr - rw * 0.9f;
                using (var pen = new Pen(ink, rw)) g.DrawEllipse(pen, cx - rr, cy - rr, rr * 2, rr * 2);
                using (var br = new SolidBrush(centre))
                {
                    float d = rr * (recDot ? 1.15f : 1.0f);
                    g.FillEllipse(br, cx - d / 2, cy - d / 2, d, d);
                }
            }            return bmp;
        }

        /// Writes the app icon (gold on a dark tile) as a multi-size .ico with PNG frames. Used to make src\app.ico.
        public static void WriteAppIcon(string path)
        {
            int[] sizes = { 16, 24, 32, 48, 256 };
            var frames = new List<byte[]>();
            foreach (int z in sizes)
                using (var b = DrawMark(z, Gold, Gold, false, true))
                using (var ms = new MemoryStream())
                {
                    if (z >= 256) b.Save(ms, System.Drawing.Imaging.ImageFormat.Png);
                    else
                    {
                        // classic 32-bit DIB frame (older Windows code can't read PNG frames below 256)
                        var bw = new BinaryWriter(ms);
                        bw.Write(40); bw.Write(z); bw.Write(z * 2); bw.Write((short)1); bw.Write((short)32);
                        bw.Write(0); bw.Write(0); bw.Write(0); bw.Write(0); bw.Write(0); bw.Write(0);
                        for (int y = z - 1; y >= 0; y--)
                            for (int x = 0; x < z; x++) { var px = b.GetPixel(x, y); bw.Write(px.B); bw.Write(px.G); bw.Write(px.R); bw.Write(px.A); }
                        int maskRow = ((z + 31) / 32) * 4;
                        bw.Write(new byte[maskRow * z]);
                        bw.Flush();
                    }
                    frames.Add(ms.ToArray());
                }
            using (var fs = File.Create(path))
            using (var w = new BinaryWriter(fs))
            {
                w.Write((short)0); w.Write((short)1); w.Write((short)sizes.Length);
                int offset = 6 + 16 * sizes.Length;
                for (int i = 0; i < sizes.Length; i++)
                {
                    w.Write((byte)(sizes[i] >= 256 ? 0 : sizes[i])); w.Write((byte)(sizes[i] >= 256 ? 0 : sizes[i]));
                    w.Write((byte)0); w.Write((byte)0); w.Write((short)1); w.Write((short)32);
                    w.Write(frames[i].Length); w.Write(offset); offset += frames[i].Length;
                }
                foreach (var f in frames) w.Write(f);
            }
        }

        /// Draws the mark as a PNG (for the README and the Recordings page).
        public static void WriteMarkPng(string path, int size)
        {
            using (var b = DrawMark(size, Gold, Gold, false, true)) b.Save(path, System.Drawing.Imaging.ImageFormat.Png);
        }

        static string Friendly(string enc) { return Ff.FriendlyName(enc); }

        string StatusText()
        {
            if (rec.Armed) return (rec.InSession ? "Recording session" : "Keeping the last " + Clip(cfg.BufferSeconds)) + "  ·  " + Friendly(rec.EncoderName);
            if (Ff.Ffmpeg == null) return "FFmpeg missing - open Settings";
            return cfg.AutoArm ? "Waiting for Albion" : "Ready. Press " + cfg.HotkeyToggleSession + " to record";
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
            miArm.Visible = cfg.AutoArm && !(rec.Armed && gameSeen); // hotkey mode: "Record session" is the only switch
            miActivity.Visible = cfg.FeatActivities;
            if (cfg.FeatActivities)
                foreach (ToolStripItem it in miActivity.DropDownItems)
                {
                    var mi = it as ToolStripMenuItem;
                    if (mi != null) mi.Checked = string.Equals(mi.Tag as string, cfg.Activity, StringComparison.OrdinalIgnoreCase);
                }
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
        int nextFullScan = Environment.TickCount, startedAt = Environment.TickCount;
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
            if (Volatile.Read(ref busy) != 0) return;
            bool running = GameRunning();
            if (!rec.Tick())
            {
                if (running || manualArm) retryAtUtc = DateTime.UtcNow.AddSeconds(5); // window may not exist yet: retry
                if (!cfg.AutoArm && manualArm && !rec.RestartWanted)
                {
                    manualArm = false; gameSeen = false;
                    Toast("Recording stopped unexpectedly: " + (string.IsNullOrEmpty(rec.LastError) ? "encoder exited" : rec.LastError), true);
                }
            }
            if (!cfg.AutoArm && manualArm && rec.Armed)
            {
                // hotkey recording: when Albion closes, finish and save instead of recording an empty screen
                if (running) gameSeen = true;
                else if (gameSeen && Interlocked.CompareExchange(ref busy, 1, 0) == 0)
                {
                    gameSeen = false; manualArm = false;
                    hud.SetRecording(false);
                    hud.Flash("Saving...", StatusHud.Amber, 5000);
                    Background(() => { try { if (rec.InSession) rec.StopSession(); rec.Disarm(); } finally { Interlocked.Exchange(ref busy, 0); DrainPendingToggle(); } });
                    Toast("Albion closed: recording stopped and saved.", false);
                }
            }
            if (cfg.AutoArm && Ff.Ffmpeg != null)
            {
                if (running && !rec.Armed && DateTime.UtcNow >= retryAtUtc) { gameSeen = true; Arm(); }
                else if (!running && gameSeen && rec.Armed && !manualArm) { gameSeen = false; Disarm(); guard.Reset(); guardWarned = false; }
            }
            kb.Tick();
            if (rec.RestartWanted && Volatile.Read(ref busy) == 0 && !guard.Allow(Environment.TickCount))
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
            else if (rec.RestartWanted && Interlocked.CompareExchange(ref busy, 1, 0) == 0)
            {
                // window resized, windowed again, or fullscreen detected: restart capture
                Background(() =>
                {
                    try
                    {
                        bool resume = rec.ResumeSession; rec.ResumeSession = false;
                        rec.Disarm();
                        if (rec.Arm() && resume) rec.StartSession();
                    }
                    finally { Interlocked.Exchange(ref busy, 0); DrainPendingToggle(); }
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
            hud.SetRecording(rec.InSession);
            // waiting for Albion: tick every 5 s and keep memory trimmed; recording: every 2 s
            int want = rec.Armed || Volatile.Read(ref busy) != 0 ? 2000 : 5000;
            if (!trimmedAtStart && !rec.Armed && Environment.TickCount - startedAt > 5000 && Application.OpenForms.Count == 0) { trimmedAtStart = true; TrimMemory(); }
            if (timer.Interval != want) { timer.Interval = want; if (want == 5000) TrimMemory(); }
        }

        void Arm()
        {
            if (Interlocked.CompareExchange(ref busy, 1, 0) != 0) return;
            Background(() =>
            {
                try
                {
                    if (!rec.Arm()) { retryAtUtc = DateTime.UtcNow.AddSeconds(30); ui.Post(_ => Toast(rec.LastError, true), null); }
                    else { Log.Info("armed"); if (Activities.StartsSession(cfg) && !rec.InSession) rec.StartSession(); }
                }
                finally { Interlocked.Exchange(ref busy, 0); DrainPendingToggle(); }
            });
        }

        void Disarm()
        {
            if (Interlocked.CompareExchange(ref busy, 1, 0) != 0) return;
            Background(() => { try { rec.Disarm(); } finally { Interlocked.Exchange(ref busy, 0); DrainPendingToggle(); } });
        }

        void ToggleArm()
        {
            if (Volatile.Read(ref busy) != 0) return;
            if (rec.Armed) { manualArm = false; Disarm(); }
            else { manualArm = true; Arm(); }
        }

        void DrainPendingToggle()
        {
            if (Interlocked.Exchange(ref pendingToggle, 0) != 0)
                ui.Post(_ => ToggleSession(), null);
        }

        DateTime lastClipUtc = DateTime.MinValue;

        void SaveClip()
        {
            var nowUtc = DateTime.UtcNow;
            if ((nowUtc - lastClipUtc).TotalMilliseconds < 500) return;
            lastClipUtc = nowUtc;

            bool armed = rec.Armed;
            bool starting = Volatile.Read(ref busy) != 0;
            Log.Info("hotkey clip pressed (armed=" + armed + ", session=" + rec.InSession + ", busy=" + starting + ", autoArm=" + cfg.AutoArm + ")");
            if (!armed)
            {
                if (starting)
                {
                    if (cfg.ClipSound) Sfx.Play("marker");
                    hud.Flash("Starting up - press " + cfg.HotkeySaveClip + " in a moment", StatusHud.Amber, 2800);
                    return;
                }
                if (cfg.ClipSound) Sfx.Play("stop");
                hud.Flash(cfg.AutoArm
                    ? "Open Albion first to clip"
                    : "Not recording - press " + cfg.HotkeyToggleSession + " first", StatusHud.Amber, 3500);
                Toast(cfg.AutoArm
                    ? "Albion isn't open yet, so nothing is kept. " + cfg.HotkeySaveClip + " works once it is."
                    : "Not recording yet. Press " + cfg.HotkeyToggleSession + " to start, then " + cfg.HotkeySaveClip + " saves the last " + Clip(cfg.BufferSeconds) + ". To clip anytime without pressing " + cfg.HotkeyToggleSession + ", turn on \"Always keep the last " + Clip(cfg.BufferSeconds) + "\" in Settings.", true);
                return;
            }
            // Instant feedback on keypress (<5 ms RAM sound + HUD pill) instead of waiting for ffmpeg muxing.
            if (cfg.ClipSound) Sfx.Play("clip");
            hud.Flash("Saving clip...", StatusHud.Gold, 5000);
            Background(() =>
            {
                string p = rec.SaveClip(Activities.ClipSeconds(cfg));
                if (p == null) Log.Info("clip not saved: " + rec.LastError);
                ui.Post(_ =>
                {
                    if (p == null) { hud.Flash("Clip failed", StatusHud.Amber, 2600); if (cfg.ClipSound) Sfx.Play("stop"); }
                    Toast(p != null ? "Clip saved - click to watch" : rec.LastError, p == null);
                    toastOpens = p;
                }, null);
            });
        }

        void ToggleSession()
        {
            Log.Info("hotkey session pressed (armed=" + rec.Armed + ", session=" + rec.InSession + ", busy=" + (Volatile.Read(ref busy) != 0) + ")");
            if (Interlocked.CompareExchange(ref busy, 1, 0) != 0)
            {
                // Never silently drop Alt+F9 while stopping/restarting: queue one toggle and execute as soon as busy clears.
                Interlocked.Exchange(ref pendingToggle, 1);
                hud.Flash("Finishing...", StatusHud.Amber, 1800);
                return;
            }
            if (rec.InSession)
            {
                bool stopAll = !cfg.AutoArm && manualArm; // hotkey mode: the same key stops everything
                if (stopAll) { manualArm = false; gameSeen = false; }
                // Instant feedback on keypress (<5 ms sound, tray icon, and HUD pill)
                if (cfg.ClipSound) Sfx.Play("stop");
                hud.SetRecording(false);
                hud.Flash("Saving...", StatusHud.Amber, 6000);
                SetIcon(stopAll ? 0 : 1);
                Toast(stopAll ? "Recording stopped - saving..." : "Session stopped - saving...", false);
                Background(() =>
                {
                    try { rec.StopSession(); if (stopAll) rec.Disarm(); }
                    finally { Interlocked.Exchange(ref busy, 0); DrainPendingToggle(); }
                });
            }
            else
            {
                // When running silently in tray 24/7, ignore accidental Alt+F9 if Albion Online isn't open yet (zero ffmpeg spawn).
                if (!rec.Armed && string.IsNullOrEmpty(cfg.CaptureWindowExe)
                    && Environment.GetEnvironmentVariable("ZERGVOD_SCREEN") != "1"
                    && ProcessScan.FindRoot(cfg.GameExe) == 0)
                {
                    Interlocked.Exchange(ref busy, 0);
                    hud.Flash("Open Albion to record", StatusHud.Amber, 2000);
                    return;
                }
                // Instant feedback on keypress (<5 ms sound, tray icon, and HUD pill)
                if (cfg.ClipSound) Sfx.Play("start");
                hud.Flash("Starting...", StatusHud.Red, 4000);
                SetIcon(2);
                Background(() =>
                {
                    try
                    {
                        bool armedHere = false;
                        if (!rec.Armed)
                        {
                            if (!rec.Arm())
                            {
                                string err = string.IsNullOrEmpty(rec.LastError) ? "Could not start recording" : rec.LastError;
                                ui.Post(_ => { hud.SetRecording(false); hud.Flash("Rec failed", StatusHud.Amber, 2500); SetIcon(0); if (cfg.ClipSound) SystemSounds.Hand.Play(); Toast(err, true); }, null);
                                return;
                            }
                            manualArm = true;
                            armedHere = true;
                        }
                        if (rec.StartSession())
                        {
                            ui.Post(_ =>
                            {
                                hud.SetRecording(true);
                                hud.Flash("Recording", StatusHud.Red, 1300);
                                SetIcon(2);
                                Toast(cfg.AutoArm ? "Session recording started" : "Recording. " + cfg.HotkeySaveClip + " saves a clip, " + cfg.HotkeyToggleSession + " stops.", false);
                            }, null);
                        }
                        else
                        {
                            if (armedHere && !cfg.AutoArm) { rec.Disarm(); manualArm = false; }
                            string err = string.IsNullOrEmpty(rec.LastError) ? "Could not start session" : rec.LastError;
                            ui.Post(_ => { hud.SetRecording(false); hud.Flash("Rec failed", StatusHud.Amber, 2500); SetIcon(rec.Armed ? 1 : 0); if (cfg.ClipSound) SystemSounds.Hand.Play(); Toast(err, true); }, null);
                        }
                    }
                    finally { Interlocked.Exchange(ref busy, 0); DrainPendingToggle(); }
                });
            }
        }

        void Marker()
        {
            if (!rec.Armed)
            {
                hud.Flash("Not recording", StatusHud.Amber, 1600);
                return;
            }
            rec.AddMarker();
            if (cfg.ClipSound) Sfx.Play("marker");
            hud.Flash("Marker", StatusHud.Gold, 1400);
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
            try
            {
                open = new SettingsForm(cfg, StatusText(), welcome);
            }
            catch
            {
                open = null;
                RegisterKeys();
                throw;
            }
            open.RequestUninstall = () =>
            {
                if (rec.InSession || rec.Armed || rec.PendingSaves > 0)
                {
                    MessageBox.Show("Wait for recording/saving to finish before uninstalling ZergVOD.", "ZergVOD");
                    return;
                }
                if (Installer.UninstallSelf()) Quit();
            };
            open.Shown += (s, e) => { open.TopMost = true; open.Activate(); open.TopMost = false; }; // in front of Recordings
            open.FormClosed += (s, e) =>
            {
                bool saved = open.DialogResult == DialogResult.OK;
                bool restart = open.NeedsRestart;
                bool wantInstall = welcome && open.InstallToApps;
                open = null;
                if (!saved) { if (welcome) { cfg.FirstRunDone = true; if (cfg.StorageLimitGB == 0) cfg.StorageLimitGB = Storage.DefaultLimitGB(cfg); cfg.Save(Program.ConfigPath); } RegisterKeys(); return; }
                cfg.Save(Program.ConfigPath);
                if (wantInstall)
                {
                    string installErr;
                    if (Installer.InstallSelf(true, out installErr))
                    {
                        try
                        {
                            Process.Start(Installer.InstallPath, "--after-install " + Process.GetCurrentProcess().Id);
                            Quit();
                            return;
                        }
                        catch (Exception ex) { Log.Info("launch installed copy: " + ex.Message); }
                    }
                    else if (!string.IsNullOrEmpty(installErr))
                    {
                        Log.Info("self-install skipped: " + installErr);
                    }
                }
                RegisterKeys();
                Ff.Locate(cfg);
                if (restart) rec.ResetEncoder();
                if (!cfg.AutoArm && rec.Armed && !rec.InSession && !manualArm) Disarm();
                else if (restart && rec.Armed && !rec.InSession && Interlocked.CompareExchange(ref busy, 1, 0) == 0)
                {
                    Background(() =>
                    {
                        try
                        {
                            bool resume = rec.ResumeSession; rec.ResumeSession = false;
                            rec.Disarm();
                            if (rec.Arm() && resume) rec.StartSession();
                        }
                        finally { Interlocked.Exchange(ref busy, 0); DrainPendingToggle(); }
                    });
                }
                lastIconState = -1;
                SetIcon(!rec.Armed ? 0 : rec.InSession ? 2 : 1);
                hud.RefreshConfig();
                Toast(welcome ? "All set. " + StartHint() : restart && rec.InSession ? "Settings saved (applies on your next recording)" : "Settings saved", false);
            };
            open.Show();
        }

        void Quit()
        {
            Microsoft.Win32.SystemEvents.SessionEnding -= OnSessionEnding;
            timer.Stop();
            tray.Visible = false;
            try { hud.Dispose(); } catch { }
            lib.StopListening();
            if (rec.InSession) rec.StopSession();
            rec.Disarm();
            keys.Dispose();
            for (int i = 0; i < 1200 && rec.PendingSaves > 0; i++) Thread.Sleep(250); // let a session finish saving
            try { if (tray.Icon != null) tray.Icon.Dispose(); } catch { }
            try { if (tray.ContextMenuStrip != null) tray.ContextMenuStrip.Dispose(); } catch { }
            try { tray.Dispose(); } catch { }
            try { timer.Dispose(); } catch { }
            try { if (boldMenuFont != null) boldMenuFont.Dispose(); } catch { }
            ExitThread();
        }
    }

    /// Optional one-click self-install into %LOCALAPPDATA%\Programs\ZergVOD with Desktop + Start Menu shortcuts,
    /// so friends downloading ZergVOD.exe from the README get a clean permanent install without an installer wizard.
    static class Installer
    {
        [DllImport("shell32.dll")] static extern int SHGetKnownFolderPath(ref Guid rfid, uint flags, IntPtr token, out IntPtr ppszPath);
        static readonly Guid FOLDERID_Downloads = new Guid("374DE290-123F-4565-9164-39C4925E467B");

        public static string InstallPath
        {
            get { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "ZergVOD", "ZergVOD.exe"); }
        }

        public static string KnownDownloadsPath()
        {
            IntPtr p = IntPtr.Zero;
            try
            {
                Guid g = FOLDERID_Downloads;
                if (SHGetKnownFolderPath(ref g, 0, IntPtr.Zero, out p) == 0 && p != IntPtr.Zero)
                {
                    string s = Marshal.PtrToStringUni(p);
                    if (!string.IsNullOrEmpty(s)) return s;
                }
            }
            catch { }
            finally { if (p != IntPtr.Zero) Marshal.FreeCoTaskMem(p); }
            return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
        }

        public static bool IsInstalled(string exePath)
        {
            if (string.IsNullOrEmpty(exePath)) return false;
            try { return string.Equals(Path.GetFullPath(exePath), Path.GetFullPath(InstallPath), StringComparison.OrdinalIgnoreCase); }
            catch { return false; }
        }

        /// Suggest self-install when the user ran ZergVOD.exe straight from Downloads (including redirected/OneDrive Downloads) or Temp.
        public static bool ShouldSuggestInstall(string exePath)
        {
            if (string.IsNullOrEmpty(exePath) || IsInstalled(exePath)) return false;
            try
            {
                string dir = Path.GetFullPath(Path.GetDirectoryName(exePath)).TrimEnd('\\', '/');
                string knownDl = Path.GetFullPath(KnownDownloadsPath()).TrimEnd('\\', '/');
                string userDl = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads").TrimEnd('\\', '/');
                string temp = Path.GetFullPath(Path.GetTempPath()).TrimEnd('\\', '/');
                foreach (var root in new[] { knownDl, userDl, temp })
                {
                    if (string.IsNullOrEmpty(root)) continue;
                    if (string.Equals(dir, root, StringComparison.OrdinalIgnoreCase)
                        || dir.StartsWith(root + "\\", StringComparison.OrdinalIgnoreCase)) return true;
                }
                return false;
            }
            catch { return false; }
        }

        /// Cleanly removes Desktop/Start Menu shortcuts, Windows startup entry, and schedules removal of the installed app folder.
        /// Never deletes the user's recorded videos.
        public static bool UninstallSelf()
        {
            try
            {
                try
                {
                    using (var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", true))
                        if (k != null && k.GetValue("ZergVOD") != null) k.DeleteValue("ZergVOD");
                }
                catch { }
                foreach (var lnk in new[]
                {
                    Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "ZergVOD.lnk"),
                    Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "ZergVOD.lnk")
                })
                {
                    try { if (File.Exists(lnk)) File.Delete(lnk); } catch { }
                }
                string instDir = Path.GetDirectoryName(InstallPath);
                if (IsInstalled(Application.ExecutablePath))
                {
                    // ping works reliably without a console stdin (timeout.exe fails in winexe processes)
                    string cmd = "/c ping -n 3 127.0.0.1 >nul & del /f /q \"" + InstallPath + "\" & rmdir \"" + instDir + "\"";
                    Process.Start(new ProcessStartInfo("cmd.exe", cmd) { UseShellExecute = false, CreateNoWindow = true });
                }
                else if (File.Exists(InstallPath))
                {
                    try { File.Delete(InstallPath); Directory.Delete(instDir); } catch { }
                }
                Log.Info("uninstalled shortcuts and app binary (recordings preserved)");
                return true;
            }
            catch (Exception e) { Log.Info("uninstall failed: " + e.Message); return false; }
        }

        public static bool InstallSelf(bool desktopShortcut, out string error)
        {
            error = null;
            try
            {
                string src = Application.ExecutablePath, dst = InstallPath;
                Directory.CreateDirectory(Path.GetDirectoryName(dst));
                if (!IsInstalled(src))
                {
                    string tmp = dst + ".tmp";
                    File.Copy(src, tmp, true);
                    if (File.Exists(dst)) File.Delete(dst);
                    File.Move(tmp, dst);
                }
                string startMenu = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "ZergVOD.lnk");
                CreateShortcut(startMenu, dst);
                if (desktopShortcut)
                {
                    string desktop = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "ZergVOD.lnk");
                    CreateShortcut(desktop, dst);
                }
                // Update Windows startup path if already registered
                try
                {
                    using (var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", true))
                        if (k != null && k.GetValue("ZergVOD") != null)
                            k.SetValue("ZergVOD", "\"" + dst + "\" --background");
                }
                catch { }
                Log.Info("installed to " + dst);
                return true;
            }
            catch (Exception e)
            {
                error = e.Message;
                return false;
            }
        }

        public static void CreateShortcut(string lnkPath, string targetExe)
        {
            Type t = Type.GetTypeFromProgID("WScript.Shell");
            if (t == null) return;
            object shell = Activator.CreateInstance(t);
            try
            {
                object sc = t.InvokeMember("CreateShortcut", System.Reflection.BindingFlags.InvokeMethod, null, shell, new object[] { lnkPath });
                try
                {
                    Type st = sc.GetType();
                    st.InvokeMember("TargetPath", System.Reflection.BindingFlags.SetProperty, null, sc, new object[] { targetExe });
                    st.InvokeMember("WorkingDirectory", System.Reflection.BindingFlags.SetProperty, null, sc, new object[] { Path.GetDirectoryName(targetExe) });
                    st.InvokeMember("Description", System.Reflection.BindingFlags.SetProperty, null, sc, new object[] { "ZergVOD - Albion Online recorder and VOD reviewer" });
                    st.InvokeMember("IconLocation", System.Reflection.BindingFlags.SetProperty, null, sc, new object[] { targetExe + ",0" });
                    st.InvokeMember("Save", System.Reflection.BindingFlags.InvokeMethod, null, sc, null);
                }
                finally { Marshal.ReleaseComObject(sc); }
            }
            finally { Marshal.ReleaseComObject(shell); }
        }

        public static void AfterInstall(string[] args)
        {
            int ai = Array.IndexOf(args, "--after-install"), pid;
            if (ai >= 0 && ai + 1 < args.Length && int.TryParse(args[ai + 1], out pid))
                try { using (var p = Process.GetProcessById(pid)) p.WaitForExit(30000); } catch { }
        }
    }

    /// Four light UI chimes made with ElevenLabs Sound Effects (~22 KB together, MS ADPCM): ascending glass chime on start,
    /// descending chime on stop, airy sparkle ping on saved clip, and a soft tap for a marker.
    /// Preloaded into pinned RAM buffers and played via Win32 PlaySoundW (SND_MEMORY | SND_ASYNC) for <5 ms latency.
    static class Sfx
    {
        const uint SND_ASYNC = 0x0001, SND_NODEFAULT = 0x0002, SND_MEMORY = 0x0004;
        [DllImport("winmm.dll", SetLastError = false)]
        static extern bool PlaySound(IntPtr pszSound, IntPtr hmod, uint fdwSound);

        static readonly Dictionary<string, GCHandle> cache = new Dictionary<string, GCHandle>();

        static IntPtr LoadPtr(string name)
        {
            lock (cache)
            {
                GCHandle h;
                if (cache.TryGetValue(name, out h)) return h.AddrOfPinnedObject();
                using (var st = System.Reflection.Assembly.GetExecutingAssembly().GetManifestResourceStream("ZergVOD.sounds." + name + ".wav"))
                {
                    if (st == null) return IntPtr.Zero;
                    var bytes = new byte[st.Length];
                    int off = 0, n;
                    while (off < bytes.Length && (n = st.Read(bytes, off, bytes.Length - off)) > 0) off += n;
                    h = GCHandle.Alloc(bytes, GCHandleType.Pinned);
                    cache[name] = h;
                    return h.AddrOfPinnedObject();
                }
            }
        }

        public static void Preload()
        {
            foreach (var name in new[] { "start", "stop", "clip", "marker" })
                try { LoadPtr(name); } catch { }
        }

        public static void Play(string name)
        {
            try
            {
                IntPtr ptr = LoadPtr(name);
                if (ptr == IntPtr.Zero || !PlaySound(ptr, IntPtr.Zero, SND_MEMORY | SND_ASYNC | SND_NODEFAULT))
                    SystemSounds.Asterisk.Play();
            }
            catch (Exception e) { Log.Info("sound " + name + ": " + e.Message); SystemSounds.Asterisk.Play(); }
        }
    }
}
// The only window ZergVOD has. Built in code with native controls, themed to match Windows; opens instantly.
// Four pages (Recording, Hotkeys, Albion features, Storage) with an Advanced fold; first run asks only three things.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using Microsoft.Win32;

namespace ZergVOD
{
    class SettingsForm : Form
    {
        readonly Config cfg;
        readonly bool welcome;
        TextBox player, outDir, hkClip, hkSession, hkMarker, webhook;
        ComboBox server, quality, fps, clipLen, encoder, codec, outDev, micDev, micGain, sysGain, limit, keepDays, minFree, hudPos;
        List<string> outDevIds = new List<string>(), micDevIds = new List<string>();
        Toggle micMix, trGame, trDis, trTs, trMic, sound, showHud, startup, shrink, screenFb, ramBuf, autoRec, updates, installApps;
        ComboBox whPost;
        readonly Dictionary<string, Toggle> feats = new Dictionary<string, Toggle>();
        Label ffStatus, autoRecLabel;
        LinkLabel ffInstall, ffLocate;
        TableLayoutPanel rootLayout;
        Panel pageHost;
        Control[] pageList;
        Size baseHostSize;
        readonly float dpi;
        Icon appIcon;
        string pendingFfmpegPath;
        public bool NeedsRestart;
        public bool InstallToApps { get { return installApps != null && installApps.Checked; } }
        public Action RequestUninstall;
        public static int StartPage; // --settings <n>: open on that page (docs and checks)

        static readonly string[] Servers = { "americas", "europe", "asia" };
        static readonly int[] Qualities = { 25, 20, 16 };
        static readonly int[] Fpss = { 0, 30, 60 };
        static readonly int[] Lengths = { 30, 60, 120, 180, 300 };
        static readonly string[] Encoders = { "auto", "nvenc", "qsv", "amf", "mf", "x264" };
        static readonly string[] Codecs = { "auto", "h264", "hevc", "av1" };
        static readonly int[] MicGains = { -6, 0, 3, 6, 9, 12 };
        static readonly int[] SysGains = { -9, -6, -3, 0, 3 };
        static readonly int[] KeepDays = { 7, 14, 30, 90, 0 };
        static readonly int[] MinFree = { 2, 5, 10, 20 };
        static readonly string[] HudPositions = { "top-center", "top-left", "top-right", "bottom-left", "bottom-right" };
        int[] limits;
        const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";

        // name, label, one-line description
        static readonly string[][] Features =
        {
            new[] { "FeatReview", "Session review", "Kills and deaths become chapters and clips." },
            new[] { "FeatAutoClips", "Automatic kill and death clips", "Clips every kill and death on your killboard." },
            new[] { "FeatSilver", "Silver cost", "Gear value per fight from market prices." },
            new[] { "FeatStats", "Weak-spot stats", "What keeps killing you, across sessions." },
            new[] { "FeatBattles", "ZvZ battles", "Guild kills and deaths from battle reports." },
            new[] { "FeatComms", "Comms timing", "Who talked when. Voice levels only, no words." },
            new[] { "FeatActivities", "Activity presets", "Clip length and auto-session per activity." },
            new[] { "FeatDraw", "Drawing tools", "Draw calls, zones and roles on the video." },
            new[] { "FeatWebhook", "Discord webhook", "Posts kill and death cards to a channel." },
        };
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr h, int msg, IntPtr w, string l);

        int S(int px) { return (int)Math.Round(px * dpi); }

        public SettingsForm(Config cfg, string status, bool welcome)
        {
            this.cfg = cfg;
            this.welcome = welcome;
            using (var g = CreateGraphics()) dpi = g.DpiX / 96f;
            Text = welcome ? "Welcome to ZergVOD" : "ZergVOD settings";
            try { appIcon = Icon.ExtractAssociatedIcon(Application.ExecutablePath); Icon = appIcon; } catch { }
            Font = Theme.Body;
            BackColor = Theme.Bg; ForeColor = Theme.Text;
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = MinimizeBox = false;
            StartPosition = FormStartPosition.Manual;
            int suggested = Storage.DefaultLimitGB(cfg);
            limits = new[] { 20, 50, 100, 200, 500, 1000 }.Concat(new[] { suggested, cfg.StorageLimitGB }).Where(x => x > 0).Distinct().OrderBy(x => x).ToArray();
            int pad = S(24);

            var o = rootLayout = new TableLayoutPanel { ColumnCount = 1, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Location = new Point(pad, S(20)), BackColor = Theme.Bg };
            Controls.Add(o);
            Add(o, new Label { Text = welcome ? "Welcome to ZergVOD" : "ZergVOD", Font = Theme.Title, AutoSize = true, Margin = new Padding(0) });
            Add(o, new Label { Text = welcome ? "Three things and you're set. Everything else is in Settings later." : status, ForeColor = Theme.SubText, AutoSize = true, Margin = new Padding(0, S(2), 0, S(4)) });

            if (welcome)
            {
                var t = Column();
                Add(o, t);
                Section(t, "Your character");
                Hint(t, "Used to find your kills and deaths on the public killboard.");
                player = Field(t, "Character name", cfg.PlayerName, "In-game name");
                server = Combo(t, "Server", new[] { "Americas", "Europe", "Asia" }, Array.IndexOf(Servers, (cfg.Server ?? "").ToLowerInvariant()), 0);
                Section(t, "Storage");
                Hint(t, "Oldest recordings go to the Recycle Bin when ZergVOD passes this. Kept ones stay.");
                limit = Combo(t, "Use up to", limits.Select(x => x + " GB" + (x == suggested ? " (suggested)" : "")).ToArray(), Array.IndexOf(limits, cfg.StorageLimitGB > 0 ? cfg.StorageLimitGB : suggested), 0);
                Section(t, "Background recording");
                startup = ToggleRow(t, "Run silently in tray with Windows", true);
                Hint(t, "Idles at 0.01% CPU (~8 MB RAM) with no window open — just open Albion and press " + cfg.HotkeyToggleSession + " to record anytime.");
                if (!Installer.IsInstalled(Application.ExecutablePath))
                {
                    Section(t, "Install");
                    installApps = ToggleRow(t, "Add Desktop shortcut & install", Installer.ShouldSuggestInstall(Application.ExecutablePath));
                    Hint(t, "Copies ZergVOD to your Apps folder and adds Desktop + Start Menu shortcuts so you can delete the downloaded copy.");
                }
            }
            else
            {
                // left: page list, right: the page
                var body = new TableLayoutPanel { ColumnCount = 2, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = new Padding(0, S(14), 0, 0), BackColor = Theme.Bg };
                body.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(176)));
                body.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
                Add(o, body);
                var nav = new FlowLayoutPanel { FlowDirection = FlowDirection.TopDown, AutoSize = true, WrapContents = false, Margin = new Padding(0, S(8), S(20), 0), BackColor = Theme.Bg };
                body.Controls.Add(nav, 0, 0);
                var host = pageHost = new Panel { Margin = new Padding(0), BackColor = Theme.Bg };
                body.Controls.Add(host, 1, 0);
                var pages = pageList = new Control[] { RecordingPage(), HotkeysPage(), FeaturesPage(), StoragePage() };
                var names = new[] { "Recording", "Hotkeys", "Albion features", "Storage" };
                Size max = Size.Empty;
                foreach (var p in pages) { var sz = p.GetPreferredSize(Size.Empty); max = new Size(Math.Max(max.Width, sz.Width), Math.Max(max.Height, sz.Height)); }
                baseHostSize = max;
                host.Size = max;
                var buttons = new List<NavButton>();
                for (int i = 0; i < pages.Length; i++)
                {
                    var p = pages[i]; p.Location = Point.Empty; p.Visible = i == 0; host.Controls.Add(p);
                    var b = new NavButton(names[i], dpi) { Selected = i == 0, Margin = new Padding(0, 0, 0, S(2)) };
                    b.Click += (s, e) =>
                    {
                        foreach (var x in buttons) { x.Selected = x == s; x.Invalidate(); }
                        foreach (var x in pages) x.Visible = x == pages[buttons.IndexOf((NavButton)s)];
                        host.AutoScrollPosition = Point.Empty;
                        Refit();
                    };
                    buttons.Add(b); nav.Controls.Add(b);
                }
                if (StartPage > 0 && StartPage < buttons.Count) buttons[StartPage].PerformClick();
            }

            // footer: FFmpeg state on the left, actions on the right
            Add(o, new Panel { Height = 1, Dock = DockStyle.Fill, BackColor = Theme.Border, Margin = new Padding(0, S(24), 0, S(14)) });
            var foot = new TableLayoutPanel { ColumnCount = 2, AutoSize = true, Dock = DockStyle.Fill, Margin = new Padding(0) };
            foot.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100)); foot.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            Add(o, foot);
            var left = new FlowLayoutPanel { AutoSize = true, WrapContents = false, Margin = new Padding(0), Anchor = AnchorStyles.Left };
            ffStatus = new Label { AutoSize = true, ForeColor = Theme.SubText, Margin = new Padding(0, S(7), S(6), 0) };
            ffInstall = new LinkLabel { Text = "Install FFmpeg (one click)", AutoSize = true, Margin = new Padding(0, S(7), 0, 0) };
            StyleLink(ffInstall);
            ffInstall.LinkClicked += (s, e) => InstallFfmpeg();
            ffLocate = new LinkLabel { Text = "Locate...", AutoSize = true, Margin = new Padding(S(10), S(7), 0, 0) };
            StyleLink(ffLocate);
            ffLocate.LinkClicked += (s, e) =>
            {
                using (var d = new OpenFileDialog { Title = "Find ffmpeg.exe", Filter = "ffmpeg.exe|ffmpeg.exe" })
                    if (d.ShowDialog(this) == DialogResult.OK) { pendingFfmpegPath = d.FileName; UpdateFf(); Refit(); }
            };
            left.Controls.Add(ffStatus); left.Controls.Add(ffInstall); left.Controls.Add(ffLocate);
            var right = new FlowLayoutPanel { AutoSize = true, FlowDirection = FlowDirection.RightToLeft, WrapContents = false, Margin = new Padding(S(12), 0, 0, 0), Anchor = AnchorStyles.Right };
            var ok = new FlatBtn(welcome ? "Start" : "Save", true) { Margin = new Padding(S(8), 0, 0, 0), Height = S(32), MinimumSize = new Size(S(96), S(32)) };
            var cancel = new FlatBtn(welcome ? "Later" : "Cancel", false) { DialogResult = DialogResult.Cancel, Margin = new Padding(0), Height = S(32), MinimumSize = new Size(S(96), S(32)) };
            ok.Click += (s, e) => { if (!ValidateBeforeApply()) return; Apply(); DialogResult = DialogResult.OK; Close(); };
            cancel.Click += (s, e) => Close();
            right.Controls.Add(ok); right.Controls.Add(cancel);
            foot.Controls.Add(left, 0, 0);
            foot.Controls.Add(right, 1, 0);
            AcceptButton = ok; CancelButton = cancel;
            UpdateFf();
            Refit();
        }

        void Refit()
        {
            if (rootLayout == null) return;
            int pad = S(24);
            var wa = (IsHandleCreated ? Screen.FromControl(this) : Screen.FromPoint(Cursor.Position)).WorkingArea;
            int frameH = IsHandleCreated ? (Height - ClientSize.Height) : S(38);
            if (pageHost != null && pageList != null)
            {
                Control active = pageList.FirstOrDefault(p => p.Visible) ?? pageList[0];
                Size pgSz = active.GetPreferredSize(Size.Empty);
                int maxHostH = Math.Max(S(260), wa.Height - frameH - S(190));
                int wantW = Math.Max(baseHostSize.Width, pgSz.Width);
                int wantH = Math.Max(baseHostSize.Height, pgSz.Height);
                if (wantH > maxHostH)
                {
                    pageHost.AutoScroll = true;
                    pageHost.Size = new Size(wantW + SystemInformation.VerticalScrollBarWidth + S(8), maxHostH);
                }
                else
                {
                    pageHost.AutoScroll = false;
                    pageHost.AutoScrollPosition = Point.Empty;
                    pageHost.Size = new Size(wantW, wantH);
                }
            }
            var size = rootLayout.GetPreferredSize(Size.Empty);
            int cw = Math.Min(size.Width + 2 * pad, wa.Width - S(24));
            int ch = Math.Min(size.Height + S(20) + S(18), wa.Height - frameH - S(16));
            ClientSize = new Size(cw, ch);
            if (IsHandleCreated)
            {
                int nx = Math.Max(wa.Left, Math.Min(Left, wa.Right - Width));
                int ny = Math.Max(wa.Top, Math.Min(Top, wa.Bottom - Height));
                Location = new Point(nx, ny);
            }
        }

        static string Minutes(int s) { return s % 60 == 0 ? (s / 60) + (s == 60 ? " minute" : " minutes") : s + " seconds"; }

        void Add(TableLayoutPanel o, Control c) { o.RowCount++; o.Controls.Add(c, 0, o.RowCount - 1); }

        TableLayoutPanel RecordingPage()
        {
            var t = Column();
            Section(t, "Recording", true);
            quality = Combo(t, "Quality", new[] { "Balanced - smaller files", "High", "Ultra - large files" }, Array.IndexOf(Qualities, cfg.Quality), 1);
            fps = Combo(t, "Frame rate", new[] { "Automatic", "30 fps", "60 fps" }, Array.IndexOf(Fpss, cfg.Fps), 0);
            clipLen = Combo(t, "Clip length", new[] { "30 seconds", "1 minute", "2 minutes", "3 minutes", "5 minutes" }, Array.IndexOf(Lengths, cfg.BufferSeconds), 2);
            codec = Combo(t, "Format", new[] { "Automatic", "Compatible (H.264)", "Efficient (HEVC)", "Smallest (AV1, newer GPUs)" }, Array.IndexOf(Codecs, (cfg.Codec ?? "auto").ToLowerInvariant()), 0);
            Hint(t, "Automatic: AV1 if your graphics card records it, then HEVC if Windows can play it, else H.264. Per hour at High: H.264 about 4.4 GB, HEVC about 2.7 GB.");
            micMix = ToggleRow(t, "Include mic in the mix", cfg.MicInMix);
            startup = ToggleRow(t, "Run silently in tray with Windows", IsStartup());
            autoRec = ToggleRow(t, "Always keep the last " + Minutes(cfg.BufferSeconds) + " while Albion is open", cfg.AutoArm, out autoRecLabel);
            clipLen.SelectedIndexChanged += (s, e) => { if (autoRecLabel != null && clipLen.SelectedIndex >= 0) autoRecLabel.Text = "Always keep the last " + Minutes(Lengths[clipLen.SelectedIndex]) + " while Albion is open"; };
            Hint(t, "On (default): keeps the last " + Minutes(cfg.BufferSeconds) + " in RAM while Albion is open (0 SSD writes, ~4-5% GPU CPU; 0% when Albion is closed) so " + cfg.HotkeySaveClip + " saves a clip any time. Off: nothing records until you press " + cfg.HotkeyToggleSession + ".");
            updates = ToggleRow(t, "Tell me when a new version is out", cfg.CheckUpdates);

            var adv = Fold(t);
            encoder = Combo(adv, "Encoder", new[] { "Automatic", "NVIDIA NVENC", "Intel Quick Sync", "AMD AMF", "Windows Media Foundation", "CPU (x264)" }, Array.IndexOf(Encoders, (cfg.Encoder ?? "auto").ToLowerInvariant()), 0);
            outDev = DeviceCombo(adv, "Output audio", 0, cfg.OutputDeviceId, outDevIds, false);
            micDev = DeviceCombo(adv, "Microphone", 1, cfg.MicDeviceId, micDevIds, true);
            micGain = Combo(adv, "Mic boost", new[] { "-6 dB (quieter)", "0 dB (normal)", "+3 dB", "+6 dB (louder)", "+9 dB", "+12 dB (max)" }, Array.IndexOf(MicGains, cfg.MicGainDb), 1);
            sysGain = Combo(adv, "Game/system in mix", new[] { "-9 dB (much quieter)", "-6 dB (quieter)", "-3 dB", "0 dB (normal)", "+3 dB" }, Array.IndexOf(SysGains, cfg.SystemGainDb), 3);
            HintIn(adv, "USB/Bluetooth headsets (Plantronics, AirPods, etc.) can switch to call mode when their mic is opened. Pick your PC mic or None if game audio sounds different while recording.");
            var trGrid = new TableLayoutPanel { ColumnCount = 5, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = new Padding(0, S(4), 0, S(2)), BackColor = Theme.Bg };
            trGrid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(140)));
            trGrid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(44)));
            trGrid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(24)));
            trGrid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(140)));
            trGrid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(44)));
            trGame = CompactToggle(trGrid, 0, 0, "Albion track", cfg.TrackGame);
            trDis = CompactToggle(trGrid, 3, 0, "Discord track", cfg.TrackDiscord);
            trTs = CompactToggle(trGrid, 0, 1, "TeamSpeak track", cfg.TrackTeamSpeak);
            trMic = CompactToggle(trGrid, 3, 1, "Mic track", cfg.TrackMic);
            Span(adv, trGrid);
            HintIn(adv, "Mix is always recorded. Turn off isolated tracks you don't use (such as TeamSpeak) to lower CPU usage and file size.");
            screenFb = ToggleRow(adv, "Record the screen in exclusive fullscreen", cfg.ScreenFallback);
            HintIn(adv, "Used only when Albion's picture comes through black. Other windows are blacked out on the GPU when you alt-tab, at the same low CPU cost as Windowed Fullscreen.");
            ramBuf = ToggleRow(adv, "Keep replay buffer in RAM (zero SSD wear)", cfg.RamBuffer);
            HintIn(adv, "Holds the rolling replay ring in memory (~120 MB) with zero disk writes until you save a clip or start a session. Automatically uses disk for 10-minute auto-clip rings.");
            var audioRow = new FlowLayoutPanel { AutoSize = true, WrapContents = false, Margin = new Padding(0, S(10), 0, 0), BackColor = Theme.Bg };
            var testAudio = new LinkLabel { Text = "Test audio", AutoSize = true, Margin = new Padding(0, 0, S(18), 0) };
            StyleLink(testAudio);
            testAudio.LinkClicked += async (s, e) =>
            {
                testAudio.Enabled = false; testAudio.Text = "Listening (1.5 s)..."; Refit();
                string oid = outDev.SelectedIndex >= 0 && outDev.SelectedIndex < outDevIds.Count ? outDevIds[outDev.SelectedIndex] : "";
                string mid = micDev.SelectedIndex >= 0 && micDev.SelectedIndex < micDevIds.Count ? micDevIds[micDev.SelectedIndex] : "";
                string report;
                try { report = await System.Threading.Tasks.Task.Run(() => AudioEngine.ProbeLive(cfg, oid, mid)); }
                catch (Exception ex) { report = "Audio check failed: " + ex.Message; }
                if (IsDisposed) return;
                testAudio.Enabled = true; testAudio.Text = "Test audio"; Refit();
                MessageBox.Show(this, report, "ZergVOD audio check");
            };
            var tune = new LinkLabel { Text = "Fine-tune audio sync", AutoSize = true, Margin = new Padding(0) };
            StyleLink(tune);
            tune.LinkClicked += async (s, e) =>
            {
                tune.Enabled = false; tune.Text = "Listening for the test tone..."; Refit();
                string oid = outDev.SelectedIndex >= 0 && outDev.SelectedIndex < outDevIds.Count ? outDevIds[outDev.SelectedIndex] : "";
                int selFps = fps.SelectedIndex >= 0 && fps.SelectedIndex < Fpss.Length ? Fpss[fps.SelectedIndex] : cfg.Fps;
                var testCfg = new Config { OutputDeviceId = oid, Fps = selFps, GameExe = cfg.GameExe, SystemAudioAdvanceMs = cfg.SystemAudioAdvanceMs, GameAudioAdvanceMs = cfg.GameAudioAdvanceMs };
                string msg;
                try { msg = await System.Threading.Tasks.Task.Run(() => AudioSync.Calibrate(testCfg)); }
                catch (Exception ex) { msg = "Audio sync check failed: " + ex.Message; }
                if (IsDisposed) return;
                tune.Enabled = true; tune.Text = "Fine-tune audio sync"; Refit();
                MessageBox.Show(this, msg, "ZergVOD");
            };
            audioRow.Controls.Add(testAudio); audioRow.Controls.Add(tune);
            Span(adv, audioRow);
            HintIn(adv, "Test audio checks your speakers, mic, and running apps (speak during the test to verify mic signal). Audio sync is already aligned from capture clocks; fine-tune measures any extra headset delay.");
            return t;
        }

        ComboBox DeviceCombo(TableLayoutPanel t, string label, int dataFlow, string currentId, List<string> ids, bool allowNone)
        {
            ids.Clear();
            var names = new List<string> { "Windows default" };
            ids.Add("");
            int sel = 0;
            if (allowNone)
            {
                if (string.Equals(currentId, "none", StringComparison.OrdinalIgnoreCase)) sel = ids.Count;
                ids.Add("none");
                names.Add("None (off - keeps headset Hi-Fi)");
            }
            foreach (var d in CaptureSource.ListDevices(dataFlow))
            {
                if (!string.IsNullOrEmpty(currentId) && string.Equals(d.Key, currentId, StringComparison.OrdinalIgnoreCase)) sel = ids.Count;
                ids.Add(d.Key);
                names.Add(d.Value);
            }
            if (!string.IsNullOrEmpty(currentId) && sel == 0)
            {
                sel = ids.Count;
                ids.Add(currentId);
                names.Add("Saved device (disconnected)");
            }
            return Combo(t, label, names.ToArray(), sel, 0);
        }

        TableLayoutPanel HotkeysPage()
        {
            var t = Column();
            Section(t, "Hotkeys", true);
            Hint(t, "Click a box, then press the keys. Backspace clears.");
            hkClip = Hotkey(t, "Save clip", cfg.HotkeySaveClip);
            hkSession = Hotkey(t, "Start or stop session", cfg.HotkeyToggleSession);
            hkMarker = Hotkey(t, "Add marker", cfg.HotkeyMarker);
            sound = ToggleRow(t, "Sound on start, stop, clip and marker", cfg.ClipSound);
            showHud = ToggleRow(t, "On-screen recording indicator", cfg.ShowHud);
            hudPos = Combo(t, "Indicator position", new[] { "Top center", "Top left", "Top right", "Bottom left", "Bottom right" }, Array.IndexOf(HudPositions, (cfg.HudPosition ?? "top-center").ToLowerInvariant()), 0);
            hudPos.Enabled = showHud.Checked;
            showHud.CheckedChanged += (s, e) => { hudPos.Enabled = showHud.Checked; hudPos.Invalidate(); };
            Hint(t, "Shows a small click-through REC pill on Albion's monitor while recording and brief save alerts (never hooks Albion).");
            return t;
        }

        Control FeaturesPage()
        {
            var page = new TableLayoutPanel { ColumnCount = 1, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = new Padding(0), BackColor = Theme.Bg };
            var t = Column();
            page.Controls.Add(t, 0, 0);
            Section(t, "Albion features", true);
            Hint(t, "All optional. Public Albion data only; the game is never touched.");
            player = Field(t, "Character name", cfg.PlayerName, "In-game name");
            server = Combo(t, "Server", new[] { "Americas", "Europe", "Asia" }, Array.IndexOf(Servers, (cfg.Server ?? "").ToLowerInvariant()), 0);
            // two columns of feature switches
            var grid = new TableLayoutPanel { ColumnCount = 5, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = new Padding(0, S(14), 0, 0), BackColor = Theme.Bg };
            grid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(270)));
            grid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(44)));
            grid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(28)));
            grid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(270)));
            grid.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(44)));
            page.Controls.Add(grid, 0, 1);
            var pi = typeof(Config);
            for (int k = 0; k < Features.Length; k++)
            {
                var f = Features[k];
                feats[f[0]] = FeatureCell(grid, (k % 2) * 3, k / 2, f[1], f[2], (bool)pi.GetProperty(f[0]).GetValue(cfg, null));
            }
            var w = Column();
            page.Controls.Add(w, 0, 2);
            w.Margin = new Padding(0, S(8), 0, 0);
            webhook = Field(w, "Webhook URL", cfg.WebhookUrl, "https://discord.com/api/webhooks/...");
            whPost = Combo(w, "Post", new[] { "Kills and deaths", "Kills only", "Deaths only" }, cfg.WebhookKills && cfg.WebhookDeaths ? 0 : cfg.WebhookKills ? 1 : cfg.WebhookDeaths ? 2 : 0, 0);
            Action sync = () =>
            {
                bool on = feats["FeatWebhook"].Checked;
                webhook.ReadOnly = !on;
                webhook.ForeColor = on ? Theme.Text : Theme.SubText;
                webhook.BackColor = Theme.Surface;
                whPost.Enabled = on;
                whPost.Invalidate();
                webhook.Parent.Invalidate();
            };
            feats["FeatWebhook"].CheckedChanged += (s, e) => sync();
            sync();
            return page;
        }

        Toggle FeatureCell(TableLayoutPanel grid, int col, int row, string label, string desc, bool value)
        {
            var box = new TableLayoutPanel { ColumnCount = 1, AutoSize = true, Margin = new Padding(0, S(6), S(4), S(6)), BackColor = Theme.Bg };
            var l = new Label { Text = label, AutoSize = true, Margin = new Padding(0) };
            var d = new Label { Text = desc, AutoSize = true, Font = Theme.Small, ForeColor = Theme.SubText, MaximumSize = new Size(S(266), 0), Margin = new Padding(0, S(1), 0, 0) };
            box.Controls.Add(l, 0, 0); box.Controls.Add(d, 0, 1);
            var tg = new Toggle { Checked = value, Size = new Size(S(40), S(20)), Anchor = AnchorStyles.Right | AnchorStyles.Top, AccessibleName = label, AccessibleDescription = desc, Margin = new Padding(0, S(8), 0, 0) };
            l.Click += (s, e) => tg.Checked = !tg.Checked;
            while (grid.RowCount <= row) grid.RowCount++;
            grid.Controls.Add(box, col, row);
            grid.Controls.Add(tg, col + 1, row);
            return tg;
        }
        TableLayoutPanel StoragePage()
        {
            var t = Column();
            Section(t, "Storage", true);
            Hint(t, "Removed recordings go to the Recycle Bin. Kept ones (star in Recordings) are never removed.");
            outDir = Field(t, "Save recordings to", cfg.ResolvedOutputDir, null);
            var browse = new LinkLabel { Text = "Change folder...", AutoSize = true, Margin = new Padding(0, S(4), 0, 0) };
            StyleLink(browse);
            browse.LinkClicked += (s, e) => { using (var d = new FolderBrowserDialog { SelectedPath = outDir.Text }) if (d.ShowDialog(this) == DialogResult.OK) outDir.Text = d.SelectedPath; };
            t.RowCount++; t.Controls.Add(browse, 1, t.RowCount - 1);
            int suggested = Storage.DefaultLimitGB(cfg);
            limit = Combo(t, "Use up to", limits.Select(x => x + " GB" + (x == suggested ? " (suggested)" : "")).ToArray(), Array.IndexOf(limits, cfg.StorageLimitGB > 0 ? cfg.StorageLimitGB : suggested), 0);
            keepDays = Combo(t, "Delete sessions after", new[] { "7 days", "14 days", "30 days", "90 days", "Never" }, Array.IndexOf(KeepDays, cfg.SessionKeepDays), 1);
            Hint(t, "Clips are kept until the storage limit needs the space.");
            var adv = Fold(t);
            minFree = Combo(adv, "Stop a session below", new[] { "2 GB free", "5 GB free", "10 GB free", "20 GB free" }, Array.IndexOf(MinFree, cfg.MinFreeGB), 1);
            shrink = ToggleRow(adv, "Shrink old sessions (AV1 / HEVC)", cfg.ShrinkOldSessions);
            HintIn(adv, "When your PC is idle, plugged in, and Albion is closed, compresses older un-starred H.264 sessions to AV1 (or HEVC). Pauses immediately if Albion opens.");
            var uninst = new LinkLabel { Text = "Uninstall ZergVOD...", AutoSize = true, Margin = new Padding(0, S(10), 0, 0) };
            uninst.LinkColor = Theme.Rec; uninst.ActiveLinkColor = Theme.Rec; uninst.VisitedLinkColor = Theme.Rec;
            uninst.LinkBehavior = LinkBehavior.HoverUnderline;
            uninst.LinkClicked += (s, e) =>
            {
                if (MessageBox.Show(this, "Remove ZergVOD, its Desktop/Start Menu shortcuts, and Windows startup entry?\n\nYour recorded videos in " + cfg.ResolvedOutputDir + " will NOT be deleted.", "Uninstall ZergVOD", MessageBoxButtons.YesNo, MessageBoxIcon.Question) == DialogResult.Yes)
                {
                    DialogResult = DialogResult.Cancel;
                    Close();
                    if (RequestUninstall != null) RequestUninstall();
                }
            };
            Span(adv, uninst);
            return t;
        }

        /// "Advanced" link that shows or hides the rows added to the returned panel.
        TableLayoutPanel Fold(TableLayoutPanel t)
        {
            var link = new LinkLabel { Text = "Advanced ▸", AutoSize = true, Margin = new Padding(0, S(18), 0, S(4)) };
            StyleLink(link);
            Span(t, link);
            var inner = Column();
            inner.Visible = false;
            Span(t, inner);
            link.LinkClicked += (s, e) => { inner.Visible = !inner.Visible; link.Text = "Advanced " + (inner.Visible ? "▾" : "▸"); Refit(); };
            return inner;
        }

        void HintIn(TableLayoutPanel t, string text)
        {
            Span(t, new Label { Text = text, Font = Theme.Small, ForeColor = Theme.SubText, AutoSize = true, MaximumSize = new Size(S(400), 0), Margin = new Padding(0, 0, 0, S(6)) });
        }

        bool ValidateBeforeApply()
        {
            if (welcome) return true;
            // Catch duplicate hotkeys before closing so user can fix them in place.
            var bound = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var h in new[] { hkClip.Text, hkSession.Text, hkMarker.Text })
            {
                if (string.IsNullOrEmpty(h) || h == "None") continue;
                if (!bound.Add(h))
                {
                    MessageBox.Show(this, "Two hotkeys are both set to " + h + ". Give each action a different hotkey (or clear one with Backspace).", "ZergVOD");
                    return false;
                }
            }
            if (feats["FeatWebhook"].Checked && !Webhook.Valid(webhook.Text.Trim()))
            {
                MessageBox.Show(this, "That doesn't look like a Discord webhook URL.\n\nIn Discord: channel settings > Integrations > Webhooks > Copy Webhook URL.\n\nFix the URL or turn off Discord webhook before saving.", "ZergVOD");
                return false;
            }
            string dir = outDir.Text.Trim();
            if (dir.Length > 0)
            {
                try { Path.GetFullPath(dir); }
                catch
                {
                    MessageBox.Show(this, "The recordings folder path isn't valid. Pick a valid folder before saving.", "ZergVOD");
                    return false;
                }
            }
            return true;
        }

        void Apply()
        {
            if (!string.IsNullOrEmpty(pendingFfmpegPath)) { cfg.FfmpegPath = pendingFfmpegPath; Ff.Ffmpeg = null; }
            if (welcome)
            {
                cfg.PlayerName = player.Text.Trim();
                cfg.Server = Servers[Math.Max(0, server.SelectedIndex)];
                cfg.StorageLimitGB = limits[Math.Max(0, limit.SelectedIndex)];
                cfg.FirstRunDone = true;
                if (startup != null) SetStartup(startup.Checked);
                return;
            }
            int q = Qualities[Math.Max(0, quality.SelectedIndex)], f = Fpss[Math.Max(0, fps.SelectedIndex)], len = Lengths[Math.Max(0, clipLen.SelectedIndex)];
            string enc = Encoders[Math.Max(0, encoder.SelectedIndex)], cod = Codecs[Math.Max(0, codec.SelectedIndex)];
            string oid = outDev.SelectedIndex >= 0 && outDev.SelectedIndex < outDevIds.Count ? outDevIds[outDev.SelectedIndex] : "";
            string mid = micDev.SelectedIndex >= 0 && micDev.SelectedIndex < micDevIds.Count ? micDevIds[micDev.SelectedIndex] : "";
            int mg = MicGains[Math.Max(0, micGain.SelectedIndex)], sg = SysGains[Math.Max(0, sysGain.SelectedIndex)];
            bool autoClips = feats["FeatAutoClips"].Checked, comms = feats["FeatComms"].Checked;
            NeedsRestart = q != cfg.Quality || f != cfg.Fps || len != cfg.BufferSeconds || micMix.Checked != cfg.MicInMix || enc != (cfg.Encoder ?? "auto").ToLowerInvariant()
                || cod != (cfg.Codec ?? "auto").ToLowerInvariant() || autoClips != cfg.FeatAutoClips || comms != cfg.FeatComms
                || oid != (cfg.OutputDeviceId ?? "") || mid != (cfg.MicDeviceId ?? "")
                || mg != cfg.MicGainDb || sg != cfg.SystemGainDb
                || trGame.Checked != cfg.TrackGame || trDis.Checked != cfg.TrackDiscord || trTs.Checked != cfg.TrackTeamSpeak || trMic.Checked != cfg.TrackMic
                || ramBuf.Checked != cfg.RamBuffer;
            cfg.Encoder = enc; cfg.Codec = cod; cfg.OutputDeviceId = oid; cfg.MicDeviceId = mid;
            cfg.MicGainDb = mg; cfg.SystemGainDb = sg;
            cfg.TrackGame = trGame.Checked; cfg.TrackDiscord = trDis.Checked; cfg.TrackTeamSpeak = trTs.Checked; cfg.TrackMic = trMic.Checked;
            cfg.RamBuffer = ramBuf.Checked;
            cfg.Quality = q; cfg.Fps = f; cfg.BufferSeconds = len; cfg.MicInMix = micMix.Checked; cfg.AutoArm = autoRec.Checked; cfg.CheckUpdates = updates.Checked;
            cfg.HotkeySaveClip = hkClip.Text; cfg.HotkeyToggleSession = hkSession.Text; cfg.HotkeyMarker = hkMarker.Text;
            cfg.ClipSound = sound.Checked;
            cfg.ShowHud = showHud.Checked;
            cfg.HudPosition = HudPositions[Math.Max(0, hudPos.SelectedIndex)];
            cfg.PlayerName = player.Text.Trim();
            cfg.Server = Servers[Math.Max(0, server.SelectedIndex)];
            foreach (var kv in feats) typeof(Config).GetProperty(kv.Key).SetValue(cfg, kv.Value.Checked, null);
            cfg.WebhookUrl = webhook.Text.Trim(); cfg.WebhookKills = whPost.SelectedIndex != 2; cfg.WebhookDeaths = whPost.SelectedIndex != 1;
            cfg.StorageLimitGB = limits[Math.Max(0, limit.SelectedIndex)];
            cfg.SessionKeepDays = KeepDays[Math.Max(0, keepDays.SelectedIndex)];
            cfg.MinFreeGB = MinFree[Math.Max(0, minFree.SelectedIndex)];
            cfg.ShrinkOldSessions = shrink.Checked;
            cfg.ScreenFallback = screenFb.Checked;
            string def = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyVideos), "ZergVOD");
            cfg.OutputDir = string.Equals(outDir.Text.Trim(), def, StringComparison.OrdinalIgnoreCase) ? "" : outDir.Text.Trim();
            SetStartup(startup.Checked);
        }

        static bool IsStartup()
        {
            try { using (var k = Registry.CurrentUser.OpenSubKey(RunKey)) return k != null && k.GetValue("ZergVOD") != null; }
            catch { return false; }
        }

        static void SetStartup(bool on)
        {
            try
            {
                using (var k = Registry.CurrentUser.CreateSubKey(RunKey))
                {
                    if (k == null) return;
                    if (on) k.SetValue("ZergVOD", "\"" + Application.ExecutablePath + "\" --background");
                    else if (k.GetValue("ZergVOD") != null) k.DeleteValue("ZergVOD");
                }
            }
            catch (Exception e) { Log.Info("startup registry: " + e.Message); }
        }

        /// Settings page tab on the left: accent bar and soft fill when selected.
        class NavButton : Control
        {
            public void PerformClick() { OnClick(EventArgs.Empty); }
            public bool Selected;
            readonly float dpi;
            bool hover;
            public NavButton(string text, float dpi)
            {
                this.dpi = dpi;
                Text = text; Font = Theme.Body;
                SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint | ControlStyles.Selectable, true);
                Size = new Size((int)(160 * dpi), (int)(36 * dpi));
                Cursor = Cursors.Hand;
                TabStop = true;
                AccessibleRole = AccessibleRole.PageTab;
            }
            protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
            protected override void OnMouseLeave(EventArgs e) { hover = false; Invalidate(); base.OnMouseLeave(e); }
            protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
            protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
            protected override void OnKeyDown(KeyEventArgs e) { if (e.KeyCode == Keys.Space || e.KeyCode == Keys.Enter) OnClick(EventArgs.Empty); base.OnKeyDown(e); }
            protected override void OnPaint(PaintEventArgs e)
            {
                var g = e.Graphics;
                g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
                g.Clear(Theme.Bg);
                var r = new Rectangle(0, 0, Width - 1, Height - 1);
                if (Selected || hover)
                    using (var b = new SolidBrush(Selected ? Theme.Hover : Theme.Mix(Theme.Bg, Theme.Hover, 0.6)))
                    using (var path = Round(r, (int)(6 * dpi))) g.FillPath(b, path);
                if (Selected) using (var a = new SolidBrush(Theme.Accent)) using (var bar = Round(new Rectangle(0, (int)(10 * dpi), (int)(3 * dpi), Height - (int)(20 * dpi)), (int)(2 * dpi))) g.FillPath(a, bar);
                TextRenderer.DrawText(g, Text, Font, new Rectangle((int)(14 * dpi), 0, Width, Height), Theme.Text, TextFormatFlags.VerticalCenter | TextFormatFlags.Left);
                if (Focused && ShowFocusCues) using (var p = new Pen(Theme.Accent)) g.DrawRectangle(p, r);
            }
            static System.Drawing.Drawing2D.GraphicsPath Round(Rectangle r, int rad)
            {
                var p = new System.Drawing.Drawing2D.GraphicsPath();
                int d = Math.Max(1, rad * 2);
                p.AddArc(r.X, r.Y, d, d, 180, 90); p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
                p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90); p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
                p.CloseFigure();
                return p;
            }
        }

        protected override void OnHandleCreated(EventArgs e) { base.OnHandleCreated(e); Theme.ApplyFrame(Handle, false); }
        protected override void OnShown(EventArgs e) { base.OnShown(e); Activate(); ActiveControl = null; }
        protected override void OnLoad(EventArgs e)
        {
            base.OnLoad(e);
            var wa = Screen.FromPoint(Cursor.Position).WorkingArea; // center in the usable area so the buttons are never under the taskbar
            Location = new Point(wa.Left + Math.Max(0, (wa.Width - Width) / 2), wa.Top + Math.Max(0, (wa.Height - Height) / 2));
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing && appIcon != null) { appIcon.Dispose(); appIcon = null; }
            base.Dispose(disposing);
        }

        TableLayoutPanel Column()
        {
            var c = new TableLayoutPanel { ColumnCount = 2, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = new Padding(0), BackColor = Theme.Bg };
            c.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(170)));
            c.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(240)));
            return c;
        }

        void UpdateFf()
        {
            bool found;
            bool tooOld = false;
            if (!string.IsNullOrEmpty(pendingFfmpegPath))
            {
                string dir = Path.GetDirectoryName(pendingFfmpegPath) ?? "";
                bool hasBoth = File.Exists(pendingFfmpegPath) && File.Exists(Path.Combine(dir, "ffprobe.exe"));
                if (hasBoth)
                {
                    string o;
                    found = Ff.Run(pendingFfmpegPath, "-hide_banner -filters", out o, 8000) == 0 && o.Contains("gfxcapture");
                    tooOld = !found;
                }
                else found = false;
            }
            else { found = Ff.Ffmpeg != null || Ff.Locate(cfg); tooOld = Ff.TooOld; }
            if (welcome) ((Control)AcceptButton).Enabled = found;
            ffStatus.Text = found ? "FFmpeg ready" : tooOld ? "FFmpeg is too old (needs 8.1+ with ffprobe)." : "FFmpeg is needed to record.";
            ffStatus.ForeColor = found ? Theme.SubText : Theme.Rec;
            ffInstall.Visible = ffLocate.Visible = !found;
        }

        async void InstallFfmpeg()
        {
            ffInstall.Enabled = false;
            ffLocate.Enabled = false;
            ffStatus.Text = "Downloading FFmpeg...";
            ffStatus.ForeColor = Theme.SubText;
            string err = null;
            try
            {
                bool ok = await System.Threading.Tasks.Task.Run(() =>
                {
                    // Direct official download first: shows live % progress, needs no admin/UAC or winget/Store,
                    // works identically on all Windows 10/11 PCs, and extracts cleanly into %LOCALAPPDATA%\ZergVOD\ffmpeg\bin.
                    if (Ff.DownloadOfficial(cfg, msg =>
                    {
                        try { if (!IsDisposed && IsHandleCreated) BeginInvoke((Action)(() => { if (!IsDisposed) ffStatus.Text = msg; })); }
                        catch { }
                    })) return true;
                    try
                    {
                        try { if (!IsDisposed && IsHandleCreated) BeginInvoke((Action)(() => { if (!IsDisposed) ffStatus.Text = "Trying winget..."; })); } catch { }
                        using (var p = Process.Start(new ProcessStartInfo("winget.exe", "install -e --id Gyan.FFmpeg --source winget --accept-source-agreements --accept-package-agreements --disable-interactivity") { UseShellExecute = false, CreateNoWindow = true }))
                        {
                            if (!p.WaitForExit(120000)) { try { p.Kill(); } catch { } return false; }
                            if (p.ExitCode == 0 && Ff.Locate(cfg)) return true;
                        }
                    }
                    catch (Exception we) { Log.Info("winget fallback unavailable (" + we.Message + ")"); }
                    return false;
                });
                if (IsDisposed) return;
                if (!ok) err = "Automatic install did not find a compatible FFmpeg build.";
            }
            catch (Exception ex) { err = ex.Message; }
            if (IsDisposed) return;
            ffInstall.Enabled = true;
            ffLocate.Enabled = true;
            UpdateFf();
            if (Ff.Ffmpeg != null && welcome) ((Control)AcceptButton).Focus();
            if (Ff.Ffmpeg == null)
            {
                ffStatus.Text = "FFmpeg install failed. Retry or use Locate.";
                MessageBox.Show(this, "Couldn't install FFmpeg automatically" + (err != null ? " (" + err + ")" : "") + ".\n\nDownload FFmpeg essentials from gyan.dev and put ffmpeg.exe and ffprobe.exe next to ZergVOD.exe, or use Locate...", "ZergVOD");
            }
        }

        // ---------- layout helpers ----------
        static void StyleLink(LinkLabel l)
        {
            l.LinkColor = Theme.Accent; l.ActiveLinkColor = Theme.AccentHover; l.VisitedLinkColor = Theme.Accent;
            l.LinkBehavior = LinkBehavior.HoverUnderline;
        }

        void Span(TableLayoutPanel t, Control c)
        {
            t.RowCount++;
            t.Controls.Add(c, 0, t.RowCount - 1);
            t.SetColumnSpan(c, 2);
        }

        void Section(TableLayoutPanel t, string text) { Section(t, text, false); }
        void Section(TableLayoutPanel t, string text, bool first)
        {
            Span(t, new Label { Text = text, Font = Theme.Heading, AutoSize = true, Margin = new Padding(0, first ? S(4) : S(22), 0, S(6)) });
        }

        void Hint(TableLayoutPanel t, string text)
        {
            Span(t, new Label { Text = text, Font = Theme.Small, ForeColor = Theme.SubText, AutoSize = true, MaximumSize = new Size(S(400), 0), Margin = new Padding(0, 0, 0, S(6)) });
        }

        Label RowLabel(string s) { return new Label { Text = s, AutoSize = true, Anchor = AnchorStyles.Left, Margin = new Padding(0, S(4), S(12), S(4)) }; }

        void Row(TableLayoutPanel t, string label, Control field)
        {
            t.RowCount++;
            t.Controls.Add(RowLabel(label), 0, t.RowCount - 1);
            field.Margin = new Padding(0, S(4), 0, S(4));
            t.Controls.Add(field, 1, t.RowCount - 1);
        }

        ComboBox Combo(TableLayoutPanel t, string label, string[] items, int sel, int fallback)
        {
            var c = new ThemedCombo { Dock = DockStyle.Fill, ItemHeight = S(32) - 6 };
            c.Items.AddRange(items);
            c.SelectedIndex = sel >= 0 ? sel : fallback;
            c.DrawItem += (s, e) =>
            {
                if (e.Index < 0) return;
                bool edit = (e.State & DrawItemState.ComboBoxEdit) != 0;
                bool sel2 = (e.State & DrawItemState.Selected) != 0 && !edit;
                using (var b = new SolidBrush(sel2 ? Theme.Hover : Theme.Surface)) e.Graphics.FillRectangle(b, e.Bounds);
                var r = new Rectangle(e.Bounds.X + S(6), e.Bounds.Y, e.Bounds.Width - S(6), e.Bounds.Height);
                TextRenderer.DrawText(e.Graphics, c.Items[e.Index].ToString(), Theme.Body, r, c.Enabled ? Theme.Text : Theme.SubText, TextFormatFlags.Left | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
            };
            Row(t, label, c);
            return c;
        }

        /// Text box inside a 1px frame; the bottom edge turns accent while focused (Windows 11 field style).
        Panel Frame(TextBox b)
        {
            var p = new Panel { Height = S(32), Dock = DockStyle.Top, BackColor = Theme.Surface, Padding = new Padding(S(8), S(7), S(8), 0) };
            b.BorderStyle = BorderStyle.None; b.BackColor = Theme.Surface; b.ForeColor = Theme.Text; b.Dock = DockStyle.Fill;
            p.Controls.Add(b);
            p.Paint += (s, e) =>
            {
                using (var pen = new Pen(Theme.Border)) e.Graphics.DrawRectangle(pen, 0, 0, p.Width - 1, p.Height - 1);
                if (b.Focused) using (var a = new SolidBrush(Theme.Accent)) e.Graphics.FillRectangle(a, 0, p.Height - S(2), p.Width, S(2));
            };
            b.GotFocus += (s, e) => p.Invalidate();
            b.LostFocus += (s, e) => p.Invalidate();
            p.Click += (s, e) => b.Focus();
            return p;
        }

        TextBox Field(TableLayoutPanel t, string label, string value, string cue)
        {
            var b = new TextBox { Text = value ?? "" };
            if (cue != null) b.HandleCreated += (s, e) => SendMessage(b.Handle, 0x1501 /*EM_SETCUEBANNER*/, (IntPtr)1, cue);
            Row(t, label, Frame(b));
            return b;
        }

        TextBox Hotkey(TableLayoutPanel t, string label, string value)
        {
            var b = new TextBox { Text = string.IsNullOrEmpty(value) ? "None" : value, ReadOnly = true, ShortcutsEnabled = false, Cursor = Cursors.Hand };
            b.KeyDown += (s, e) =>
            {
                // Keep Tab, Escape, and unmodified Enter working for normal dialog navigation/close.
                if (e.KeyCode == Keys.Tab || e.KeyCode == Keys.Escape || (e.KeyCode == Keys.Return && !e.Control && !e.Alt && !e.Shift)) return;
                e.SuppressKeyPress = true; e.Handled = true;
                if (e.KeyCode == Keys.Back || e.KeyCode == Keys.Delete) { b.Text = "None"; return; }
                if (e.KeyCode == Keys.ControlKey || e.KeyCode == Keys.ShiftKey || e.KeyCode == Keys.Menu || e.KeyCode == Keys.LWin || e.KeyCode == Keys.RWin) return;
                b.Text = (e.Control ? "Ctrl+" : "") + (e.Alt ? "Alt+" : "") + (e.Shift ? "Shift+" : "") + e.KeyCode;
            };
            b.PreviewKeyDown += (s, e) =>
            {
                if (e.KeyCode != Keys.Tab && e.KeyCode != Keys.Escape && !(e.KeyCode == Keys.Return && !e.Control && !e.Alt && !e.Shift))
                    e.IsInputKey = true; // let F10, arrows, etc. reach KeyDown without stealing Tab/Escape
            };
            Row(t, label, Frame(b));
            b.BackColor = Theme.Surface; // read-only boxes default to grey
            return b;
        }

        Toggle CompactToggle(TableLayoutPanel grid, int col, int row, string label, bool value)
        {
            var tg = new Toggle { Checked = value, Size = new Size(S(40), S(20)), Anchor = AnchorStyles.Right, AccessibleName = label, Margin = new Padding(0, S(4), 0, S(4)) };
            var l = RowLabel(label);
            l.Margin = new Padding(0, S(4), S(6), S(4));
            l.Click += (s, e) => tg.Checked = !tg.Checked;
            while (grid.RowCount <= row) grid.RowCount++;
            grid.Controls.Add(l, col, row);
            grid.Controls.Add(tg, col + 1, row);
            return tg;
        }

        Toggle ToggleRow(TableLayoutPanel t, string label, bool value) { Label unused; return ToggleRow(t, label, value, out unused); }

        Toggle ToggleRow(TableLayoutPanel t, string label, bool value, out Label labelCtrl)
        {
            var tg = new Toggle { Checked = value, Size = new Size(S(40), S(20)), Anchor = AnchorStyles.Right, AccessibleName = label };
            t.RowCount++;
            var l = labelCtrl = RowLabel(label);
            l.Click += (s, e) => tg.Checked = !tg.Checked;
            t.Controls.Add(l, 0, t.RowCount - 1);
            tg.Margin = new Padding(0, S(6), 0, S(6));
            t.Controls.Add(tg, 1, t.RowCount - 1);
            return tg;
        }
    }
}

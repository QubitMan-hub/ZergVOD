// The only window GankCam has: a small settings dialog. Built in code, opens instantly.
using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Windows.Forms;
using Microsoft.Win32;

namespace GankCam
{
    class SettingsForm : Form
    {
        readonly Config cfg;
        readonly TextBox player, outDir;
        readonly ComboBox server, quality, fps, clipLen;
        readonly TextBox hkClip, hkSession, hkMarker;
        readonly CheckBox micMix, sound, startup;
        readonly Label ffStatus;
        readonly Button ffInstall;
        public bool NeedsRestart;

        static readonly string[] Servers = { "americas", "europe", "asia" };
        static readonly int[] Qualities = { 25, 20, 16 };
        static readonly int[] Fpss = { 30, 60 };
        static readonly int[] Lengths = { 30, 60, 120, 180, 300 };
        const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";

        public SettingsForm(Config cfg)
        {
            this.cfg = cfg;
            Text = "GankCam settings";
            Font = new Font("Segoe UI", 9.5f);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = MinimizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            AutoSize = true; AutoSizeMode = AutoSizeMode.GrowAndShrink;
            Padding = new Padding(14);
            ShowInTaskbar = true;
            TopMost = true;

            var t = new TableLayoutPanel { ColumnCount = 3, AutoSize = true, Dock = DockStyle.Fill };
            t.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            t.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, 230));
            t.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            Controls.Add(t);

            Section(t, "Recording");
            quality = Combo(t, "Quality", new[] { "Balanced (smaller files)", "High", "Ultra (big files)" }, Array.IndexOf(Qualities, cfg.Quality), 1);
            fps = Combo(t, "Frame rate", new[] { "30 fps", "60 fps" }, Array.IndexOf(Fpss, cfg.Fps), 1);
            clipLen = Combo(t, "Clip length", new[] { "30 seconds", "1 minute", "2 minutes", "3 minutes", "5 minutes" }, Array.IndexOf(Lengths, cfg.BufferSeconds), 2);
            micMix = Check(t, "Include my mic in the main audio track", cfg.MicInMix);

            Section(t, "Hotkeys  (click a box, press keys; Backspace clears)");
            hkClip = Hotkey(t, "Save clip", cfg.HotkeySaveClip);
            hkSession = Hotkey(t, "Start/stop session", cfg.HotkeyToggleSession);
            hkMarker = Hotkey(t, "Add marker", cfg.HotkeyMarker);
            sound = Check(t, "Play a sound on clip / marker", cfg.ClipSound);

            Section(t, "VOD review (Albion killboard)");
            player = TextRow(t, "Character name", cfg.PlayerName);
            server = Combo(t, "Server", new[] { "Americas (West)", "Europe", "Asia (East)" }, Array.IndexOf(Servers, (cfg.Server ?? "").ToLowerInvariant()), 0);

            Section(t, "General");
            outDir = TextRow(t, "Save to", cfg.ResolvedOutputDir);
            var browse = new Button { Text = "...", Width = 32, Height = 25 };
            browse.Click += (s, e) => { using (var d = new FolderBrowserDialog { SelectedPath = outDir.Text }) if (d.ShowDialog(this) == DialogResult.OK) outDir.Text = d.SelectedPath; };
            t.Controls.Add(browse, 2, t.RowCount - 1);
            startup = Check(t, "Start GankCam with Windows", IsStartup());

            ffStatus = new Label { AutoSize = true, Margin = new Padding(3, 10, 3, 3) };
            ffInstall = new Button { Text = "Install FFmpeg", AutoSize = true };
            ffInstall.Click += (s, e) => InstallFfmpeg();
            AddRow(t, new Label { Text = "FFmpeg", AutoSize = true, Margin = new Padding(3, 10, 3, 3) }, ffStatus);
            t.Controls.Add(ffInstall, 2, t.RowCount - 1);
            UpdateFf();

            var ok = new Button { Text = "Save", DialogResult = DialogResult.OK, Width = 90 };
            var cancel = new Button { Text = "Cancel", DialogResult = DialogResult.Cancel, Width = 90 };
            ok.Click += (s, e) => Apply();
            var bar = new FlowLayoutPanel { FlowDirection = FlowDirection.RightToLeft, AutoSize = true, Dock = DockStyle.Fill, Margin = new Padding(0, 14, 0, 0) };
            bar.Controls.Add(cancel); bar.Controls.Add(ok);
            t.RowCount++;
            t.Controls.Add(bar, 0, t.RowCount - 1);
            t.SetColumnSpan(bar, 3);
            AcceptButton = ok; CancelButton = cancel;
        }

        void UpdateFf()
        {
            bool found = Ff.Ffmpeg != null || Ff.Locate(cfg);
            ffStatus.Text = found ? "Found" : "Not found - click Install (needs winget)";
            ffStatus.ForeColor = found ? Color.ForestGreen : Color.Firebrick;
            ffInstall.Visible = !found;
        }

        void InstallFfmpeg()
        {
            try
            {
                ffInstall.Enabled = false;
                ffStatus.Text = "Installing... (a console window shows progress)";
                var p = Process.Start(new ProcessStartInfo("winget", "install -e --id Gyan.FFmpeg --accept-source-agreements --accept-package-agreements") { UseShellExecute = true });
                p.EnableRaisingEvents = true;
                p.Exited += (s, e) => BeginInvoke(new Action(() => { ffInstall.Enabled = true; Ff.Ffmpeg = null; UpdateFf(); }));
            }
            catch (Exception ex)
            {
                ffInstall.Enabled = true;
                MessageBox.Show(this, "Couldn't run winget: " + ex.Message + "\n\nInstall FFmpeg manually and put ffmpeg.exe + ffprobe.exe next to GankCam.exe.", "GankCam");
            }
        }

        void Apply()
        {
            int q = Qualities[Math.Max(0, quality.SelectedIndex)], f = Fpss[Math.Max(0, fps.SelectedIndex)], len = Lengths[Math.Max(0, clipLen.SelectedIndex)];
            NeedsRestart = q != cfg.Quality || f != cfg.Fps || len != cfg.BufferSeconds || micMix.Checked != cfg.MicInMix;
            cfg.Quality = q; cfg.Fps = f; cfg.BufferSeconds = len; cfg.MicInMix = micMix.Checked;
            cfg.HotkeySaveClip = hkClip.Text; cfg.HotkeyToggleSession = hkSession.Text; cfg.HotkeyMarker = hkMarker.Text;
            cfg.ClipSound = sound.Checked;
            cfg.PlayerName = player.Text.Trim();
            cfg.Server = Servers[Math.Max(0, server.SelectedIndex)];
            string def = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyVideos), "GankCam");
            cfg.OutputDir = string.Equals(outDir.Text.Trim(), def, StringComparison.OrdinalIgnoreCase) ? "" : outDir.Text.Trim();
            SetStartup(startup.Checked);
        }

        static bool IsStartup()
        {
            using (var k = Registry.CurrentUser.OpenSubKey(RunKey)) return k != null && k.GetValue("GankCam") != null;
        }

        static void SetStartup(bool on)
        {
            using (var k = Registry.CurrentUser.CreateSubKey(RunKey))
            {
                if (on) k.SetValue("GankCam", "\"" + Application.ExecutablePath + "\"");
                else if (k.GetValue("GankCam") != null) k.DeleteValue("GankCam");
            }
        }

        // ---- tiny layout helpers ----
        static void AddRow(TableLayoutPanel t, Control label, Control field)
        {
            t.RowCount++;
            t.Controls.Add(label, 0, t.RowCount - 1);
            t.Controls.Add(field, 1, t.RowCount - 1);
        }

        static void Section(TableLayoutPanel t, string text)
        {
            var l = new Label { Text = text, AutoSize = true, Font = new Font("Segoe UI Semibold", 10f), Margin = new Padding(0, t.RowCount == 0 ? 0 : 14, 0, 4) };
            t.RowCount++;
            t.Controls.Add(l, 0, t.RowCount - 1);
            t.SetColumnSpan(l, 3);
        }

        static Label Lbl(string s) { return new Label { Text = s, AutoSize = true, Anchor = AnchorStyles.Left, Margin = new Padding(3, 6, 12, 3) }; }

        static ComboBox Combo(TableLayoutPanel t, string label, string[] items, int sel, int fallback)
        {
            var c = new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Dock = DockStyle.Fill };
            c.Items.AddRange(items);
            c.SelectedIndex = sel >= 0 ? sel : fallback;
            AddRow(t, Lbl(label), c);
            return c;
        }

        static TextBox TextRow(TableLayoutPanel t, string label, string value)
        {
            var b = new TextBox { Text = value ?? "", Dock = DockStyle.Fill };
            AddRow(t, Lbl(label), b);
            return b;
        }

        static CheckBox Check(TableLayoutPanel t, string label, bool value)
        {
            var c = new CheckBox { Text = label, Checked = value, AutoSize = true, Margin = new Padding(3, 6, 3, 0) };
            t.RowCount++;
            t.Controls.Add(c, 0, t.RowCount - 1);
            t.SetColumnSpan(c, 3);
            return c;
        }

        static TextBox Hotkey(TableLayoutPanel t, string label, string value)
        {
            var b = new TextBox { Text = string.IsNullOrEmpty(value) ? "None" : value, ReadOnly = true, Dock = DockStyle.Fill, BackColor = SystemColors.Window, ShortcutsEnabled = false };
            b.KeyDown += (s, e) =>
            {
                e.SuppressKeyPress = true; e.Handled = true;
                if (e.KeyCode == Keys.Back || e.KeyCode == Keys.Delete || e.KeyCode == Keys.Escape) { b.Text = "None"; return; }
                if (e.KeyCode == Keys.ControlKey || e.KeyCode == Keys.ShiftKey || e.KeyCode == Keys.Menu || e.KeyCode == Keys.LWin || e.KeyCode == Keys.RWin) return;
                string s2 = (e.Control ? "Ctrl+" : "") + (e.Alt ? "Alt+" : "") + (e.Shift ? "Shift+" : "") + e.KeyCode;
                b.Text = s2;
            };
            b.PreviewKeyDown += (s, e) => e.IsInputKey = true; // let Tab/arrows/F10 reach KeyDown
            AddRow(t, Lbl(label), b);
            return b;
        }
    }
}

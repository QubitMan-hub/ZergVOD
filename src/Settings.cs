// The only window GankCam has. Built in code with native controls, themed to match Windows; opens instantly.
using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using Microsoft.Win32;

namespace GankCam
{
    class SettingsForm : Form
    {
        readonly Config cfg;
        readonly TextBox player, outDir, hkClip, hkSession, hkMarker;
        readonly ComboBox server, quality, fps, clipLen, encoder;
        readonly Toggle micMix, sound, startup;
        readonly Label ffStatus;
        readonly LinkLabel ffInstall, ffLocate;
        readonly float dpi;
        public bool NeedsRestart;

        static readonly string[] Servers = { "americas", "europe", "asia" };
        static readonly int[] Qualities = { 25, 20, 16 };
        static readonly int[] Fpss = { 30, 60 };
        static readonly int[] Lengths = { 30, 60, 120, 180, 300 };
        static readonly string[] Encoders = { "auto", "nvenc", "qsv", "amf", "mf", "x264" };
        const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";

        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr h, int msg, IntPtr w, string l);

        int S(int px) { return (int)Math.Round(px * dpi); }

        public SettingsForm(Config cfg, string status)
        {
            this.cfg = cfg;
            using (var g = CreateGraphics()) dpi = g.DpiX / 96f;
            Text = "GankCam settings";
            Font = Theme.Body;
            BackColor = Theme.Bg; ForeColor = Theme.Text;
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = MinimizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            int pad = S(24);
            try { Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath); } catch { }

            // two-column sheet so it fits a 1080p screen at 125-150% scaling
            var o = new TableLayoutPanel { ColumnCount = 3, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Location = new Point(pad, S(20)), BackColor = Theme.Bg };
            o.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            o.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(40)));
            o.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
            Controls.Add(o);
            var title = new Label { Text = "GankCam", Font = Theme.Title, AutoSize = true, Margin = new Padding(0) };
            Wide(o, title);
            Wide(o, new Label { Text = status, ForeColor = Theme.SubText, AutoSize = true, Margin = new Padding(0, S(2), 0, S(4)) });
            var t = Column(); var r = Column();
            o.RowCount++;
            o.Controls.Add(t, 0, o.RowCount - 1);
            o.Controls.Add(r, 2, o.RowCount - 1);

            Section(t, "Recording");
            quality = Combo(t, "Quality", new[] { "Balanced - smaller files", "High", "Ultra - large files" }, Array.IndexOf(Qualities, cfg.Quality), 1);
            fps = Combo(t, "Frame rate", new[] { "30 fps", "60 fps" }, Array.IndexOf(Fpss, cfg.Fps), 1);
            encoder = Combo(t, "Encoder", new[] { "Automatic", "NVIDIA NVENC", "Intel Quick Sync", "AMD AMF", "Windows Media Foundation", "CPU (x264)" }, Array.IndexOf(Encoders, (cfg.Encoder ?? "auto").ToLowerInvariant()), 0);
            clipLen = Combo(t, "Clip length", new[] { "30 seconds", "1 minute", "2 minutes", "3 minutes", "5 minutes" }, Array.IndexOf(Lengths, cfg.BufferSeconds), 2);
            micMix = ToggleRow(t, "Include mic in the mix", cfg.MicInMix);

            Section(t, "Session review");
            Hint(t, "Your kills and deaths come from the Albion killboard.");
            player = Field(t, "Character name", cfg.PlayerName, "In-game name");
            server = Combo(t, "Server", new[] { "Americas", "Europe", "Asia" }, Array.IndexOf(Servers, (cfg.Server ?? "").ToLowerInvariant()), 0);

            Section(r, "Hotkeys");
            Hint(r, "Click a box, then press the keys. Backspace clears.");
            hkClip = Hotkey(r, "Save clip", cfg.HotkeySaveClip);
            hkSession = Hotkey(r, "Start or stop session", cfg.HotkeyToggleSession);
            hkMarker = Hotkey(r, "Add marker", cfg.HotkeyMarker);
            sound = ToggleRow(r, "Sound on clip and marker", cfg.ClipSound);

            Section(r, "General");
            outDir = Field(r, "Save recordings to", cfg.ResolvedOutputDir, null);
            var browse = new LinkLabel { Text = "Change folder...", AutoSize = true, Margin = new Padding(0, S(4), 0, 0) };
            StyleLink(browse);
            browse.LinkClicked += (s, e) => { using (var d = new FolderBrowserDialog { SelectedPath = outDir.Text }) if (d.ShowDialog(this) == DialogResult.OK) outDir.Text = d.SelectedPath; };
            r.RowCount++; r.Controls.Add(browse, 1, r.RowCount - 1);
            startup = ToggleRow(r, "Start with Windows", IsStartup());

            // footer: FFmpeg state on the left, actions on the right
            var line = new Panel { Height = 1, Dock = DockStyle.Fill, BackColor = Theme.Border, Margin = new Padding(0, S(24), 0, S(14)) };
            Wide(o, line);
            var foot = new TableLayoutPanel { ColumnCount = 2, AutoSize = true, Dock = DockStyle.Fill, Margin = new Padding(0) };
            foot.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50)); foot.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 50));
            Wide(o, foot);
            var left = new FlowLayoutPanel { AutoSize = true, WrapContents = false, Margin = new Padding(0), Anchor = AnchorStyles.Left };
            ffStatus = new Label { AutoSize = true, ForeColor = Theme.SubText, Margin = new Padding(0, S(7), S(6), 0) };
            ffInstall = new LinkLabel { Text = "Install FFmpeg", AutoSize = true, Margin = new Padding(0, S(7), 0, 0) };
            StyleLink(ffInstall);
            ffInstall.LinkClicked += (s, e) => InstallFfmpeg();
            ffLocate = new LinkLabel { Text = "Locate...", AutoSize = true, Margin = new Padding(S(10), S(7), 0, 0) };
            StyleLink(ffLocate);
            ffLocate.LinkClicked += (s, e) =>
            {
                using (var d = new OpenFileDialog { Title = "Find ffmpeg.exe", Filter = "ffmpeg.exe|ffmpeg.exe" })
                    if (d.ShowDialog(this) == DialogResult.OK) { cfg.FfmpegPath = d.FileName; Ff.Ffmpeg = null; UpdateFf(); }
            };
            left.Controls.Add(ffStatus); left.Controls.Add(ffInstall); left.Controls.Add(ffLocate);
            var right = new FlowLayoutPanel { AutoSize = true, FlowDirection = FlowDirection.RightToLeft, WrapContents = false, Margin = new Padding(0), Anchor = AnchorStyles.Right };
            var ok = new FlatBtn("Save", true) { DialogResult = DialogResult.OK, Margin = new Padding(S(8), 0, 0, 0), Height = S(32), MinimumSize = new Size(S(96), S(32)) };
            var cancel = new FlatBtn("Cancel", false) { DialogResult = DialogResult.Cancel, Margin = new Padding(0), Height = S(32), MinimumSize = new Size(S(96), S(32)) };
            ok.Click += (s, e) => Apply();
            right.Controls.Add(ok); right.Controls.Add(cancel);
            foot.Controls.Add(left, 0, 0);
            foot.Controls.Add(right, 1, 0);
            AcceptButton = ok; CancelButton = cancel;
            UpdateFf();
            var size = o.GetPreferredSize(Size.Empty);
            ClientSize = new Size(size.Width + 2 * pad, size.Height + S(20) + S(18));
        }

        protected override void OnHandleCreated(EventArgs e) { base.OnHandleCreated(e); Theme.ApplyFrame(Handle, false); }
        protected override void OnShown(EventArgs e) { base.OnShown(e); Activate(); ActiveControl = null; }

        TableLayoutPanel Column()
        {
            var c = new TableLayoutPanel { ColumnCount = 2, AutoSize = true, AutoSizeMode = AutoSizeMode.GrowAndShrink, Margin = new Padding(0), BackColor = Theme.Bg };
            c.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(170)));
            c.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute, S(240)));
            return c;
        }

        void Wide(TableLayoutPanel o, Control c)
        {
            o.RowCount++;
            o.Controls.Add(c, 0, o.RowCount - 1);
            o.SetColumnSpan(c, 3);
        }

        void UpdateFf()
        {
            bool found = Ff.Ffmpeg != null || Ff.Locate(cfg);
            ffStatus.Text = found ? "FFmpeg ready" : "FFmpeg is needed to record.";
            ffStatus.ForeColor = found ? Theme.SubText : Theme.Rec;
            ffInstall.Visible = ffLocate.Visible = !found;
        }

        void InstallFfmpeg()
        {
            try
            {
                ffInstall.Enabled = false;
                ffStatus.Text = "Installing FFmpeg...";
                ffStatus.ForeColor = Theme.SubText;
                var p = Process.Start(new ProcessStartInfo("winget", "install -e --id Gyan.FFmpeg --accept-source-agreements --accept-package-agreements") { UseShellExecute = true });
                p.EnableRaisingEvents = true;
                p.Exited += (s, e) => BeginInvoke(new Action(() => { ffInstall.Enabled = true; Ff.Ffmpeg = null; UpdateFf(); }));
            }
            catch (Exception ex)
            {
                ffInstall.Enabled = true;
                UpdateFf();
                MessageBox.Show(this, "winget couldn't start: " + ex.Message + "\n\nDownload FFmpeg from gyan.dev and put ffmpeg.exe and ffprobe.exe next to GankCam.exe.", "GankCam");
            }
        }

        void Apply()
        {
            int q = Qualities[Math.Max(0, quality.SelectedIndex)], f = Fpss[Math.Max(0, fps.SelectedIndex)], len = Lengths[Math.Max(0, clipLen.SelectedIndex)];
            string enc = Encoders[Math.Max(0, encoder.SelectedIndex)];
            NeedsRestart = q != cfg.Quality || f != cfg.Fps || len != cfg.BufferSeconds || micMix.Checked != cfg.MicInMix || enc != (cfg.Encoder ?? "auto").ToLowerInvariant();
            cfg.Encoder = enc;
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

        void Section(TableLayoutPanel t, string text)
        {
            Span(t, new Label { Text = text, Font = Theme.Heading, AutoSize = true, Margin = new Padding(0, S(22), 0, S(6)) });
        }

        void Hint(TableLayoutPanel t, string text)
        {
            Span(t, new Label { Text = text, Font = Theme.Small, ForeColor = Theme.SubText, AutoSize = true, Margin = new Padding(0, 0, 0, S(6)) });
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
                TextRenderer.DrawText(e.Graphics, c.Items[e.Index].ToString(), Theme.Body, r, Theme.Text, TextFormatFlags.Left | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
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
                e.SuppressKeyPress = true; e.Handled = true;
                if (e.KeyCode == Keys.Back || e.KeyCode == Keys.Delete || e.KeyCode == Keys.Escape) { b.Text = "None"; return; }
                if (e.KeyCode == Keys.ControlKey || e.KeyCode == Keys.ShiftKey || e.KeyCode == Keys.Menu || e.KeyCode == Keys.LWin || e.KeyCode == Keys.RWin) return;
                b.Text = (e.Control ? "Ctrl+" : "") + (e.Alt ? "Alt+" : "") + (e.Shift ? "Shift+" : "") + e.KeyCode;
            };
            b.PreviewKeyDown += (s, e) => e.IsInputKey = true; // let F10, Tab etc. reach KeyDown
            Row(t, label, Frame(b));
            b.BackColor = Theme.Surface; // read-only boxes default to grey
            return b;
        }

        Toggle ToggleRow(TableLayoutPanel t, string label, bool value)
        {
            var tg = new Toggle { Checked = value, Size = new Size(S(40), S(20)), Anchor = AnchorStyles.Right, AccessibleName = label };
            t.RowCount++;
            var l = RowLabel(label);
            l.Click += (s, e) => tg.Checked = !tg.Checked;
            t.Controls.Add(l, 0, t.RowCount - 1);
            tg.Margin = new Padding(0, S(6), 0, S(6));
            t.Controls.Add(tg, 1, t.RowCount - 1);
            return tg;
        }
    }
}

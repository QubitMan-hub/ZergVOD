// Follows the Windows light/dark setting and accent colour so GankCam looks native on every PC.
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using Microsoft.Win32;

namespace GankCam
{
    static class Theme
    {
        public static readonly bool Dark, TaskbarLight;
        public static readonly Color Bg, Surface, Text, SubText, Border, Hover, Accent, AccentHover, OnAccent, Rec, Live;
        public static readonly Font Body, Small, Heading, Title;

        [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);

        static Theme()
        {
            Dark = ReadDword(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme", 1) == 0;
            TaskbarLight = ReadDword(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme", 0) == 1;
            int abgr = ReadDword(@"Software\Microsoft\Windows\DWM", "AccentColor", unchecked((int)0xFFC06700));
            Color sys = Color.FromArgb(abgr & 0xFF, (abgr >> 8) & 0xFF, (abgr >> 16) & 0xFF);

            if (Dark)
            {
                Bg = Color.FromArgb(32, 32, 32); Surface = Color.FromArgb(43, 43, 43); Text = Color.FromArgb(243, 243, 243);
                SubText = Color.FromArgb(166, 166, 166); Border = Color.FromArgb(64, 64, 64); Hover = Color.FromArgb(56, 56, 56);
                Accent = Mix(sys, Color.White, Luma(sys) < 0.45 ? 0.35 : 0); // Windows lightens the accent on dark surfaces
                Rec = Color.FromArgb(255, 99, 99); Live = Color.FromArgb(87, 205, 128);
            }
            else
            {
                Bg = Color.FromArgb(243, 243, 243); Surface = Color.White; Text = Color.FromArgb(27, 27, 27);
                SubText = Color.FromArgb(96, 96, 96); Border = Color.FromArgb(222, 222, 222); Hover = Color.FromArgb(233, 233, 233);
                Accent = Mix(sys, Color.Black, Luma(sys) > 0.6 ? 0.35 : 0);
                Rec = Color.FromArgb(209, 52, 56); Live = Color.FromArgb(16, 124, 65);
            }
            AccentHover = Mix(Accent, Dark ? Color.Black : Color.White, 0.12);
            OnAccent = Luma(Accent) > 0.55 ? Color.Black : Color.White;
            // Segoe UI ships with every Windows 10/11; Variable Text is the Windows 11 UI face when present
            string face = HasFont("Segoe UI Variable Text") ? "Segoe UI Variable Text" : "Segoe UI";
            Body = new Font(face, 9.5f);
            Small = new Font(face, 8.5f);
            Heading = new Font("Segoe UI Semibold", 10.5f);
            Title = new Font("Segoe UI Semibold", 15f);
        }

        static bool HasFont(string name)
        {
            using (var f = new Font(name, 10f)) return f.Name == name;
        }

        static int ReadDword(string key, string name, int fallback)
        {
            try { using (var k = Registry.CurrentUser.OpenSubKey(key)) { var v = k == null ? null : k.GetValue(name); return v is int ? (int)v : fallback; } }
            catch { return fallback; }
        }

        public static double Luma(Color c) { return (0.2126 * c.R + 0.7152 * c.G + 0.0722 * c.B) / 255.0; }

        public static Color Mix(Color a, Color b, double t)
        {
            return Color.FromArgb((int)(a.R + (b.R - a.R) * t), (int)(a.G + (b.G - a.G) * t), (int)(a.B + (b.B - a.B) * t));
        }

        /// Dark title bar + Windows 11 rounded corners (no-ops on older Windows).
        public static void ApplyFrame(IntPtr hwnd, bool round)
        {
            int dark = Dark ? 1 : 0;
            DwmSetWindowAttribute(hwnd, 20, ref dark, 4);
            if (round) { int pref = 3; DwmSetWindowAttribute(hwnd, 33, ref pref, 4); } // DWMWCP_ROUNDSMALL
        }

        public static GraphicsPath Round(RectangleF r, float rad)
        {
            var p = new GraphicsPath();
            float d = rad * 2;
            p.AddArc(r.X, r.Y, d, d, 180, 90);
            p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
            p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
            p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
            p.CloseFigure();
            return p;
        }
    }

    /// Windows 11 style on/off switch: owner-drawn, keyboard accessible.
    class Toggle : CheckBox
    {
        public Toggle()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            Size = new Size(40, 20);
            Cursor = Cursors.Hand;
            AutoSize = false;
        }

        bool hover;
        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; Invalidate(); base.OnMouseLeave(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.Clear(Parent != null ? Parent.BackColor : Theme.Bg);
            var r = new RectangleF(1, 1, Width - 3, Height - 3);
            using (var path = Theme.Round(r, r.Height / 2))
            {
                if (Checked) using (var b = new SolidBrush(hover ? Theme.AccentHover : Theme.Accent)) g.FillPath(b, path);
                else
                {
                    using (var b = new SolidBrush(hover ? Theme.Hover : Theme.Surface)) g.FillPath(b, path);
                    using (var p = new Pen(Theme.SubText, 1)) g.DrawPath(p, path);
                }
            }
            float k = r.Height - 8;
            float x = Checked ? r.Right - k - 4 : r.X + 4;
            using (var b = new SolidBrush(Checked ? Theme.OnAccent : Theme.SubText)) g.FillEllipse(b, x, r.Y + 4, k, k);
            if (Focused && ShowFocusCues)
                using (var p = new Pen(Theme.Text, 1) { DashStyle = DashStyle.Dot }) g.DrawRectangle(p, 0, 0, Width - 1, Height - 1);
        }
    }

    /// Drop-down list with a themed 1px frame and chevron (the stock flat combo paints a system border and grey arrow).
    class ThemedCombo : ComboBox
    {
        public ThemedCombo()
        {
            DropDownStyle = ComboBoxStyle.DropDownList; FlatStyle = FlatStyle.Flat;
            DrawMode = DrawMode.OwnerDrawFixed; BackColor = Theme.Surface; ForeColor = Theme.Text;
        }

        bool hover;
        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }

        protected override void WndProc(ref Message m)
        {
            base.WndProc(ref m);
            if (m.Msg != 0x000F) return; // WM_PAINT: draw our frame over the native one
            using (var g = Graphics.FromHwnd(Handle))
            {
                int bw = SystemInformation.VerticalScrollBarWidth + 2;
                var btn = new Rectangle(Width - bw - 1, 1, bw, Height - 2);
                using (var b = new SolidBrush(hover ? Theme.Hover : Theme.Surface)) g.FillRectangle(b, btn);
                g.SmoothingMode = SmoothingMode.AntiAlias;
                float cx = btn.X + btn.Width / 2f, cy = Height / 2f, s = Height / 9f;
                using (var p = new Pen(Theme.SubText, Math.Max(1.2f, Height / 26f)))
                    g.DrawLines(p, new[] { new PointF(cx - s, cy - s / 2), new PointF(cx, cy + s / 2), new PointF(cx + s, cy - s / 2) });
                g.SmoothingMode = SmoothingMode.None;
                using (var p = new Pen(Theme.Border)) g.DrawRectangle(p, 0, 0, Width - 1, Height - 1);
                if (Focused) using (var a = new SolidBrush(Theme.Accent)) g.FillRectangle(a, 0, Height - 2, Width, 2);
            }
        }
    }

    /// Flat button: accent-filled primary or quiet secondary.
    class FlatBtn : Button
    {
        public FlatBtn(string text, bool primary)
        {
            Text = text;
            FlatStyle = FlatStyle.Flat;
            Font = Theme.Body;
            Height = 32; MinimumSize = new Size(96, 32);
            AutoSize = true; AutoSizeMode = AutoSizeMode.GrowOnly;
            Padding = new Padding(10, 0, 10, 0);
            Cursor = Cursors.Hand;
            UseVisualStyleBackColor = false;
            BackColor = primary ? Theme.Accent : Theme.Surface;
            ForeColor = primary ? Theme.OnAccent : Theme.Text;
            FlatAppearance.BorderSize = primary ? 0 : 1;
            FlatAppearance.BorderColor = Theme.Border;
            FlatAppearance.MouseOverBackColor = primary ? Theme.AccentHover : Theme.Hover;
            FlatAppearance.MouseDownBackColor = primary ? Theme.Mix(Theme.Accent, Color.Black, 0.2) : Theme.Border;
        }
    }

    /// Tray menu that matches the system theme.
    class MenuRenderer : ToolStripProfessionalRenderer
    {
        class Colors : ProfessionalColorTable
        {
            public override Color ToolStripDropDownBackground { get { return Theme.Dark ? Theme.Surface : Theme.Surface; } }
            public override Color ImageMarginGradientBegin { get { return Theme.Surface; } }
            public override Color ImageMarginGradientMiddle { get { return Theme.Surface; } }
            public override Color ImageMarginGradientEnd { get { return Theme.Surface; } }
            public override Color MenuBorder { get { return Theme.Border; } }
            public override Color MenuItemBorder { get { return Theme.Hover; } }
            public override Color MenuItemSelected { get { return Theme.Hover; } }
            public override Color SeparatorDark { get { return Theme.Border; } }
            public override Color SeparatorLight { get { return Theme.Border; } }
        }

        public MenuRenderer() : base(new Colors()) { RoundedEdges = false; }

        protected override void OnRenderMenuItemBackground(ToolStripItemRenderEventArgs e)
        {
            if (!e.Item.Selected || !e.Item.Enabled) return;
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (var path = Theme.Round(new RectangleF(4, 1, e.Item.Width - 8, e.Item.Height - 2), 4))
            using (var b = new SolidBrush(Theme.Hover)) g.FillPath(b, path);
        }

        protected override void OnRenderSeparator(ToolStripSeparatorRenderEventArgs e)
        {
            int y = e.Item.Height / 2;
            using (var p = new Pen(Theme.Border)) e.Graphics.DrawLine(p, 12, y, e.Item.Width - 12, y);
        }

        protected override void OnRenderItemText(ToolStripItemTextRenderEventArgs e)
        {
            var mi = e.Item as ToolStripMenuItem;
            if (e.Item.Tag is Color) // status line: coloured dot + label
            {
                var g = e.Graphics;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                var r = e.TextRectangle;
                using (var b = new SolidBrush((Color)e.Item.Tag)) g.FillEllipse(b, r.X, r.Y + (r.Height - 8) / 2f, 8, 8);
                TextRenderer.DrawText(g, e.Text, e.TextFont, new Rectangle(r.X + 14, r.Y, r.Width + 40, r.Height), Theme.Text, TextFormatFlags.Left | TextFormatFlags.VerticalCenter);
                return;
            }
            bool shortcut = mi != null && e.Text == mi.ShortcutKeyDisplayString;
            e.TextColor = !e.Item.Enabled ? Theme.SubText : shortcut ? Theme.SubText : Theme.Text;
            base.OnRenderItemText(e);
        }
    }
}

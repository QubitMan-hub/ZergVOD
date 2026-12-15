// Whisper-light desktop recording indicator (100% Fair Play: pure Win32 layered window, never hooks or injects into any game).
// Click-through, never steals focus, ~0% CPU (1 Hz timer only while visible), completely hidden when idle.
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace ZergVOD
{
    class StatusHud : NativeWindow, IDisposable
    {
        const int WS_POPUP = unchecked((int)0x80000000);
        const int WS_EX_TOPMOST = 0x00000008;
        const int WS_EX_TRANSPARENT = 0x00000020;
        const int WS_EX_TOOLWINDOW = 0x00000080;
        const int WS_EX_LAYERED = 0x00080000;
        const int WS_EX_NOACTIVATE = 0x08000000;
        const int SW_SHOWNOACTIVATE = 4;
        const int SW_HIDE = 0;
        static readonly IntPtr HWND_TOPMOST = new IntPtr(-1);
        const uint SWP_NOACTIVATE = 0x0010, SWP_NOMOVE = 0x0002, SWP_NOSIZE = 0x0001, SWP_SHOWWINDOW = 0x0040;
        const byte AC_SRC_OVER = 0x00, AC_SRC_ALPHA = 0x01;
        const int ULW_ALPHA = 0x02;

        [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
        [StructLayout(LayoutKind.Sequential)] struct SIZE { public int cx, cy; }
        [StructLayout(LayoutKind.Sequential, Pack = 1)] struct BLENDFUNCTION { public byte BlendOp, BlendFlags, SourceConstantAlpha, AlphaFormat; }

        [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hWnd, int cmd);
        [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
        [DllImport("user32.dll")] static extern bool UpdateLayeredWindow(IntPtr hwnd, IntPtr hdcDst, ref POINT pptDst, ref SIZE psize, IntPtr hdcSrc, ref POINT pptSrc, int crKey, ref BLENDFUNCTION pblend, int dwFlags);
        [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr hWnd);
        [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);
        [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleDC(IntPtr hDC);
        [DllImport("gdi32.dll")] static extern bool DeleteDC(IntPtr hDC);
        [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr hDC, IntPtr hObj);
        [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr hObj);
        [DllImport("user32.dll")] static extern bool SetWindowDisplayAffinity(IntPtr hWnd, uint dwAffinity);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string cls, string title);

        readonly Config cfg;
        readonly Timer tick;
        readonly Font pillFont;
        bool recording;
        DateTime recStartUtc;
        string flashText;
        Color flashColor;
        DateTime flashUntilUtc = DateTime.MinValue;
        bool visible;
        string lastRendered;
        bool disposed;

        public static readonly Color Red = Color.FromArgb(238, 72, 72);
        public static readonly Color Green = Color.FromArgb(62, 204, 118);
        public static readonly Color Gold = Color.FromArgb(232, 184, 78);
        public static readonly Color Amber = Color.FromArgb(242, 158, 36);

        public StatusHud(Config cfg)
        {
            this.cfg = cfg;
            pillFont = new Font("Segoe UI Semibold", 8.5f, FontStyle.Regular, GraphicsUnit.Point);
            var cp = new CreateParams
            {
                Caption = "ZergVOD Status",
                Style = WS_POPUP,
                ExStyle = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                X = -2000, Y = -2000, Width = 1, Height = 1
            };
            CreateHandle(cp);
            // Exclude the REC pill from Windows Graphics Capture so exclusive-fullscreen ScreenMode never burns the HUD into videos.
            try { SetWindowDisplayAffinity(Handle, 0x00000011 /* WDA_EXCLUDEFROMCAPTURE */); } catch { }
            tick = new Timer { Interval = 1000 };
            tick.Tick += (s, e) => Refresh();
        }

        public void SetRecording(bool on)
        {
            if (disposed) return;
            if (on && !recording) recStartUtc = DateTime.UtcNow;
            recording = on;
            Refresh();
        }

        public void Flash(string text, Color dotColor, int durationMs)
        {
            if (disposed) return;
            if (!cfg.ShowHud) { Hide(); return; }
            flashText = text;
            flashColor = dotColor;
            flashUntilUtc = DateTime.UtcNow.AddMilliseconds(Math.Max(600, durationMs));
            Refresh();
        }

        public void RefreshConfig()
        {
            if (disposed) return;
            lastRendered = null;
            if (!cfg.ShowHud) Hide();
            else Refresh();
        }

        void Hide()
        {
            tick.Stop();
            if (visible && Handle != IntPtr.Zero)
            {
                ShowWindow(Handle, SW_HIDE);
                visible = false;
                lastRendered = null;
            }
        }

        void Refresh()
        {
            if (disposed || Handle == IntPtr.Zero) return;
            if (!cfg.ShowHud) { Hide(); return; }

            bool hasFlash = !string.IsNullOrEmpty(flashText) && DateTime.UtcNow < flashUntilUtc;
            if (!hasFlash && !recording)
            {
                Hide();
                return;
            }

            if (!tick.Enabled) tick.Start();

            string text;
            Color dot;
            byte bgAlpha;
            if (hasFlash)
            {
                text = flashText;
                dot = flashColor;
                bgAlpha = 212; // ~83% opacity for brief action confirmation
            }
            else
            {
                var el = DateTime.UtcNow - recStartUtc;
                if (el < TimeSpan.Zero) el = TimeSpan.Zero;
                text = el.TotalHours >= 1
                    ? string.Format("{0}:{1:00}:{2:00}", (int)el.TotalHours, el.Minutes, el.Seconds)
                    : string.Format("{0:00}:{1:00}", (int)el.TotalMinutes, el.Seconds);
                dot = Red;
                bgAlpha = 180; // ~70% subtle dark glass while recording (never distracting)
            }

            string key = text + "|" + dot.ToArgb() + "|" + bgAlpha + "|" + (cfg.HudPosition ?? "top-center");
            if (key == lastRendered && visible) return;
            lastRendered = key;
            Render(text, dot, bgAlpha);
        }

        static Rectangle TargetMonitorBounds()
        {
            try
            {
                IntPtr h = FindWindow("UnityWndClass", null);
                if (h != IntPtr.Zero) return Screen.FromHandle(h).Bounds;
            }
            catch { }
            return Screen.PrimaryScreen.Bounds;
        }

        internal static Point ComputeLocation(Rectangle area, int w, int h, string pos)
        {
            switch ((pos ?? "top-center").ToLowerInvariant())
            {
                case "top-left":     return new Point(area.Left + 12, area.Top + 8);
                case "top-right":    return new Point(area.Right - w - 12, area.Top + 8);
                case "bottom-left":  return new Point(area.Left + 12, area.Bottom - h - 12);
                case "bottom-right": return new Point(area.Right - w - 12, area.Bottom - h - 12);
                default:             return new Point(area.Left + (area.Width - w) / 2, area.Top + 8);
            }
        }

        void Render(string text, Color dot, byte bgAlpha)
        {
            // Whisper-small pill tucked cleanly at the chosen edge/corner of Albion's monitor.
            Rectangle area = TargetMonitorBounds();
            Size textSz;
            using (var tmp = new Bitmap(1, 1))
            using (var g = Graphics.FromImage(tmp))
            {
                g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
                var sf = g.MeasureString(text, pillFont);
                textSz = new Size((int)Math.Ceiling(sf.Width), (int)Math.Ceiling(sf.Height));
            }

            int padL = 9, padR = 10, dotSz = 7, gap = 6;
            int w = Math.Max(64, padL + dotSz + gap + textSz.Width + padR);
            int h = Math.Max(22, textSz.Height + 6);
            Point loc = ComputeLocation(area, w, h, cfg.HudPosition);
            int x = loc.X, y = loc.Y;

            using (var bmp = new Bitmap(w, h, PixelFormat.Format32bppPArgb))
            {
                using (var g = Graphics.FromImage(bmp))
                {
                    g.SmoothingMode = SmoothingMode.AntiAlias;
                    g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
                    g.Clear(Color.Transparent);

                    var rect = new RectangleF(0.75f, 0.75f, w - 1.5f, h - 1.5f);
                    float rad = (h - 1.5f) / 2f;
                    using (var path = PillPath(rect, rad))
                    using (var bg = new SolidBrush(Color.FromArgb(bgAlpha, 16, 18, 24)))
                    using (var border = new Pen(Color.FromArgb(95, dot.R, dot.G, dot.B), 1f))
                    {
                        g.FillPath(bg, path);
                        g.DrawPath(border, path);
                    }

                    float dotY = (h - dotSz) / 2f;
                    using (var db = new SolidBrush(dot))
                        g.FillEllipse(db, padL, dotY, dotSz, dotSz);

                    float tx = padL + dotSz + gap;
                    float ty = (h - textSz.Height) / 2f - 0.5f;
                    using (var tb = new SolidBrush(Color.FromArgb(236, 242, 244, 248)))
                        g.DrawString(text, pillFont, tb, tx, ty);
                }

                IntPtr screenDc = IntPtr.Zero, memDc = IntPtr.Zero, hBmp = IntPtr.Zero, oldBmp = IntPtr.Zero;
                try
                {
                    screenDc = GetDC(IntPtr.Zero);
                    memDc = CreateCompatibleDC(screenDc);
                    hBmp = bmp.GetHbitmap(Color.FromArgb(0));
                    oldBmp = SelectObject(memDc, hBmp);
                    var size = new SIZE { cx = w, cy = h };
                    var src = new POINT { X = 0, Y = 0 };
                    var dst = new POINT { X = x, Y = y };
                    var blend = new BLENDFUNCTION { BlendOp = AC_SRC_OVER, BlendFlags = 0, SourceConstantAlpha = 255, AlphaFormat = AC_SRC_ALPHA };
                    UpdateLayeredWindow(Handle, screenDc, ref dst, ref size, memDc, ref src, 0, ref blend, ULW_ALPHA);
                }
                finally
                {
                    if (oldBmp != IntPtr.Zero && memDc != IntPtr.Zero) SelectObject(memDc, oldBmp);
                    if (hBmp != IntPtr.Zero) DeleteObject(hBmp);
                    if (memDc != IntPtr.Zero) DeleteDC(memDc);
                    if (screenDc != IntPtr.Zero) ReleaseDC(IntPtr.Zero, screenDc);
                }
            }

            if (!visible)
            {
                SetWindowPos(Handle, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                ShowWindow(Handle, SW_SHOWNOACTIVATE);
                visible = true;
            }
            else
            {
                SetWindowPos(Handle, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            }
        }

        static GraphicsPath PillPath(RectangleF r, float rad)
        {
            float d = Math.Min(rad * 2, Math.Min(r.Width, r.Height));
            var p = new GraphicsPath();
            p.AddArc(r.X, r.Y, d, d, 180, 90);
            p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
            p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
            p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
            p.CloseFigure();
            return p;
        }

        public void Dispose()
        {
            if (disposed) return;
            disposed = true;
            try { tick.Stop(); tick.Dispose(); } catch { }
            try { pillFont.Dispose(); } catch { }
            try { if (Handle != IntPtr.Zero) DestroyHandle(); } catch { }
        }
    }
}

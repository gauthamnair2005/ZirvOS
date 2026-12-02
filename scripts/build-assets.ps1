# ZirvOS Asset Pipeline: Rasterizes downloaded TrueType fonts (Inter, JetBrains Mono)
# and downloaded generic SVG icons (Lucide MIT) into compact anti-aliased 8-bit alpha atlases
# embedded directly into pure-Rust Ring-3 ZirvUI (`include_bytes!`).

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$GenDir = Join-Path $RepoRoot "assets\generated"
New-Item -ItemType Directory -Force -Path $GenDir | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Xml

$csCode = @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using System.Globalization;
using System.IO;
using System.Text.RegularExpressions;
using System.Xml;

public static class ZirvAssetBuilder {
    public static void BuildFontAtlas(string ttfPath, float pxSize, bool bold, bool monospace, string outPath) {
        using (var pfc = new PrivateFontCollection()) {
            pfc.AddFontFile(ttfPath);
            var family = pfc.Families[0];
            var style = bold ? FontStyle.Bold : FontStyle.Regular;
            if (!family.IsStyleAvailable(style)) style = FontStyle.Regular;

            using (var font = new Font(family, pxSize, style, GraphicsUnit.Pixel))
            using (var measureBmp = new Bitmap(64, 64, PixelFormat.Format32bppArgb))
            using (var mg = Graphics.FromImage(measureBmp)) {
                mg.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
                var sf = new StringFormat(StringFormat.GenericTypographic);
                sf.FormatFlags |= StringFormatFlags.MeasureTrailingSpaces;

                int cellH = (int)Math.Ceiling(font.GetHeight(mg)) + 2;
                int maxW = (int)Math.Ceiling(pxSize * 1.15f) + 2;
                byte[] advances = new byte[95];

                // First pass: measure exact advances for ASCII 0x20..0x7E
                int monoAdv = (int)Math.Round(mg.MeasureString("M", font, 200, sf).Width);
                if (monoAdv < 6) monoAdv = (int)Math.Ceiling(pxSize * 0.6f);

                for (int i = 0; i < 95; i++) {
                    char ch = (char)(32 + i);
                    float w = mg.MeasureString(ch.ToString(), font, 200, sf).Width;
                    int adv = monospace ? monoAdv : (int)Math.Ceiling(w);
                    if (ch == ' ' && adv < (int)(pxSize * 0.28f)) adv = (int)Math.Max(3, pxSize * 0.30f);
                    if (adv < 2) adv = 2;
                    if (adv > maxW) maxW = adv;
                    advances[i] = (byte)Math.Min(255, adv);
                }

                int cellW = maxW + 2;
                using (var ms = new MemoryStream())
                using (var bw = new BinaryWriter(ms)) {
                    // Header: 16 bytes
                    bw.Write((byte)'Z'); bw.Write((byte)'F'); bw.Write((byte)'N'); bw.Write((byte)'T');
                    bw.Write((ushort)cellW);
                    bw.Write((ushort)cellH);
                    bw.Write((ushort)32);
                    bw.Write((ushort)95);
                    bw.Write((ushort)(cellH - 3));
                    bw.Write((ushort)0);
                    bw.Write(advances);

                    using (var bmp = new Bitmap(cellW, cellH, PixelFormat.Format32bppArgb))
                    using (var g = Graphics.FromImage(bmp)) {
                        g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
                        g.SmoothingMode = SmoothingMode.HighQuality;
                        g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                        g.TextContrast = 0;

                        for (int i = 0; i < 95; i++) {
                            g.Clear(Color.FromArgb(0, 0, 0, 0));
                            string s = ((char)(32 + i)).ToString();
                            g.DrawString(s, font, Brushes.White, new PointF(1.0f, 1.0f), sf);

                            for (int y = 0; y < cellH; y++) {
                                for (int x = 0; x < cellW; x++) {
                                    Color c = bmp.GetPixel(x, y);
                                    // Boost slight gamma for crisp dark-UI rendering
                                    int a = c.A;
                                    if (a > 0) {
                                        double norm = a / 255.0;
                                        a = (int)Math.Min(255, Math.Round(Math.Pow(norm, 0.85) * 255.0));
                                    }
                                    bw.Write((byte)a);
                                }
                            }
                        }
                    }

                    File.WriteAllBytes(outPath, ms.ToArray());
                }
            }
        }
    }

    private static float ParseF(string s) {
        return float.Parse(s, CultureInfo.InvariantCulture);
    }

    private static List<string> TokenizePath(string d) {
        var list = new List<string>();
        var matches = Regex.Matches(d, @"[MmLlHhVvAaCcZz]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?");
        foreach (Match m in matches) list.Add(m.Value);
        return list;
    }

    private static void AddSvgArc(GraphicsPath path, float x1, float y1, float rxIn, float ryIn, float phiDeg, bool largeArc, bool sweep, float x2, float y2) {
        if (Math.Abs(x1 - x2) < 1e-4 && Math.Abs(y1 - y2) < 1e-4) return;
        double rx = Math.Abs(rxIn), ry = Math.Abs(ryIn);
        if (rx < 1e-4 || ry < 1e-4) { path.AddLine(x1, y1, x2, y2); return; }

        double phi = phiDeg * Math.PI / 180.0;
        double cosPhi = Math.Cos(phi), sinPhi = Math.Sin(phi);
        double dx2 = (x1 - x2) / 2.0, dy2 = (y1 - y2) / 2.0;
        double x1p = cosPhi * dx2 + sinPhi * dy2;
        double y1p = -sinPhi * dx2 + cosPhi * dy2;

        double lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
        if (lambda > 1.0) { double sq = Math.Sqrt(lambda); rx *= sq; ry *= sq; }

        double num = Math.Max(0.0, rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p);
        double den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
        double coef = Math.Sqrt(den > 1e-9 ? num / den : 0.0);
        if (largeArc == sweep) coef = -coef;

        double cxp = coef * (rx * y1p / ry);
        double cyp = coef * -(ry * x1p / rx);
        double cx = cosPhi * cxp - sinPhi * cyp + (x1 + x2) / 2.0;
        double cy = sinPhi * cxp + cosPhi * cyp + (y1 + y2) / 2.0;

        Func<double, double, double, double, double> vecAngle = (ux, uy, vx, vy) => {
            double dot = ux * vx + uy * vy;
            double len = Math.Sqrt((ux * ux + uy * uy) * (vx * vx + vy * vy));
            double c = Math.Max(-1.0, Math.Min(1.0, len > 1e-9 ? dot / len : 1.0));
            double ang = Math.Acos(c);
            return (ux * vy - uy * vx < 0) ? -ang : ang;
        };

        double ux1 = (x1p - cxp) / rx, uy1 = (y1p - cyp) / ry;
        double ux2 = (-x1p - cxp) / rx, uy2 = (-y1p - cyp) / ry;
        double theta1 = vecAngle(1.0, 0.0, ux1, uy1);
        double dtheta = vecAngle(ux1, uy1, ux2, uy2);
        if (!sweep && dtheta > 0) dtheta -= 2.0 * Math.PI;
        if (sweep && dtheta < 0) dtheta += 2.0 * Math.PI;

        int segs = Math.Max(8, (int)Math.Ceiling(Math.Abs(dtheta) / (Math.PI / 16.0)));
        double prevX = x1, prevY = y1;
        for (int s = 1; s <= segs; s++) {
            double t = theta1 + dtheta * s / segs;
            double ex = rx * Math.Cos(t), ey = ry * Math.Sin(t);
            double nx = cosPhi * ex - sinPhi * ey + cx;
            double ny = sinPhi * ex + cosPhi * ey + cy;
            path.AddLine((float)prevX, (float)prevY, (float)nx, (float)ny);
            prevX = nx; prevY = ny;
        }
    }

    private static void DrawSvgPath(Graphics g, Pen pen, string d) {
        var toks = TokenizePath(d);
        int i = 0;
        char cmd = ' ';
        float cx = 0, cy = 0, sx = 0, sy = 0;
        using (var path = new GraphicsPath()) {
            while (i < toks.Count) {
                if (toks[i].Length == 1 && char.IsLetter(toks[i][0])) {
                    cmd = toks[i][0];
                    i++;
                    if (cmd == 'Z' || cmd == 'z') { path.CloseFigure(); cx = sx; cy = sy; continue; }
                }
                switch (cmd) {
                    case 'M': {
                        float x = ParseF(toks[i++]), y = ParseF(toks[i++]);
                        path.StartFigure(); cx = sx = x; cy = sy = y; cmd = 'L'; break;
                    }
                    case 'm': {
                        float x = cx + ParseF(toks[i++]), y = cy + ParseF(toks[i++]);
                        path.StartFigure(); cx = sx = x; cy = sy = y; cmd = 'l'; break;
                    }
                    case 'L': {
                        float x = ParseF(toks[i++]), y = ParseF(toks[i++]);
                        path.AddLine(cx, cy, x, y); cx = x; cy = y; break;
                    }
                    case 'l': {
                        float x = cx + ParseF(toks[i++]), y = cy + ParseF(toks[i++]);
                        path.AddLine(cx, cy, x, y); cx = x; cy = y; break;
                    }
                    case 'H': {
                        float x = ParseF(toks[i++]);
                        path.AddLine(cx, cy, x, cy); cx = x; break;
                    }
                    case 'h': {
                        float x = cx + ParseF(toks[i++]);
                        path.AddLine(cx, cy, x, cy); cx = x; break;
                    }
                    case 'V': {
                        float y = ParseF(toks[i++]);
                        path.AddLine(cx, cy, cx, y); cy = y; break;
                    }
                    case 'v': {
                        float y = cy + ParseF(toks[i++]);
                        path.AddLine(cx, cy, cx, y); cy = y; break;
                    }
                    case 'A':
                    case 'a': {
                        bool rel = (cmd == 'a');
                        float rx = ParseF(toks[i++]), ry = ParseF(toks[i++]);
                        float rot = ParseF(toks[i++]);
                        bool large = ParseF(toks[i++]) != 0;
                        bool sweep = ParseF(toks[i++]) != 0;
                        float x = ParseF(toks[i++]) + (rel ? cx : 0);
                        float y = ParseF(toks[i++]) + (rel ? cy : 0);
                        AddSvgArc(path, cx, cy, rx, ry, rot, large, sweep, x, y);
                        cx = x; cy = y; break;
                    }
                    case 'C':
                    case 'c': {
                        bool rel = (cmd == 'c');
                        float x1 = ParseF(toks[i++]) + (rel ? cx : 0);
                        float y1 = ParseF(toks[i++]) + (rel ? cy : 0);
                        float x2 = ParseF(toks[i++]) + (rel ? cx : 0);
                        float y2 = ParseF(toks[i++]) + (rel ? cy : 0);
                        float x = ParseF(toks[i++]) + (rel ? cx : 0);
                        float y = ParseF(toks[i++]) + (rel ? cy : 0);
                        path.AddBezier(cx, cy, x1, y1, x2, y2, x, y);
                        cx = x; cy = y; break;
                    }
                    default: i++; break;
                }
            }
            g.DrawPath(pen, path);
        }
    }

    private static void DrawRoundedRect(Graphics g, Pen pen, float x, float y, float w, float h, float rx) {
        if (rx <= 0.1f) { g.DrawRectangle(pen, x, y, w, h); return; }
        float d = Math.Min(rx * 2f, Math.Min(w, h));
        using (var path = new GraphicsPath()) {
            path.AddArc(x, y, d, d, 180, 90);
            path.AddArc(x + w - d, y, d, d, 270, 90);
            path.AddArc(x + w - d, y + h - d, d, d, 0, 90);
            path.AddArc(x, y + h - d, d, d, 90, 90);
            path.CloseFigure();
            g.DrawPath(pen, path);
        }
    }

    public static void BuildIconAtlas(string[] svgPaths, int sizePx, string outPath) {
        using (var ms = new MemoryStream())
        using (var bw = new BinaryWriter(ms)) {
            bw.Write((byte)'Z'); bw.Write((byte)'I'); bw.Write((byte)'C'); bw.Write((byte)'N');
            bw.Write((ushort)sizePx);
            bw.Write((ushort)svgPaths.Length);

            float scale = sizePx / 24.0f;
            foreach (var svgPath in svgPaths) {
                var doc = new XmlDocument();
                doc.Load(svgPath);
                using (var bmp = new Bitmap(sizePx, sizePx, PixelFormat.Format32bppArgb))
                using (var g = Graphics.FromImage(bmp))
                using (var pen = new Pen(Color.White, 2.0f)) {
                    g.Clear(Color.FromArgb(0, 0, 0, 0));
                    g.SmoothingMode = SmoothingMode.HighQuality;
                    g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                    g.ScaleTransform(scale, scale);
                    pen.StartCap = LineCap.Round;
                    pen.EndCap = LineCap.Round;
                    pen.LineJoin = LineJoin.Round;

                    foreach (XmlNode node in doc.DocumentElement.ChildNodes) {
                        if (node.NodeType != XmlNodeType.Element) continue;
                        var el = (XmlElement)node;
                        switch (el.LocalName) {
                            case "path":
                                DrawSvgPath(g, pen, el.GetAttribute("d"));
                                break;
                            case "rect": {
                                float x = el.HasAttribute("x") ? ParseF(el.GetAttribute("x")) : 0;
                                float y = el.HasAttribute("y") ? ParseF(el.GetAttribute("y")) : 0;
                                float w = ParseF(el.GetAttribute("width"));
                                float h = ParseF(el.GetAttribute("height"));
                                float rx = el.HasAttribute("rx") ? ParseF(el.GetAttribute("rx")) : 0;
                                DrawRoundedRect(g, pen, x, y, w, h, rx);
                                break;
                            }
                            case "ellipse": {
                                float cx = ParseF(el.GetAttribute("cx"));
                                float cy = ParseF(el.GetAttribute("cy"));
                                float rx = ParseF(el.GetAttribute("rx"));
                                float ry = ParseF(el.GetAttribute("ry"));
                                g.DrawEllipse(pen, cx - rx, cy - ry, rx * 2, ry * 2);
                                break;
                            }
                            case "circle": {
                                float cx = ParseF(el.GetAttribute("cx"));
                                float cy = ParseF(el.GetAttribute("cy"));
                                float r = ParseF(el.GetAttribute("r"));
                                g.DrawEllipse(pen, cx - r, cy - r, r * 2, r * 2);
                                break;
                            }
                            case "line": {
                                float x1 = ParseF(el.GetAttribute("x1"));
                                float y1 = ParseF(el.GetAttribute("y1"));
                                float x2 = ParseF(el.GetAttribute("x2"));
                                float y2 = ParseF(el.GetAttribute("y2"));
                                g.DrawLine(pen, x1, y1, x2, y2);
                                break;
                            }
                        }
                    }

                    for (int y = 0; y < sizePx; y++) {
                        for (int x = 0; x < sizePx; x++) {
                            bw.Write(bmp.GetPixel(x, y).A);
                        }
                    }
                }
            }

            File.WriteAllBytes(outPath, ms.ToArray());
        }
    }
}
'@

Add-Type -TypeDefinition $csCode -ReferencedAssemblies System.Drawing, System.Xml

$UiFont   = Join-Path $RepoRoot "assets\fonts\ui-regular.ttf"
$MonoFont = Join-Path $RepoRoot "assets\fonts\mono-regular.ttf"

Write-Host "==> Rasterizing Inter 15px (UI Regular)..." -ForegroundColor Cyan
[ZirvAssetBuilder]::BuildFontAtlas($UiFont, 14.5, $false, $false, (Join-Path $GenDir "font_ui_15.bin"))

Write-Host "==> Rasterizing Inter 28px (UI Heading)..." -ForegroundColor Cyan
[ZirvAssetBuilder]::BuildFontAtlas($UiFont, 28.0, $true, $false, (Join-Path $GenDir "font_ui_28.bin"))

Write-Host "==> Rasterizing JetBrains Mono 14px (Terminal Mono)..." -ForegroundColor Cyan
[ZirvAssetBuilder]::BuildFontAtlas($MonoFont, 13.5, $false, $true, (Join-Path $GenDir "font_mono_14.bin"))

# Fixed generic icon order matching crates/zirv-flux/src/assets.rs enum IconId
$IconOrder = @(
    "launcher.svg",
    "terminal.svg",
    "sysmon.svg",
    "hardware.svg",
    "storage.svg",
    "display.svg",
    "power.svg",
    "reboot.svg",
    "close.svg",
    "network.svg",
    "notes.svg",
    "calculator.svg",
    "clock.svg",
    "minimize.svg",
    "gamepad.svg"
) | ForEach-Object { Join-Path $RepoRoot "assets\icons\$_" }

Write-Host "==> Rasterizing 15 generic SVG icons @ 28x28, 18x18, 12x12..." -ForegroundColor Cyan
[ZirvAssetBuilder]::BuildIconAtlas($IconOrder, 28, (Join-Path $GenDir "icons_28.bin"))
[ZirvAssetBuilder]::BuildIconAtlas($IconOrder, 18, (Join-Path $GenDir "icons_18.bin"))
[ZirvAssetBuilder]::BuildIconAtlas($IconOrder, 12, (Join-Path $GenDir "icons_12.bin"))

Get-ChildItem $GenDir | Format-Table Name, Length -AutoSize

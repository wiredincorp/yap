using Microsoft.UI.Composition;
using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Windows.UI;
using System.Runtime.InteropServices;
using System.Text;

namespace MicChain.App;

/// <summary>Owns one window's material. Every editor gets its own controller.</summary>
internal sealed class WindowAppearance(Window window)
{
    private TintedBackdrop? _material;
    private string _kind = "Solid";

    public string Apply(FrameworkElement root, UiPreferences preferences, bool light, bool highContrast, Color contrastBackground)
    {
        var tint = ReadColor(preferences.Tint);
        var strength = preferences.TintStrength / 100.0;
        var kind = preferences.Background;
        var supported = kind switch
        {
            "Mica" or "Mica Alt" => MicaController.IsSupported(),
            "Acrylic" => DesktopAcrylicController.IsSupported(),
            _ => false
        };
        if (highContrast || !supported)
        {
            window.SystemBackdrop = null; _material = null; _kind = "Solid";
            SetBackground(root, new SolidColorBrush(highContrast ? contrastBackground : WindowColor(preferences, light)));
            return highContrast ? "Windows high contrast uses a solid background."
                : kind is "Mica" or "Mica Alt" or "Acrylic" ? $"{kind} is unavailable in this session; using a tinted solid background."
                : "Choose Mica, Mica Alt or Acrylic to tint the window.";
        }
        if (_material is null || _kind != kind)
        {
            window.SystemBackdrop = null;
            _material = new TintedBackdrop(kind);
            _kind = kind;
            _material.Update(tint, strength, light);
            window.SystemBackdrop = _material;
        }
        else { _material.Update(tint, strength, light); }
        SetBackground(root, new SolidColorBrush(Microsoft.UI.Colors.Transparent));
        return $"{kind} tint applied. Windows may use the solid fallback when inactive or transparency is unavailable.";
    }

    // Called from Window.Closed. WinUI disconnects the target and invokes
    // OnTargetDisconnected; do not mutate a closed window's backdrop property.
    public void Close() { _material = null; }

    private static void SetBackground(FrameworkElement root, Brush background)
    {
        if (root is Microsoft.UI.Xaml.Controls.Panel panel) { panel.Background = background; }
        else if (root is Microsoft.UI.Xaml.Controls.Control control) { control.Background = background; }
    }

    internal static Color ReadColor(string text)
    {
        if (!UiPreferences.TryNormalizeTint(text, out var normalized)) { normalized = "#A6FF00"; }
        return Color.FromArgb(255, Convert.ToByte(normalized[1..3],16), Convert.ToByte(normalized[3..5],16), Convert.ToByte(normalized[5..7],16));
    }
    internal static Color Blend(Color background, Color tint, double amount) => Color.FromArgb(255,
        (byte)Math.Round(background.R + (tint.R-background.R)*amount),
        (byte)Math.Round(background.G + (tint.G-background.G)*amount),
        (byte)Math.Round(background.B + (tint.B-background.B)*amount));

    /// <summary>The untinted window colour of each theme.</summary>
    internal static Color BaseColor(bool light) => light ? Color.FromArgb(255,247,247,242) : Color.FromArgb(255,25,27,25);

    /// <summary>
    /// The window colour at a tint strength (0..1). Strength mixes the theme's
    /// base toward the tint's hue and saturation at a fixed lightness, not
    /// toward the raw tint: 100% is the full, saturated hue while text keeps
    /// its contrast, and a bright tint such as chartreuse cannot wash a dark
    /// window out.
    /// </summary>
    internal static Color Tinted(Color tint, double strength, bool light) =>
        Blend(BaseColor(light), DeepTint(tint, light), Math.Clamp(strength, 0, 1));

    /// <summary>The window colour for these preferences; Solid is never tinted.</summary>
    internal static Color WindowColor(UiPreferences preferences, bool light) => preferences.Background == "Solid"
        ? BaseColor(light) : Tinted(ReadColor(preferences.Tint), preferences.TintStrength / 100.0, light);

    /// <summary>
    /// The tint's hue and saturation at the lightness 100% strength reaches:
    /// 22% in dark theme (under white text) and 87% in light theme (a pastel
    /// under black text).
    /// </summary>
    internal static Color DeepTint(Color tint, bool light)
    {
        double r = tint.R / 255.0, g = tint.G / 255.0, b = tint.B / 255.0;
        double max = Math.Max(r, Math.Max(g, b)), min = Math.Min(r, Math.Min(g, b)), delta = max - min;
        var lightness = (max + min) / 2;
        var saturation = delta == 0 ? 0 : delta / (1 - Math.Abs(2 * lightness - 1));
        var hue = delta == 0 ? 0 : max == r ? (g - b) / delta % 6 : max == g ? (b - r) / delta + 2 : (r - g) / delta + 4;
        if (hue < 0) { hue += 6; }
        return FromHsl(hue, Math.Min(saturation, 1), light ? 0.87 : 0.22);
    }

    /// <param name="hue">In sixths of a turn, 0..6.</param>
    private static Color FromHsl(double hue, double saturation, double lightness)
    {
        var chroma = (1 - Math.Abs(2 * lightness - 1)) * saturation;
        var x = chroma * (1 - Math.Abs(hue % 2 - 1));
        var (r, g, b) = hue switch
        {
            < 1 => (chroma, x, 0.0), < 2 => (x, chroma, 0.0), < 3 => (0.0, chroma, x),
            < 4 => (0.0, x, chroma), < 5 => (x, 0.0, chroma), _ => (chroma, 0.0, x),
        };
        var m = lightness - chroma / 2;
        static byte Channel(double value) => (byte)Math.Round(Math.Clamp(value, 0, 1) * 255);
        return Color.FromArgb(255, Channel(r + m), Channel(g + m), Channel(b + m));
    }

    /// <summary>
    /// The footer's layer: a little shade (dark theme) or light (light theme)
    /// over the window, not a neutral colour of its own, so the tint reads
    /// through it like everywhere else.
    /// </summary>
    internal static Color FooterLayer(bool light) => light ? Color.FromArgb(84,255,255,255) : Color.FromArgb(56,0,0,0);

    /// <summary>
    /// Dialogs (presets, the command palette, the setup guide): the window
    /// colour lifted a little and opaque, so they keep the tint while nothing
    /// behind them reads through their text.
    /// </summary>
    internal static Color DialogColor(UiPreferences preferences, bool light)
    {
        var lifted = Blend(WindowColor(preferences, light), Microsoft.UI.Colors.White, light ? 0.55 : 0.05);
        return Color.FromArgb(255, lifted.R, lifted.G, lifted.B);
    }

    /// <summary>
    /// Behind dialogs: the window blurs and dims, so only the dialog reads.
    /// In-app acrylic blurs yap's own content whatever the window's material
    /// (Mica, Acrylic or solid); with Windows' transparency effects off it
    /// shows its fallback, the same dimming without the blur. High contrast:
    /// the system background, mostly opaque.
    /// </summary>
    internal static Brush ScrimBrush(bool light, bool highContrast, Color contrastBackground) => highContrast
        ? new SolidColorBrush(Color.FromArgb(200, contrastBackground.R, contrastBackground.G, contrastBackground.B))
        : new AcrylicBrush
        {
            TintColor = light ? Color.FromArgb(255, 24, 24, 24) : Microsoft.UI.Colors.Black,
            TintOpacity = light ? 0.28 : 0.5,
            TintLuminosityOpacity = light ? 0.3 : 0.55,
            FallbackColor = light ? Color.FromArgb(120, 0, 0, 0) : Color.FromArgb(170, 0, 0, 0),
        };

    /// <summary>The engine owns native plugin windows; theme only its editor captions.</summary>
    internal static void ApplyPluginCaptions(uint enginePid, UiPreferences preferences, bool light, bool highContrast)
    {
        uint caption = highContrast ? uint.MaxValue : ColorRef(WindowColor(preferences, light));
        uint text = highContrast ? uint.MaxValue : light ? 0x001B1B19u : 0x00F2F2F2u;
        uint dark = !highContrast && !light ? 1u : 0u;
        EnumWindows((hwnd, _) =>
        {
            GetWindowThreadProcessId(hwnd, out var pid);
            if (pid != enginePid) { return true; }
            var name = new StringBuilder(64);
            GetClassName(hwnd, name, name.Capacity);
            if (name.ToString() != "YapPluginEditor") { return true; }
            // DWM colors are COLORREF (0x00BBGGRR). Defaults preserve Windows
            // high contrast; unavailable attributes leave the system caption.
            DwmSetWindowAttribute(hwnd, 20 /* immersive dark mode */, ref dark, sizeof(uint));
            DwmSetWindowAttribute(hwnd, 35 /* caption color */, ref caption, sizeof(uint));
            DwmSetWindowAttribute(hwnd, 36 /* text color */, ref text, sizeof(uint));
            return true;
        }, 0);
    }

    private static uint ColorRef(Color color) => (uint)(color.R | color.G << 8 | color.B << 16);
    private delegate bool EnumWindowCallback(nint hwnd, nint parameter);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumWindows(EnumWindowCallback callback, nint parameter);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(nint hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetClassName(nint hwnd, StringBuilder name, int maxCount);
    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(nint hwnd, int attribute, ref uint value, int size);
}

/// <summary>
/// Custom SystemBackdrop exposes controller tint properties while WinUI owns
/// activation/theme/accessibility configuration and target connect/disconnect.
/// </summary>
internal sealed class TintedBackdrop(string kind) : SystemBackdrop
{
    private MicaController? _mica;
    private DesktopAcrylicController? _acrylic;
    private Color _tint;
    private double _strength;
    private bool _light;
    private SystemBackdropConfiguration? _configuration;

    public void Update(Color tint, double strength, bool light)
    {
        _tint = tint; _strength = strength; _light = light;
        ApplyPalette();
    }

    protected override void OnTargetConnected(ICompositionSupportsSystemBackdrop connectedTarget, XamlRoot xamlRoot)
    {
        base.OnTargetConnected(connectedTarget, xamlRoot);
        var configuration = GetDefaultSystemBackdropConfiguration(connectedTarget, xamlRoot);
        _configuration=configuration;
        if (kind == "Acrylic")
        {
            _acrylic = new DesktopAcrylicController();
            _acrylic.SetSystemBackdropConfiguration(configuration);
            _acrylic.AddSystemBackdropTarget(connectedTarget);
        }
        else
        {
            _mica = new MicaController { Kind = kind == "Mica Alt" ? MicaKind.BaseAlt : MicaKind.Base };
            _mica.SetSystemBackdropConfiguration(configuration);
            _mica.AddSystemBackdropTarget(connectedTarget);
        }
        ApplyPalette();
    }

    protected override void OnDefaultSystemBackdropConfigurationChanged(ICompositionSupportsSystemBackdrop target, XamlRoot xamlRoot)
    {
        // The custom material owns its palette. Use the configuration that
        // WinUI maintains, rather than re-entering the base target lookup while
        // theme/popup targets are being connected or disconnected.
        if(_configuration is null){return;}
        _light = _configuration.Theme == SystemBackdropTheme.Light;
        ApplyPalette();
    }

    private void ApplyPalette()
    {
        // The material's tint is the solid window's colour, so a window that
        // falls back (inactive, transparency off) keeps its look. Strength also
        // raises how much of the material is that colour: at 100% the tint
        // covers the backdrop evenly instead of letting bright or dark patches
        // of the desktop through the luminosity layer. Windows still owns the
        // material's policy (inactive, battery saver, transparency off).
        var color = WindowAppearance.Tinted(_tint, _strength, _light);
        var s = (float)Math.Clamp(_strength, 0, 1);
        if (_mica is { } mica)
        {
            mica.TintColor = color; mica.TintOpacity = _light ? 0.5f + 0.35f * s : 0.8f + 0.15f * s;
            mica.LuminosityOpacity = 1; mica.FallbackColor = color;
        }
        if (_acrylic is { } acrylic)
        {
            acrylic.TintColor = color; acrylic.TintOpacity = _light ? 0.8f + 0.15f * s : 0.9f + 0.08f * s;
            acrylic.LuminosityOpacity = _light ? 0.9f + 0.06f * s : 0.72f + 0.2f * s; acrylic.FallbackColor = color;
        }
    }

    protected override void OnTargetDisconnected(ICompositionSupportsSystemBackdrop disconnectedTarget)
    {
        _configuration=null;
        _mica?.RemoveSystemBackdropTarget(disconnectedTarget); _mica?.Dispose(); _mica = null;
        _acrylic?.RemoveSystemBackdropTarget(disconnectedTarget); _acrylic?.Dispose(); _acrylic = null;
        base.OnTargetDisconnected(disconnectedTarget);
    }
}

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
        var baseColor = light ? Color.FromArgb(255,247,247,242) : Color.FromArgb(255,25,27,25);
        var tint = ReadColor(preferences.Tint);
        var strength = preferences.TintStrength / 100.0;
        var fallback = Blend(baseColor, tint, strength * 0.35);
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
            SetBackground(root,
                highContrast ? new SolidColorBrush(contrastBackground) : kind == "Gradient"
                    ? new LinearGradientBrush
                    {
                        StartPoint = new(0,0), EndPoint = new(1,1),
                        GradientStops = { new() { Color = fallback, Offset = 0 }, new() { Color = baseColor, Offset = 1 } }
                    }
                    : new SolidColorBrush(kind == "Solid" ? baseColor : fallback));
            return highContrast ? "Windows high contrast uses a solid background."
                : kind is "Mica" or "Mica Alt" or "Acrylic" ? $"{kind} is unavailable in this session; using a tinted solid background."
                : kind == "Solid" ? "Choose a material or Gradient to customize the window tint." : "Gradient tint is applied to the window.";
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

    /// <summary>The engine owns native plugin windows; theme only its editor captions.</summary>
    internal static void ApplyPluginCaptions(uint enginePid, UiPreferences preferences, bool light, bool highContrast)
    {
        var background = light ? Color.FromArgb(255,247,247,242) : Color.FromArgb(255,25,27,25);
        if (preferences.Background != "Solid") { background = Blend(background, ReadColor(preferences.Tint), preferences.TintStrength / 100.0 * 0.35); }
        uint caption = highContrast ? uint.MaxValue : ColorRef(background);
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
        var background = _light ? Color.FromArgb(255,247,247,242) : Color.FromArgb(255,25,27,25);
        var fallback = WindowAppearance.Blend(background,_tint,_strength * 0.35);
        // Tint the theme's base rather than painting a bright raw RGB color
        // behind theme text. Strength controls chroma; material opacity retains
        // the native dark/light recipe and Windows still controls its policy.
        var materialTint = WindowAppearance.Blend(background,_tint,_strength * (_light ? 0.18 : 0.3));
        if (_mica is { } mica)
        {
            mica.TintColor = materialTint; mica.TintOpacity = _light ? 0.5f : 0.8f;
            mica.LuminosityOpacity = 1; mica.FallbackColor = fallback;
        }
        if (_acrylic is { } acrylic)
        {
            acrylic.TintColor = materialTint; acrylic.TintOpacity = _light ? 0.8f : 0.96f;
            acrylic.LuminosityOpacity = _light ? 0.9f : 0.64f; acrylic.FallbackColor = fallback;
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

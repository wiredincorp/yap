using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;

namespace MicChain.App;

/// <summary>
/// An executable's own icon, read straight from the file. The shell's
/// thumbnails are not dependable for programs: a busy or cold cache answers
/// with a generic icon or nothing.
/// </summary>
internal static class AppIcons
{
    private static readonly Dictionary<string, Task<(int Size, byte[] Pixels)?>> Cache = new(StringComparer.OrdinalIgnoreCase);

    // Keep the fallback (a tag or glyph) under the image. A strip can change
    // membership while a cold executable is still being read.
    public static void Show(Grid tile, string? path, int size)
    {
        if (string.Equals(tile.Tag as string, path, StringComparison.OrdinalIgnoreCase)) { return; }
        tile.Tag = path;
        if (tile.Children.Count > 1) { tile.Children.RemoveAt(1); }
        if (tile.Children.Count > 0) { tile.Children[0].Opacity = 1; }
        if (!string.IsNullOrEmpty(path)) { _ = InstallAsync(tile, path, size); }
    }

    private static async Task InstallAsync(Grid tile, string path, int size)
    {
        if (await LoadAsync(path, size * 2) is not { } source
            || !string.Equals(tile.Tag as string, path, StringComparison.OrdinalIgnoreCase)
            || tile.Children.Count != 1) { return; }
        tile.Children[0].Opacity = 0;
        tile.Children.Add(new Image { Source = source, Width = size, Height = size, Stretch = Stretch.Uniform });
    }

    /// <summary>The icon at <paramref name="size"/> pixels square, or null when the file has none or can't be read.</summary>
    public static async Task<ImageSource?> LoadAsync(string path, int size)
    {
        var key = $"{size}|{path}";
        if (!Cache.TryGetValue(key, out var reading)) { Cache[key] = reading = Task.Run(() => Read(path, size)); }
        if (await reading is not { } icon) { return null; }
        var bitmap = new WriteableBitmap(icon.Size, icon.Size);
        using (var stream = bitmap.PixelBuffer.AsStream()) { stream.Write(icon.Pixels); }
        bitmap.Invalidate();
        return bitmap;
    }

    /// <summary>Premultiplied BGRA pixels of the file's first icon.</summary>
    private static (int, byte[])? Read(string path, int size)
    {
        var icons = new nint[1];
        var ids = new uint[1];
        if (PrivateExtractIconsW(path, 0, size, size, icons, ids, 1, 0) == 0 || icons[0] == 0) { return null; }
        var icon = icons[0];
        try
        {
            if (!GetIconInfo(icon, out var info)) { return null; }
            try
            {
                var colour = Bits(info.Color, size);
                if (colour is null) { return null; }
                // An icon without alpha takes its shape from the mask: black is opaque.
                var hasAlpha = false;
                for (var i = 3; i < colour.Length; i += 4) { if (colour[i] != 0) { hasAlpha = true; break; } }
                var mask = hasAlpha ? null : Bits(info.Mask, size);
                for (var i = 0; i < colour.Length; i += 4)
                {
                    var alpha = hasAlpha ? colour[i + 3] : mask is not null && mask[i] == 0 ? (byte)255 : (byte)0;
                    colour[i] = (byte)(colour[i] * alpha / 255);
                    colour[i + 1] = (byte)(colour[i + 1] * alpha / 255);
                    colour[i + 2] = (byte)(colour[i + 2] * alpha / 255);
                    colour[i + 3] = alpha;
                }
                return (size, colour);
            }
            finally
            {
                if (info.Color != 0) { DeleteObject(info.Color); }
                if (info.Mask != 0) { DeleteObject(info.Mask); }
            }
        }
        finally { DestroyIcon(icon); }
    }

    /// <summary>A bitmap's pixels as 32-bit top-down BGRA, or null.</summary>
    private static byte[]? Bits(nint bitmap, int size)
    {
        if (bitmap == 0) { return null; }
        var header = new BitmapInfoHeader
        {
            Size = (uint)Marshal.SizeOf<BitmapInfoHeader>(), Width = size, Height = -size, Planes = 1, BitCount = 32,
        };
        var pixels = new byte[size * size * 4];
        var dc = GetDC(0);
        try { return GetDIBits(dc, bitmap, 0, (uint)size, pixels, ref header, 0) == size ? pixels : null; }
        finally { ReleaseDC(0, dc); }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IconInfo
    {
        public int IsIcon;
        public uint HotspotX, HotspotY;
        public nint Mask, Color;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BitmapInfoHeader
    {
        public uint Size;
        public int Width, Height;
        public ushort Planes, BitCount;
        public uint Compression, SizeImage;
        public int XPelsPerMeter, YPelsPerMeter;
        public uint ClrUsed, ClrImportant;
        // Room for the colour table GetDIBits may write after the header; 32-bit RGB writes none.
        public uint Spare0, Spare1, Spare2, Spare3;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern uint PrivateExtractIconsW(string file, int index, int width, int height, nint[] icons, uint[] ids, uint count, uint flags);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetIconInfo(nint icon, out IconInfo info);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DestroyIcon(nint icon);

    [DllImport("gdi32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DeleteObject(nint handle);

    [DllImport("user32.dll")]
    private static extern nint GetDC(nint window);

    [DllImport("user32.dll")]
    private static extern int ReleaseDC(nint window, nint dc);

    [DllImport("gdi32.dll")]
    private static extern int GetDIBits(nint dc, nint bitmap, uint start, uint lines, [Out] byte[] bits, ref BitmapInfoHeader info, uint usage);
}

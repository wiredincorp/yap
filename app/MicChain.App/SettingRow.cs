using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.Foundation;

namespace MicChain.App;

/// <summary>
/// One line of a Settings group: what it is on the left (a title and an
/// optional one-line explanation), the control on the right. When the window
/// is too narrow for both, the control moves under the text. The control is
/// the row's last child (the content in XAML); <see cref="Title"/> and
/// <see cref="Description"/> are drawn by the row.
/// </summary>
public sealed class SettingRow : Panel
{
    private const double Gap = 16, MinTextWidth = 150, StackedGap = 10;
    private readonly TextBlock _title = TextStyles.Text("", TextStyles.Body, wrap: true);
    private readonly TextBlock _description = TextStyles.Text("", TextStyles.SecondaryCaption, wrap: true);
    private readonly StackPanel _text = new() { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
    private bool _stacked;

    public SettingRow()
    {
        _description.Visibility = Visibility.Collapsed;
        _text.Children.Add(_title);
        _text.Children.Add(_description);
        Children.Add(_text);
        Padding = new Thickness(16, 12, 16, 12);
        MinHeight = 52;
    }

    public Thickness Padding { get; set; }

    public string Title
    {
        get => _title.Text;
        set => _title.Text = value;
    }

    public string Description
    {
        get => _description.Text;
        set
        {
            _description.Text = value;
            _description.Visibility = string.IsNullOrEmpty(value) ? Visibility.Collapsed : Visibility.Visible;
        }
    }

    /// <summary>The explanation's text block, for rows whose explanation is set from code.</summary>
    public TextBlock DescriptionBlock => _description;

    private UIElement? Control => Children.Count > 1 ? Children[^1] : null;

    protected override Size MeasureOverride(Size available)
    {
        var width = Math.Max(0, available.Width - Padding.Left - Padding.Right);
        var control = Control;
        var controlSize = new Size();
        if (control is not null)
        {
            control.Measure(new Size(width, double.PositiveInfinity));
            controlSize = control.DesiredSize;
        }
        _stacked = control is not null && width - controlSize.Width - Gap < MinTextWidth;
        double height;
        if (_stacked)
        {
            _text.Measure(new Size(width, double.PositiveInfinity));
            height = _text.DesiredSize.Height + StackedGap + controlSize.Height;
        }
        else
        {
            _text.Measure(new Size(Math.Max(0, width - controlSize.Width - (control is null ? 0 : Gap)), double.PositiveInfinity));
            height = Math.Max(_text.DesiredSize.Height, controlSize.Height);
        }
        height = Math.Max(MinHeight, height + Padding.Top + Padding.Bottom);
        return new Size(double.IsInfinity(available.Width) ? width + Padding.Left + Padding.Right : available.Width, height);
    }

    protected override Size ArrangeOverride(Size final)
    {
        var left = Padding.Left;
        var width = Math.Max(0, final.Width - Padding.Left - Padding.Right);
        var inner = Math.Max(0, final.Height - Padding.Top - Padding.Bottom);
        var control = Control as FrameworkElement;
        if (_stacked && control is not null)
        {
            var textHeight = _text.DesiredSize.Height;
            _text.Arrange(new Rect(left, Padding.Top, width, textHeight));
            // Keep switches on the same trailing edge even when text wraps
            // onto its own row. Wider editors can use the full line.
            var controlWidth = control.HorizontalAlignment == HorizontalAlignment.Stretch && double.IsNaN(control.Width)
                ? Math.Min(width, control.MaxWidth)
                : Math.Min(width, control.DesiredSize.Width);
            var x = control.HorizontalAlignment == HorizontalAlignment.Right ? left + width - controlWidth : left;
            control.Arrange(new Rect(x, Padding.Top + textHeight + StackedGap, controlWidth, control.DesiredSize.Height));
            return final;
        }
        var controlSize = control?.DesiredSize ?? new Size();
        var textWidth = Math.Max(0, width - controlSize.Width - (control is null ? 0 : Gap));
        _text.Arrange(new Rect(left, Padding.Top + (inner - _text.DesiredSize.Height) / 2, textWidth, _text.DesiredSize.Height));
        control?.Arrange(new Rect(left + width - controlSize.Width, Padding.Top + (inner - controlSize.Height) / 2, controlSize.Width, controlSize.Height));
        return final;
    }
}

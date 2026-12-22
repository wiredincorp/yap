using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// The footer in the user's order with the parts they hid left out, in both
/// the one-row layout of wide windows and the rows of tabbed ones, and the
/// panel that arranges it (the footer's right-click menu, or Ctrl+K).
/// </summary>
public sealed partial class MainWindow
{
    private Flyout? _footerCustomizer;
    private StackPanel? _footerRows;
    private Button? _footerReset;
    private string? _draggingPart;

    private IReadOnlyList<string> FooterOrder => FooterLayout.Order(_preferences.FooterOrder);
    private IReadOnlyList<string> FooterHidden => FooterLayout.Hidden(_preferences.FooterHidden);

    private FrameworkElement FooterPart(string id) => id switch
    {
        FooterLayout.Meters => MeterPanel,
        FooterLayout.Input => MicStatusButton,
        FooterLayout.Latency => StreamStatusButton,
        FooterLayout.Status => ListeningButton,
        FooterLayout.Headphones => HeadphoneStatusButton,
        FooterLayout.Presets => FooterPresets,
        _ => Transport,
    };

    /// <summary>
    /// Puts the footer's parts in their cells. Wide windows: one row in the
    /// user's order, the meters taking the room that is left (or, without
    /// them, a gap before the last part so it keeps to the right edge).
    /// Tabbed windows: the meters on a row of their own, before or after a
    /// row of presets and transport (two rows when very narrow).
    /// </summary>
    private void ApplyFooterLayout()
    {
        if (_layoutMode is not { } mode) { return; }
        var tabs = mode.Tabs;
        _footerHeadphones = HeadphonesInFooter(tabs);
        var visible = FooterLayout.Visible(_preferences.FooterOrder, _preferences.FooterHidden, tabs, _footerHeadphones).ToList();
        foreach (var id in FooterLayout.Default.Where(id => id != FooterLayout.Presets))
        {
            FooterPart(id).Visibility = visible.Contains(id) ? Visibility.Visible : Visibility.Collapsed;
        }
        // Keep the monitor reachable in compact layouts and when the full picker is hidden.
        MonitorMenuButton.Visibility = visible.Contains(FooterLayout.Status) ? Visibility.Collapsed : Visibility.Visible;
        UpdateFooterPresets();

        var columns = Footer.ColumnDefinitions;
        columns.Clear();
        var star = new GridLength(1, GridUnitType.Star);
        static void Put(FrameworkElement part, int row, int column, int span)
        {
            Grid.SetRow(part, row);
            Grid.SetColumn(part, column);
            Grid.SetColumnSpan(part, span);
        }
        Transport.HorizontalAlignment = HorizontalAlignment.Right;

        if (!tabs)
        {
            var meters = visible.Contains(FooterLayout.Meters);
            for (var i = 0; i < visible.Count; i++)
            {
                var id = visible[i];
                if (!meters && i == visible.Count - 1) { columns.Add(new ColumnDefinition { Width = star }); }
                columns.Add(id == FooterLayout.Meters ? new ColumnDefinition { Width = star, MinWidth = 120 } : new ColumnDefinition { Width = GridLength.Auto });
                Put(FooterPart(id), 0, columns.Count - 1, 1);
            }
            if (columns.Count == 0) { columns.Add(new ColumnDefinition { Width = star }); }
            return;
        }

        var controls = visible.Where(id => id != FooterLayout.Meters).ToList();
        var metersFirst = controls.Count == 0 || visible.IndexOf(FooterLayout.Meters) < visible.IndexOf(controls[0]);
        var together = controls.Count == 2 && !mode.SplitBottom;
        // Presets, or headphone EQ in their place, take the row's room; the transport keeps its own.
        var presetsFirst = controls.FirstOrDefault() is FooterLayout.Presets or FooterLayout.Headphones;
        columns.Add(new ColumnDefinition { Width = together && !presetsFirst ? GridLength.Auto : star });
        columns.Add(new ColumnDefinition { Width = together && !presetsFirst ? star : GridLength.Auto });
        var row = 0;
        if (metersFirst) { Put(MeterPanel, row++, 0, 2); }
        if (together)
        {
            Put(FooterPart(controls[0]), row, 0, 1);
            Put(FooterPart(controls[1]), row++, 1, 1);
            if (!presetsFirst) { Transport.HorizontalAlignment = HorizontalAlignment.Left; }
        }
        else
        {
            foreach (var id in controls) { Put(FooterPart(id), row++, 0, 2); }
        }
        if (!metersFirst) { Put(MeterPanel, row, 0, 2); }
    }

    /// <summary>Saves a new arrangement and shows it.</summary>
    private void SetFooter(IReadOnlyList<string> order, IReadOnlyList<string> hidden)
    {
        _preferences = _preferences with { FooterOrder = FooterLayout.Saved(order), FooterHidden = FooterLayout.SavedHidden(hidden) };
        SavePreferences();
        ApplyFooterLayout();
        _deviceWidth = -1;
        AdaptLayout();
        FillFooterCustomizer();
    }

    /// <summary>The arrangement panel, above the footer's right edge, so the footer stays in view as it changes.</summary>
    private void OpenFooterCustomizer()
    {
        if (_closed) { return; }
        ShowMixer();
        if (Footer.Visibility != Visibility.Visible) { ShowPage(MixerPage.Effects); }
        if (_footerCustomizer is null)
        {
            _footerRows = new StackPanel { Spacing = 2 };
            _footerReset = new Button { Content = "Reset to default", HorizontalAlignment = HorizontalAlignment.Left };
            _footerReset.Click += (_, _) => SetFooter(FooterLayout.Default, []);
            var done = new Button { Content = "Done", Style = (Style)Application.Current.Resources["AccentButtonStyle"], HorizontalAlignment = HorizontalAlignment.Right };
            var actions = new Grid();
            actions.Children.Add(_footerReset);
            actions.Children.Add(done);
            var body = new StackPanel { Spacing = 10, Width = 320 };
            body.Children.Add(TextStyles.Text("Customize footer", TextStyles.BodyStrong));
            body.Children.Add(TextStyles.Text("Drag to reorder, or use the arrows. Uncheck a part to hide it; hiding Headphones keeps a monitor button beside Play and Mute.", TextStyles.SecondaryCaption, wrap: true));
            body.Children.Add(_footerRows);
            body.Children.Add(actions);
            _footerCustomizer = new Flyout { Content = body, Placement = FlyoutPlacementMode.TopEdgeAlignedRight };
            AutomationProperties.SetName(body, "Customize footer");
            _footerCustomizer.Opening += (_, _) => EffectsEditor.SetOverlayOpen(true);
            _footerCustomizer.Closed += (_, _) => EffectsEditor.SetOverlayOpen(false);
            done.Click += (_, _) => _footerCustomizer.Hide();
        }
        FillFooterCustomizer();
        _footerCustomizer.ShowAt(Footer);
    }

    /// <summary>One row per part, in order: a drag handle, show or hide, and move up or down.</summary>
    private void FillFooterCustomizer(string? focusId = null, bool focusUp = false)
    {
        if (_footerRows is null || _footerReset is null) { return; }
        var order = FooterOrder;
        var hidden = FooterHidden;
        var tabs = _layoutMode?.Tabs == true;
        _footerRows.Children.Clear();
        Control? focus = null;
        for (var i = 0; i < order.Count; i++)
        {
            var id = order[i];
            var index = i;
            var label = FooterLayout.Label(id);
            var content = new StackPanel();
            content.Children.Add(TextStyles.Text(label, TextStyles.Body));
            if (FooterLayout.Where(id) is { } where)
            {
                var note = TextStyles.Text(FooterLayout.AppliesTo(id, tabs) ? where : $"{where} only", TextStyles.TertiaryCaption);
                content.Children.Add(note);
            }
            var show = new CheckBox
            {
                Content = content, IsChecked = !hidden.Contains(id), MinWidth = 0, VerticalAlignment = VerticalAlignment.Center,
                IsEnabled = !FooterLayout.IsLastShown(hidden, id),
            };
            AutomationProperties.SetName(show, $"Show {label}");
            show.Click += (_, _) => SetFooter(FooterOrder, FooterLayout.SetShown(FooterHidden, id, show.IsChecked == true));
            var up = MoveButton("", $"Move {label} up", index > 0, () => { SetFooterOrder(id, index - 1); FillFooterCustomizer(id, focusUp: true); });
            var down = MoveButton("", $"Move {label} down", index < order.Count - 1, () => { SetFooterOrder(id, index + 1); FillFooterCustomizer(id, focusUp: false); });
            var grip = new FontIcon { Glyph = "", FontSize = 14, Foreground = (Brush)Application.Current.Resources["TextFillColorTertiaryBrush"], VerticalAlignment = VerticalAlignment.Center };
            ToolTipService.SetToolTip(grip, "Drag to reorder");

            var grid = new Grid { ColumnSpacing = 8, Padding = new Thickness(6, 2, 2, 2) };
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            Grid.SetColumn(show, 1); Grid.SetColumn(up, 2); Grid.SetColumn(down, 3);
            grid.Children.Add(grip); grid.Children.Add(show); grid.Children.Add(up); grid.Children.Add(down);
            var row = new Border { Child = grid, CornerRadius = new CornerRadius(6), Background = Transparent, CanDrag = true, AllowDrop = true };
            WireDrag(row, id, index);
            _footerRows.Children.Add(row);
            if (id == focusId) { focus = (focusUp ? up : down).IsEnabled ? (focusUp ? up : down) : show; }
        }
        _footerReset.IsEnabled = !FooterLayout.IsDefault(_preferences.FooterOrder, _preferences.FooterHidden);
        focus?.Focus(FocusState.Keyboard);
    }

    private static readonly SolidColorBrush Transparent = new(Microsoft.UI.Colors.Transparent);

    private static Button MoveButton(string glyph, string name, bool enabled, Action move)
    {
        var button = new Button
        {
            Content = new FontIcon { Glyph = glyph, FontSize = 12 }, Width = 32, Height = 32, Padding = new Thickness(0),
            Style = (Style)Application.Current.Resources["QuietButtonStyle"], IsEnabled = enabled, VerticalAlignment = VerticalAlignment.Center,
        };
        AutomationProperties.SetName(button, name);
        ToolTipService.SetToolTip(button, name);
        button.Click += (_, _) => move();
        return button;
    }

    private void SetFooterOrder(string id, int index) => SetFooter(FooterLayout.Move(FooterOrder, id, index), FooterHidden);

    /// <summary>Drag a row onto another: it goes above that row, or below it from the row's lower half.</summary>
    private void WireDrag(Border row, string id, int index)
    {
        var target = (Brush)Application.Current.Resources["SubtleFillColorSecondaryBrush"];
        row.DragStarting += (_, e) =>
        {
            _draggingPart = id;
            e.Data.SetText(id);
            e.Data.RequestedOperation = Windows.ApplicationModel.DataTransfer.DataPackageOperation.Move;
        };
        row.DropCompleted += (_, _) => _draggingPart = null;
        bool Below(DragEventArgs e) => e.GetPosition(row).Y > row.ActualHeight / 2;
        row.DragOver += (_, e) =>
        {
            if (_draggingPart is null) { return; }
            e.AcceptedOperation = Windows.ApplicationModel.DataTransfer.DataPackageOperation.Move;
            e.DragUIOverride.IsCaptionVisible = false;
            e.DragUIOverride.IsGlyphVisible = false;
            row.Background = target;
        };
        row.DragLeave += (_, _) => row.Background = Transparent;
        row.Drop += (_, e) =>
        {
            row.Background = Transparent;
            if (_draggingPart is not { } dragged || dragged == id) { return; }
            var order = FooterOrder;
            var from = order.ToList().IndexOf(dragged);
            var to = index + (Below(e) ? 1 : 0);
            if (from < to) { to--; }
            _draggingPart = null;
            // After the drop finishes: the rows are rebuilt in the new order.
            DispatcherQueue.TryEnqueue(() => SetFooter(FooterLayout.Move(order, dragged, to), FooterHidden));
        };
    }
}

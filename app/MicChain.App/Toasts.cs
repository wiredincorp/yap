using Microsoft.UI.Dispatching;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Markup;

namespace MicChain.App;

/// <summary>
/// yap's in-app notifications: small cards stacked at the bottom right, above
/// the footer, newest at the bottom. Each has an icon for its severity, a
/// title, optional details and action, and a close button. Most leave by
/// themselves after about five seconds (<see cref="ToastPolicy.Lifetime"/>);
/// errors stay until closed. While the pointer or keyboard focus is on a
/// card it stays. At most three show; the oldest that would leave anyway
/// makes room. Screen readers hear each as it arrives.
/// </summary>
/// <remarks>
/// The host is only as large as its cards and has no background, so the
/// window under and around it keeps its clicks. Cards are built from XAML so
/// their brushes are theme resources that follow yap's own theme.
/// </remarks>
internal sealed class ToastHost : StackPanel
{
    private const double CardWidth = 360;
    private readonly List<Card> _cards = [];

    public ToastHost()
    {
        Spacing = 8;
        HorizontalAlignment = HorizontalAlignment.Right;
        VerticalAlignment = VerticalAlignment.Bottom;
        Margin = new Thickness(16);
        Width = CardWidth;
        AutomationProperties.SetName(this, "Notifications");
        AutomationProperties.SetAccessibilityView(this, AccessibilityView.Raw);
    }

    /// <summary>Keeps cards inside narrow windows: as wide as the window allows, at most 360 px.</summary>
    public void FitTo(double windowWidth)
    {
        var width = Math.Clamp(windowWidth - Margin.Left - Margin.Right, 160, CardWidth);
        if (Math.Abs(Width - width) >= 1) { Width = width; }
    }

    public int Count => _cards.Count;

    /// <summary>Shows a notification, or refreshes the one it repeats or replaces (same key, or same text).</summary>
    public void Show(Toast toast)
    {
        var existing = _cards.FirstOrDefault(c => !c.Leaving && (toast.Key is not null ? c.Toast.Key == toast.Key
            : c.Toast.Key is null && c.Toast.Title == toast.Title && c.Toast.Body == toast.Body));
        if (existing is not null)
        {
            existing.Update(toast);
            return;
        }
        while (true)
        {
            var shown = _cards.Where(c => !c.Leaving).ToList();
            var evict = ToastPolicy.Evict(shown.Select(c => c.Toast.Severity).ToList());
            if (evict < 0) { break; }
            Dismiss(shown[evict], animate: false);
        }
        var card = new Card(this, toast);
        _cards.Add(card);
        Children.Add(card.Root);
        Motion.WhenLoaded(card.Root, () =>
        {
            Motion.Enter(card.Root, dx: 24, dy: 0, duration: Motion.Medium);
            card.Announce();
        });
        card.StartTimer();
    }

    /// <summary>Closes the notifications <paramref name="match"/> picks.</summary>
    public void DismissWhere(Func<Toast, bool> match)
    {
        foreach (var card in _cards.Where(c => !c.Leaving && match(c.Toast)).ToList()) { Dismiss(card, animate: true); }
    }

    private void Dismiss(Card card, bool animate)
    {
        if (card.Leaving) { return; }
        card.Leaving = true;
        card.StopTimer();
        // Keyboard focus on a closing card would be lost: move it to the next card.
        // Pointer/programmatic clicks do not move focus, so remaining cards still auto-dismiss.
        var hadKeyboardFocus = card.HasKeyboardFocus;
        void Remove()
        {
            Children.Remove(card.Root);
            _cards.Remove(card);
            if (hadKeyboardFocus) { _cards.LastOrDefault(c => !c.Leaving)?.FocusClose(); }
        }
        if (animate) { Motion.Exit(card.Root, Remove, dx: 24, duration: Motion.Fast); }
        else { Remove(); }
    }

    /// <summary>One card and its timer.</summary>
    private sealed class Card
    {
        private readonly ToastHost _host;
        private readonly Border _icon;
        private readonly TextBlock _title, _body;
        private readonly Button _action, _close;
        private readonly Border _border;
        private DispatcherQueueTimer? _timer;
        private bool _hovered, _focused;

        public Card(ToastHost host, Toast toast)
        {
            _host = host;
            Root = (Grid)XamlReader.Load(Template);
            _border = (Border)Root.FindName("Card");
            _icon = (Border)Root.FindName("Icon");
            _title = (TextBlock)Root.FindName("Title");
            _body = (TextBlock)Root.FindName("Body");
            _action = (Button)Root.FindName("Action");
            _close = (Button)Root.FindName("Close");
            Toast = toast;
            Fill();
            _close.Click += (_, _) => _host.Dismiss(this, animate: true);
            _action.Click += (_, _) =>
            {
                var action = Toast.Action;
                _host.Dismiss(this, animate: true);
                action?.Invoke();
            };
            Root.PointerEntered += (_, _) => { _hovered = true; StopTimer(); };
            Root.PointerExited += (_, _) => { _hovered = false; StartTimer(); };
            Root.PointerCanceled += (_, _) => { _hovered = false; StartTimer(); };
            Root.GotFocus += (_, _) => { _focused = true; StopTimer(); };
            Root.LostFocus += (_, _) =>
            {
                _focused = HasFocus;
                if (!_focused) { StartTimer(); }
            };
        }

        public Grid Root { get; }
        public Toast Toast { get; private set; }
        public bool Leaving { get; set; }

        public bool HasFocus => Root.XamlRoot is { } root && Microsoft.UI.Xaml.Input.FocusManager.GetFocusedElement(root) is DependencyObject focused && IsWithin(focused, Root);

        public bool HasKeyboardFocus => Root.XamlRoot is { } root
            && Microsoft.UI.Xaml.Input.FocusManager.GetFocusedElement(root) is Control { FocusState: FocusState.Keyboard } focused
            && IsWithin(focused, Root);

        /// <summary>The same notification again, or its replacement: new text, and its time starts over.</summary>
        public void Update(Toast toast)
        {
            var changed = toast.Title != Toast.Title || toast.Body != Toast.Body || toast.Severity != Toast.Severity;
            Toast = toast;
            Fill();
            if (changed) { Announce(); }
            StartTimer();
        }

        private void Fill()
        {
            var (glyph, brush) = Toast.Severity switch
            {
                ToastSeverity.Success => ("\uE930", "SystemFillColorSuccessBrush"),
                ToastSeverity.Warning => ("\uE7BA", "SystemFillColorCautionBrush"),
                ToastSeverity.Error => ("\uEA39", "SystemFillColorCriticalBrush"),
                _ => ("\uE946", "AccentTextFillColorPrimaryBrush"),
            };
            // Built from XAML, so the brush is a theme resource that follows yap's theme rather than Windows'.
            _icon.Child = (FontIcon)XamlReader.Load($$"""<FontIcon xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" Glyph="&#x{{(int)glyph[0]:X4}};" FontSize="16" Foreground="{ThemeResource {{brush}}}"/>""");
            _title.Text = Toast.Title;
            _body.Text = Toast.Body ?? string.Empty;
            _body.Visibility = string.IsNullOrEmpty(Toast.Body) ? Visibility.Collapsed : Visibility.Visible;
            // One line of text reads as a message, not a heading.
            _title.FontWeight = _body.Visibility == Visibility.Visible ? Microsoft.UI.Text.FontWeights.SemiBold : Microsoft.UI.Text.FontWeights.Normal;
            _action.Content = Toast.ActionLabel;
            _action.Visibility = Toast.ActionLabel is not null && Toast.Action is not null ? Visibility.Visible : Visibility.Collapsed;
            var text = ToastPolicy.Announcement(Toast);
            AutomationProperties.SetName(_border, text);
            AutomationProperties.SetLiveSetting(_border, Toast.Severity == ToastSeverity.Error ? AutomationLiveSetting.Assertive : AutomationLiveSetting.Polite);
            AutomationProperties.SetName(_close, $"Close: {Toast.Title}");
        }

        /// <summary>Tells screen readers about the card without moving focus to it.</summary>
        public void Announce()
        {
            var peer = FrameworkElementAutomationPeer.FromElement(_border) ?? FrameworkElementAutomationPeer.CreatePeerForElement(_border);
            peer?.RaiseNotificationEvent(AutomationNotificationKind.Other,
                Toast.Severity == ToastSeverity.Error ? AutomationNotificationProcessing.ImportantAll : AutomationNotificationProcessing.MostRecent,
                ToastPolicy.Announcement(Toast), "yap.notification");
        }

        public void StartTimer()
        {
            StopTimer();
            if (Leaving || _hovered || _focused || ToastPolicy.Lifetime(Toast.Severity, Toast.Title, Toast.Body) is not { } lifetime) { return; }
            _timer = _host.DispatcherQueue.CreateTimer();
            _timer.Interval = lifetime;
            _timer.IsRepeating = false;
            _timer.Tick += (_, _) => _host.Dismiss(this, animate: true);
            _timer.Start();
        }

        public void StopTimer()
        {
            _timer?.Stop();
            _timer = null;
        }

        public void FocusClose() => _close.Focus(FocusState.Keyboard);

        private static bool IsWithin(DependencyObject element, DependencyObject ancestor)
        {
            for (var current = element; current is not null; current = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetParent(current))
            {
                if (current == ancestor) { return true; }
            }
            return false;
        }

        private const string Template = """
            <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                  xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
              <Border x:Name="Card" CornerRadius="10" Padding="12,10,6,12" BorderThickness="1"
                      BorderBrush="{ThemeResource GlassStrokeBrush}" Background="{ThemeResource SolidBackgroundFillColorTertiaryBrush}"
                      AutomationProperties.AutomationId="Notification">
                <Grid ColumnSpacing="10">
                  <Grid.ColumnDefinitions><ColumnDefinition Width="Auto"/><ColumnDefinition Width="*"/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
                  <Border x:Name="Icon" Margin="0,2,0,0" VerticalAlignment="Top" AutomationProperties.AccessibilityView="Raw"/>
                  <StackPanel Grid.Column="1" Spacing="2" VerticalAlignment="Center">
                    <TextBlock x:Name="Title" Style="{StaticResource BodyTextBlockStyle}" TextWrapping="Wrap" MaxLines="3" TextTrimming="CharacterEllipsis"/>
                    <TextBlock x:Name="Body" Style="{StaticResource SecondaryCaptionTextStyle}" TextWrapping="Wrap" MaxLines="4" TextTrimming="CharacterEllipsis"/>
                    <Button x:Name="Action" Margin="0,8,0,0" Padding="12,3,12,4" HorizontalAlignment="Left" Visibility="Collapsed"/>
                  </StackPanel>
                  <Button x:Name="Close" Grid.Column="2" Style="{StaticResource QuietButtonStyle}" Width="28" Height="28" VerticalAlignment="Top" ToolTipService.ToolTip="Close">
                    <FontIcon Glyph="&#xE711;" FontSize="10"/>
                  </Button>
                </Grid>
              </Border>
            </Grid>
            """;
    }
}

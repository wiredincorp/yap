using System.Numerics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Hosting;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;

namespace MicChain.App;

/// <summary>
/// The setup guide's frame: a card over the whole window, blurred and dimmed, with a step counter,
/// a title, one line of explanation, the step's own controls, and Skip, Back
/// and Next. It knows nothing about audio; <c>MainWindow.Onboarding.cs</c>
/// supplies the steps and reacts as they come and go. See docs/ONBOARDING.md.
/// </summary>
public sealed class OnboardingView : Grid
{
    /// <summary>One step: what it is called, one line about it, its controls and its forward button.</summary>
    public sealed record Step(string Title, string Description, FrameworkElement Content, string NextLabel);

    private readonly Border _scrim = new() { Background = new SolidColorBrush(Windows.UI.Color.FromArgb(0x7A, 0, 0, 0)) };
    private readonly Border _card;
    private readonly TextBlock _progress = TextStyles.Text("", TextStyles.SecondaryCaption);
    private readonly StackPanel _dots = new() { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
    private readonly TextBlock _title = TextStyles.Text("", TextStyles.Subtitle, wrap: true);
    private readonly TextBlock _description = TextStyles.Text("", TextStyles.SecondaryBody, wrap: true);
    private readonly ScrollViewer _scroll = new()
    {
        VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
        HorizontalScrollMode = ScrollMode.Disabled,
        HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
        IsTabStop = false,
    };
    private readonly ContentControl _content = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        IsTabStop = false,
    };
    /// <summary>A notice that applies to every step, such as the audio engine being away.</summary>
    private readonly ContentControl _notice = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        IsTabStop = false,
    };
    private readonly Button _skip = new() { Content = "Skip setup", Style = TextStyles.Get("QuietButtonStyle") };
    private readonly Button _back = new() { Content = "Back" };
    private readonly Button _next = new() { Style = TextStyles.Get("AccentButtonStyle") };
    private IReadOnlyList<Step> _steps = [];
    private FrameworkElement? _restoreFocus;

    public OnboardingView()
    {
        Visibility = Visibility.Collapsed;
        // A stray click outside the card must not throw away the guide; Skip and Esc do that.
        Children.Add(_scrim);

        AutomationProperties.SetHeadingLevel(_title, AutomationHeadingLevel.Level1);
        AutomationProperties.SetAutomationId(_title, "SetupGuideTitle");
        AutomationProperties.SetAutomationId(_progress, "SetupGuideProgress");
        AutomationProperties.SetLiveSetting(_progress, AutomationLiveSetting.Polite);
        AutomationProperties.SetAccessibilityView(_dots, AccessibilityView.Raw);
        AutomationProperties.SetAutomationId(_skip, "SetupGuideSkip");
        AutomationProperties.SetName(_skip, "Skip setup");
        ToolTipService.SetToolTip(_skip, "Close the guide (Esc). Reopen it from the yap menu.");
        AutomationProperties.SetAutomationId(_back, "SetupGuideBack");
        AutomationProperties.SetAutomationId(_next, "SetupGuideNext");
        _skip.Click += (_, _) => Close();
        _back.Click += (_, _) => Go(Index - 1);
        _next.Click += (_, _) => { if (Index >= _steps.Count - 1) { Close(); } else { Go(Index + 1); } };

        var counter = new Grid { ColumnSpacing = 12 };
        counter.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        counter.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        counter.Children.Add(_progress);
        counter.Children.Add(_dots); SetColumn(_dots, 1);

        var header = new StackPanel { Spacing = 6 };
        header.Children.Add(counter);
        header.Children.Add(_title);
        header.Children.Add(_description);

        _scroll.Content = _content;
        _content.Margin = new(0, 16, 0, 4);

        var actions = new Grid { ColumnSpacing = 8, Margin = new(0, 16, 0, 0) };
        actions.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        _skip.HorizontalAlignment = HorizontalAlignment.Left;
        actions.Children.Add(_skip);
        actions.Children.Add(_back); SetColumn(_back, 1);
        actions.Children.Add(_next); SetColumn(_next, 2);

        var body = new Grid();
        body.RowDefinitions.Add(new() { Height = GridLength.Auto });
        body.RowDefinitions.Add(new() { Height = GridLength.Auto });
        body.RowDefinitions.Add(new() { Height = new(1, GridUnitType.Star) });
        body.RowDefinitions.Add(new() { Height = GridLength.Auto });
        body.Children.Add(header);
        _notice.Margin = new(0, 12, 0, 0);
        _notice.Visibility = Visibility.Collapsed;
        body.Children.Add(_notice); SetRow(_notice, 1);
        body.Children.Add(_scroll); SetRow(_scroll, 2);
        body.Children.Add(actions); SetRow(actions, 3);

        _card = new Border
        {
            Child = body, Padding = new(20), CornerRadius = new(14), BorderThickness = new(1),
            BorderBrush = (Brush)Application.Current.Resources["GlassStrokeBrush"],
            MaxWidth = 560, MaxHeight = 680, Margin = new(16),
            HorizontalAlignment = HorizontalAlignment.Stretch, VerticalAlignment = VerticalAlignment.Center,
            // Tab and Shift+Tab stay in the guide while it is open.
            TabFocusNavigation = KeyboardNavigationMode.Cycle,
        };
        AutomationProperties.SetName(_card, "Setup guide");
        AutomationProperties.SetAutomationId(_card, "SetupGuide");
        _card.KeyDown += OnCardKey;
        _card.ActualThemeChanged += (_, _) => ShowDots();
        Children.Add(_card);
        // Window shortcuts (Ctrl+K, Ctrl+1–4, Ctrl+,) would change what is behind the guide.
        ProcessKeyboardAccelerators += (_, e) =>
        {
            if (IsOpen && (e.Modifiers & Windows.System.VirtualKeyModifiers.Control) != 0) { e.Handled = true; }
        };
    }

    public bool IsOpen => Visibility == Visibility.Visible;
    public int Index { get; private set; }

    /// <summary>The dialog card's fill, kept the same as yap's other dialogs.</summary>
    public Brush? CardBackground { get => _card.Background; set => _card.Background = value; }
    /// <summary>The blur and dimming behind the card, the same as behind yap's other dialogs (<c>WindowAppearance.ScrimBrush</c>).</summary>
    public Brush? ScrimBackground { get => _scrim.Background; set => _scrim.Background = value; }

    /// <summary>Shown above every step's controls; null for none.</summary>
    public UIElement? Notice
    {
        get => _notice.Content as UIElement;
        set
        {
            if (ReferenceEquals(_notice.Content, value)) { return; }
            _notice.Content = value;
            _notice.Visibility = value is null ? Visibility.Collapsed : Visibility.Visible;
        }
    }

    /// <summary>The step at <c>From</c> is about to give way to the one at <c>To</c>; -1 for none (opening or closing).</summary>
    public event EventHandler<(int From, int To)>? StepChanging;
    /// <summary>The guide was skipped or finished.</summary>
    public event EventHandler? Closed;

    public void Open(IReadOnlyList<Step> steps, int start = 0)
    {
        if (IsOpen || steps.Count == 0) { return; }
        _steps = steps;
        _restoreFocus = XamlRoot is { } root ? FocusManager.GetFocusedElement(root) as FrameworkElement : null;
        _dots.Children.Clear();
        foreach (var _ in steps) { _dots.Children.Add(new Rectangle { Height = 6, RadiusX = 3, RadiusY = 3 }); }
        Visibility = Visibility.Visible;
        Index = -1;
        Go(Math.Clamp(start, 0, steps.Count - 1), entering: true);
        Enter(_scrim, 0, MotionMs);
        Enter(_card, 16, MotionMs);
    }

    /// <summary>Skips or finishes: the step in view leaves first, then <see cref="Closed"/>.</summary>
    public void Close()
    {
        if (!IsOpen) { return; }
        StepChanging?.Invoke(this, (Index, -1));
        Visibility = Visibility.Collapsed;
        _content.Content = null;
        _steps = [];
        Closed?.Invoke(this, EventArgs.Empty);
        _restoreFocus?.Focus(FocusState.Programmatic);
        _restoreFocus = null;
    }

    /// <summary>Moves focus to the forward button, for a control that hides itself while focused.</summary>
    public void FocusNext(FocusState how) { if (IsOpen) { _next.Focus(how); } }

    public void Go(int index) => Go(index, entering: false);

    private void Go(int index, bool entering)
    {
        if (!IsOpen || index < 0 || index >= _steps.Count || index == Index) { return; }
        var forward = index > Index;
        StepChanging?.Invoke(this, (Index, index));
        Index = index;
        var step = _steps[index];
        _title.Text = step.Title;
        _description.Text = step.Description;
        _description.Visibility = step.Description.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
        _progress.Text = $"Step {index + 1} of {_steps.Count}";
        _content.Content = step.Content;
        _scroll.ChangeView(null, 0, null, disableAnimation: true);
        _back.Visibility = index > 0 ? Visibility.Visible : Visibility.Collapsed;
        _next.Content = step.NextLabel;
        AutomationProperties.SetName(_next, step.NextLabel);
        // The last step has nothing to skip.
        _skip.Visibility = index < _steps.Count - 1 ? Visibility.Visible : Visibility.Collapsed;
        ShowDots();
        if (!entering) { Enter(_content, forward ? 12 : -12, MotionMs, horizontal: true); }
        AutomationProperties.SetName(_progress, $"Step {index + 1} of {_steps.Count}: {step.Title}");
        if (FrameworkElementAutomationPeer.FromElement(_progress) is { } peer) { peer.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged); }
        DispatcherQueue.TryEnqueue(Microsoft.UI.Dispatching.DispatcherQueuePriority.Low, () =>
        {
            if (IsOpen && index == Index)
            {
                if (index == OnboardingFlow.Microphone || index == OnboardingFlow.OtherApps)
                {
                    if (FocusManager.FindFirstFocusableElement(_content) is Control first && first.Focus(FocusState.Programmatic)) { return; }
                }
                _next.Focus(FocusState.Programmatic);
            }
        });
    }

    public void UpdateStep(string title, string forward, bool primary)
    {
        if (_title.Text != title) { _title.Text = title; }
        if (_next.Content as string != forward)
        {
            _next.Content = forward;
            AutomationProperties.SetName(_next, forward);
        }
        var style = primary ? TextStyles.Get("AccentButtonStyle") : TextStyles.Get("QuietButtonStyle");
        if (_next.Style != style) { _next.Style = style; }
    }

    private void ShowDots()
    {
        // Brushes looked up in code follow the app's theme, not the window's: pick from
        // the card's own theme (and the system's colours in high contrast).
        Windows.UI.Color ink;
        bool contrast;
        try { contrast = new Windows.UI.ViewManagement.AccessibilitySettings().HighContrast; }
        catch (System.Runtime.InteropServices.COMException) { contrast = false; }
        if (contrast) { ink = new Windows.UI.ViewManagement.UISettings().GetColorValue(Windows.UI.ViewManagement.UIColorType.Foreground); }
        else { ink = _card.ActualTheme == ElementTheme.Light ? Windows.UI.Color.FromArgb(255, 0, 0, 0) : Windows.UI.Color.FromArgb(255, 255, 255, 255); }
        var current = new SolidColorBrush(Windows.UI.Color.FromArgb(contrast ? (byte)255 : (byte)0xE4, ink.R, ink.G, ink.B));
        var other = new SolidColorBrush(Windows.UI.Color.FromArgb(contrast ? (byte)0x99 : (byte)0x5C, ink.R, ink.G, ink.B));
        for (var i = 0; i < _dots.Children.Count; i++)
        {
            var dot = (Rectangle)_dots.Children[i];
            dot.Width = i == Index ? 16 : 6;
            dot.Fill = i == Index ? current : other;
        }
    }

    private void OnCardKey(object sender, KeyRoutedEventArgs e)
    {
        if (e.Handled) { return; }
        switch (e.Key)
        {
            case Windows.System.VirtualKey.Escape:
                Close(); e.Handled = true; break;
            // Buttons, lists and switches use Enter themselves; elsewhere it moves on.
            case Windows.System.VirtualKey.Enter when e.OriginalSource is not (ButtonBase or ComboBox or ToggleSwitch or TextBox or HyperlinkButton):
                _next.Focus(FocusState.Keyboard);
                if (Index >= _steps.Count - 1) { Close(); } else { Go(Index + 1); }
                e.Handled = true; break;
        }
    }

    // ---- Motion ------------------------------------------------------------

    /// <summary>Fluent's timing for a medium move: quick enough not to wait for.</summary>
    private const int MotionMs = 200;

    /// <summary>Windows' "Animation effects" setting; off means every move lands at once.</summary>
    private static bool AnimationsOn => Motion.Enabled;

    /// <summary>Fades an element in while it moves the last few pixels into place, on the decelerate curve.</summary>
    private static void Enter(UIElement element, float distance, int milliseconds, bool horizontal = false)
    {
        if (!AnimationsOn) { return; }
        var visual = ElementCompositionPreview.GetElementVisual(element);
        var compositor = visual.Compositor;
        var decelerate = compositor.CreateCubicBezierEasingFunction(new Vector2(0.1f, 0.9f), new Vector2(0.2f, 1f));
        var duration = TimeSpan.FromMilliseconds(milliseconds);
        var fade = compositor.CreateScalarKeyFrameAnimation();
        fade.InsertKeyFrame(0, 0);
        fade.InsertKeyFrame(1, 1, decelerate);
        fade.Duration = duration;
        visual.StartAnimation("Opacity", fade);
        if (distance == 0) { return; }
        ElementCompositionPreview.SetIsTranslationEnabled(element, true);
        var slide = compositor.CreateVector3KeyFrameAnimation();
        slide.InsertKeyFrame(0, horizontal ? new Vector3(distance, 0, 0) : new Vector3(0, distance, 0));
        slide.InsertKeyFrame(1, Vector3.Zero, decelerate);
        slide.Duration = duration;
        visual.StartAnimation("Translation", slide);
    }
}

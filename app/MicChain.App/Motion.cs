using System.Numerics;
using System.Runtime.CompilerServices;
using Microsoft.UI.Composition;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Windows.UI.ViewManagement;

namespace MicChain.App;

/// <summary>
/// yap's motion: Fluent timings and easing curves, and the few moves made with
/// them. Every animation goes through here so that Windows' "Animation effects"
/// setting turns all of it off at once: with it off, each move lands on its end
/// state straight away.
/// </summary>
/// <remarks>
/// Moves run on the composition thread through the element's own Opacity,
/// Translation and Scale, never through layout, so nothing reflows or clips
/// while it plays. An element's XAML values stay at rest (opacity 1, no
/// translation); an entrance starts from its hidden values each time, so an
/// earlier exit never leaves anything faded. Pending exit callbacks are tracked
/// per element and cancelled whenever a newer motion starts on that element.
/// </remarks>
internal static class Motion
{
    /// <summary>Small moves: a control fading in or out, an exit.</summary>
    public static readonly TimeSpan Fast = TimeSpan.FromMilliseconds(150);
    /// <summary>Tab switches: snappy enough to feel direct, smooth enough to cancel mid-flight.</summary>
    public static readonly TimeSpan Tab = TimeSpan.FromMilliseconds(180);
    /// <summary>Outgoing tab fade: clears quickly so the incoming view leads.</summary>
    public static readonly TimeSpan TabExit = TimeSpan.FromMilliseconds(110);
    /// <summary>Larger moves: a panel, dialog or page coming in.</summary>
    public static readonly TimeSpan Medium = TimeSpan.FromMilliseconds(250);
    /// <summary>Between rows of a staggered list entrance.</summary>
    public static readonly TimeSpan StaggerStep = TimeSpan.FromMilliseconds(20);
    /// <summary>Rows after this many come in together with the last staggered one.</summary>
    public const int StaggerLimit = 10;
    /// <summary>How far things travel as they come in: short, so it reads as settling into place.</summary>
    public const float Rise = 8;
    /// <summary>Horizontal glide for directional tab switches; stays inside the 16 px window gutter.</summary>
    public const float TabSlide = 14;

    // Fluent's curves: decelerate for things arriving, accelerate for things
    // leaving, standard for something changing in place.
    private static readonly (Vector2 A, Vector2 B) DecelerateCurve = (new(0.1f, 0.9f), new(0.2f, 1f));
    private static readonly (Vector2 A, Vector2 B) AccelerateCurve = (new(0.7f, 0f), new(1f, 0.5f));
    private static readonly (Vector2 A, Vector2 B) StandardCurve = (new(0.8f, 0f), new(0.2f, 1f));

    private static UISettings? _settings;
    private static Compositor? _compositor;
    private static CompositionEasingFunction? _decelerate, _accelerate, _standard;
    private static readonly ConditionalWeakTable<UIElement, PendingExit> PendingExits = new();

    private sealed class PendingExit(Microsoft.UI.Dispatching.DispatcherQueueTimer timer)
    {
        public Microsoft.UI.Dispatching.DispatcherQueueTimer Timer { get; } = timer;
        public bool Cancelled { get; set; }
    }

    /// <summary>Windows' "Animation effects" setting, read each time so a change applies at once.</summary>
    public static bool Enabled
    {
        get
        {
            if (UiTestSession.AnimationsOff) { return false; }
            try { return (_settings ??= new UISettings()).AnimationsEnabled; }
            catch (System.Runtime.InteropServices.COMException) { return true; }
        }
    }

    private static Compositor Compositor => _compositor ??= CompositionTarget.GetCompositorForCurrentThread();
    private static CompositionEasingFunction Decelerate => _decelerate ??= Compositor.CreateCubicBezierEasingFunction(DecelerateCurve.A, DecelerateCurve.B);
    private static CompositionEasingFunction Accelerate => _accelerate ??= Compositor.CreateCubicBezierEasingFunction(AccelerateCurve.A, AccelerateCurve.B);
    private static CompositionEasingFunction Standard => _standard ??= Compositor.CreateCubicBezierEasingFunction(StandardCurve.A, StandardCurve.B);

    /// <summary>
    /// Cancels any pending exit callback for <paramref name="element"/>.
    /// Returns true when an exit was in flight and interrupted.
    /// </summary>
    public static bool Cancel(UIElement element)
    {
        if (!PendingExits.TryGetValue(element, out var pending)) { return false; }
        PendingExits.Remove(element);
        pending.Cancelled = true;
        pending.Timer.Stop();
        return true;
    }

    /// <summary>
    /// Brings an element in: it fades up from transparent while moving the
    /// given offset back to where it sits, and optionally grows from a scale
    /// a little under 1 (set <see cref="UIElement.CenterPoint"/> to choose
    /// where it grows from). Keep offsets inside the space around the element,
    /// so nothing pokes past a clipping parent or the window's edge.
    /// </summary>
    public static void Enter(UIElement element, float dx = 0, float dy = Rise, TimeSpan? duration = null, TimeSpan delay = default, float fromScale = 1)
    {
        var interrupted = Cancel(element);
        if (!Enabled) { Settle(element); return; }
        var time = duration ?? Medium;
        if (interrupted && delay == TimeSpan.Zero)
        {
            // Smoothly redirect from the live visual instead of flashing back to 0.
            element.StartAnimation(Scalar("Opacity", null, 1, time, default, Decelerate));
            element.StartAnimation(Vector("Translation", null, Vector3.Zero, time, default, Decelerate));
            element.StartAnimation(Vector("Scale", null, Vector3.One, time, default, Decelerate));
            return;
        }
        element.StartAnimation(Scalar("Opacity", 0, 1, time, delay, Decelerate));
        element.StartAnimation(Vector("Translation", new(dx, dy, 0), Vector3.Zero, time, delay, Decelerate));
        element.StartAnimation(Vector("Scale", new(fromScale, fromScale, 1), Vector3.One, time, delay, Decelerate));
    }

    /// <summary>
    /// Takes an element out: it fades while moving by the given offset, then
    /// <paramref name="completed"/> runs (usually to collapse it). With
    /// animations off, <paramref name="completed"/> runs at once.
    /// </summary>
    public static void Exit(UIElement element, Action? completed, float dx = 0, float dy = 0, TimeSpan? duration = null, float toScale = 1)
    {
        Cancel(element);
        if (!Enabled) { Settle(element); completed?.Invoke(); return; }
        var time = duration ?? Fast;
        element.StartAnimation(Scalar("Opacity", null, 0, time, default, Accelerate));
        if (dx != 0 || dy != 0) { element.StartAnimation(Vector("Translation", null, new(dx, dy, 0), time, default, Accelerate)); }
        if (toScale != 1) { element.StartAnimation(Vector("Scale", null, new(toScale, toScale, 1), time, default, Accelerate)); }
        After(element, time, completed);
    }

    /// <summary>
    /// Fades an element to <paramref name="opacity"/> from its current XAML
    /// opacity (where the previous fade was headed). Also sets its XAML
    /// opacity, so the value reads back correctly. A zero duration sets it at once.
    /// </summary>
    public static void FadeTo(UIElement element, double opacity, TimeSpan? duration = null, TimeSpan delay = default)
    {
        Cancel(element);
        var current = element.Opacity;
        if (current == opacity) { return; }
        element.Opacity = opacity;
        if (!Enabled || duration == TimeSpan.Zero)
        {
            // An earlier fade may have left the visual partway; pin it to the new value.
            element.StartAnimation(Scalar("Opacity", (float)opacity, (float)opacity, TimeSpan.FromMilliseconds(1), default, Standard));
            return;
        }
        // Start from the old value explicitly: with no first key frame the
        // animation starts from the opacity just set, and snaps there at once.
        element.StartAnimation(Scalar("Opacity", (float)current, (float)opacity, duration ?? Fast, delay, opacity > current ? Decelerate : Standard));
    }

    /// <summary>
    /// Slides an element that layout has already moved from where it was
    /// (<paramref name="dy"/> above or below) to where it now is, as a row does
    /// when its list is reordered.
    /// </summary>
    public static void SlideFrom(UIElement element, float dy, TimeSpan? duration = null)
    {
        Cancel(element);
        if (!Enabled || Math.Abs(dy) < 0.5f) { Settle(element); return; }
        element.StartAnimation(Vector("Translation", new(0, dy, 0), Vector3.Zero, duration ?? Medium, default, Standard));
    }

    /// <summary>
    /// A list coming in: each of the first few rows rises a step after the one
    /// above it; rows after <see cref="StaggerLimit"/> arrive with the last of them.
    /// </summary>
    public static void Stagger(IEnumerable<UIElement> rows)
    {
        var index = 0;
        foreach (var row in rows)
        {
            var delay = StaggerStep * Math.Min(index++, StaggerLimit);
            WhenLoaded(row, () => Enter(row, dy: Rise, duration: Medium, delay: delay));
        }
    }

    /// <summary>Lands an element on its rest state with no motion, ending anything running on it.</summary>
    public static void Settle(UIElement element)
    {
        Cancel(element);
        var instant = TimeSpan.FromMilliseconds(1);
        element.StartAnimation(Scalar("Opacity", (float)element.Opacity, (float)element.Opacity, instant, default, Standard));
        element.StartAnimation(Vector("Translation", element.Translation, element.Translation, instant, default, Standard));
        element.StartAnimation(Vector("Scale", element.Scale, element.Scale, instant, default, Standard));
    }

    /// <summary>Runs <paramref name="action"/> once the element is in the live tree: an animation needs a visual to run on.</summary>
    public static void WhenLoaded(UIElement element, Action action)
    {
        if (element is not FrameworkElement framework || framework.IsLoaded) { action(); return; }
        void OnLoaded(object sender, RoutedEventArgs e) { framework.Loaded -= OnLoaded; action(); }
        framework.Loaded += OnLoaded;
    }

    private static void After(UIElement element, TimeSpan delay, Action? action)
    {
        Cancel(element);
        if (action is null) { return; }
        var queue = Microsoft.UI.Dispatching.DispatcherQueue.GetForCurrentThread();
        if (queue is null) { action(); return; }
        var timer = queue.CreateTimer();
        timer.Interval = delay;
        timer.IsRepeating = false;
        var pending = new PendingExit(timer);
        PendingExits.AddOrUpdate(element, pending);
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            if (pending.Cancelled) { return; }
            if (PendingExits.TryGetValue(element, out var current) && ReferenceEquals(current, pending))
            {
                PendingExits.Remove(element);
            }
            action();
        };
        timer.Start();
    }

    private static ScalarKeyFrameAnimation Scalar(string target, float? from, float to, TimeSpan duration, TimeSpan delay, CompositionEasingFunction easing)
    {
        var animation = Compositor.CreateScalarKeyFrameAnimation();
        animation.Target = target;
        if (from is { } start) { animation.InsertKeyFrame(0, start); }
        animation.InsertKeyFrame(1, to, easing);
        Time(animation, duration, delay);
        return animation;
    }

    private static Vector3KeyFrameAnimation Vector(string target, Vector3? from, Vector3 to, TimeSpan duration, TimeSpan delay, CompositionEasingFunction easing)
    {
        var animation = Compositor.CreateVector3KeyFrameAnimation();
        animation.Target = target;
        if (from is { } start) { animation.InsertKeyFrame(0, start); }
        animation.InsertKeyFrame(1, to, easing);
        Time(animation, duration, delay);
        return animation;
    }

    private static void Time(KeyFrameAnimation animation, TimeSpan duration, TimeSpan delay)
    {
        animation.Duration = duration;
        if (delay > TimeSpan.Zero)
        {
            animation.DelayTime = delay;
            // Hidden through the delay, not shown and then snapped away.
            animation.DelayBehavior = AnimationDelayBehavior.SetInitialValueBeforeDelay;
        }
    }

    /// <summary>
    /// Coordinates directional, cancellable transitions between sibling tab views.
    /// At most one outgoing view fades out at a time; reversing back to it cancels
    /// its hide and glides it smoothly back from its live position.
    /// </summary>
    internal sealed class TabTransition
    {
        private UIElement? _leaving;
        private Action? _finishLeaving;

        public bool IsLeaving(UIElement element) => ReferenceEquals(_leaving, element);

        /// <summary>Completes any in-flight outgoing transition immediately.</summary>
        public void Finish()
        {
            if (_leaving is not { } leaving) { return; }
            var finish = _finishLeaving;
            _leaving = null;
            _finishLeaving = null;
            Settle(leaving);
            leaving.IsHitTestVisible = true;
            finish?.Invoke();
        }

        /// <summary>
        /// Moves from <paramref name="outgoing"/> to <paramref name="incoming"/>.
        /// Positive <paramref name="direction"/> slides in from the right; negative from the left.
        /// Pass <paramref name="hideOutgoing"/> when <paramref name="outgoing"/> can cross-fade out
        /// before collapsing; pass null when the caller hides it immediately.
        /// </summary>
        public void Switch(UIElement? outgoing, UIElement incoming, int direction, Action? hideOutgoing = null)
        {
            var returning = ReferenceEquals(_leaving, incoming);
            if (returning)
            {
                _leaving = null;
                _finishLeaving = null;
                Cancel(incoming);
                incoming.IsHitTestVisible = true;
            }
            else if (_leaving is not null && !ReferenceEquals(_leaving, outgoing))
            {
                Finish();
            }

            var sign = Math.Sign(direction);
            var dx = sign * TabSlide;
            var dy = sign == 0 ? Rise / 2 : 0f;

            if (!Enabled)
            {
                if (outgoing is not null && !ReferenceEquals(outgoing, incoming))
                {
                    Settle(outgoing);
                    outgoing.IsHitTestVisible = true;
                    hideOutgoing?.Invoke();
                }
                incoming.Visibility = Visibility.Visible;
                incoming.IsHitTestVisible = true;
                Settle(incoming);
                return;
            }

            if (outgoing is not null && !ReferenceEquals(outgoing, incoming) && hideOutgoing is not null)
            {
                _leaving = outgoing;
                _finishLeaving = hideOutgoing;
                outgoing.IsHitTestVisible = false;
                var outDx = -sign * (TabSlide * 0.5f);
                Exit(outgoing, () =>
                {
                    if (!ReferenceEquals(_leaving, outgoing)) { return; }
                    _leaving = null;
                    _finishLeaving = null;
                    Settle(outgoing);
                    outgoing.IsHitTestVisible = true;
                    hideOutgoing();
                }, dx: outDx, duration: TabExit);
            }

            incoming.Visibility = Visibility.Visible;
            incoming.IsHitTestVisible = true;
            if (returning)
            {
                incoming.StartAnimation(Scalar("Opacity", null, 1, Tab, default, Decelerate));
                incoming.StartAnimation(Vector("Translation", null, Vector3.Zero, Tab, default, Decelerate));
                incoming.StartAnimation(Vector("Scale", null, Vector3.One, Tab, default, Decelerate));
            }
            else
            {
                Enter(incoming, dx: dx, dy: dy, duration: Tab);
            }
        }
    }
}

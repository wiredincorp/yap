using System.Numerics;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;

namespace MicChain.App;

/// <summary>
/// Lays the soundboard's pads out in a grid or list that fills its width
/// (<see cref="PadGrid"/>), and lets a pad be picked up and dragged to a new
/// place: press and hold it, or press and move past a few pixels, then drop.
/// The other pads slide out of the way while it moves; <see cref="Moved"/>
/// reports the move once it is dropped and shown. A plain click still plays:
/// the pad's button only loses the press once a drag begins.
/// </summary>
/// <remarks>
/// Every move is a translation on the composition thread (Translation, with a
/// transition while animations are on), never a layout change, so nothing
/// reflows mid-drag. On drop the children are reordered and each pad starts
/// from where it was shown, sliding the rest of the way to its new slot.
/// </remarks>
internal sealed class PadPanel : Panel
{
    private const double MoveThreshold = 8;
    private const double ScrollEdge = 48;
    private static readonly TimeSpan HoldTime = TimeSpan.FromMilliseconds(380);
    private static readonly TimeSpan SlideTime = TimeSpan.FromMilliseconds(200);

    private SoundboardViewMode _mode = SoundboardViews.Default;
    private PadGrid _grid = PadGrid.For(SoundboardViews.Default, 0);

    private SoundPad? _pressed;
    private Pointer? _pointer;
    private Point _pressPoint;
    private DispatcherQueueTimer? _hold;

    private SoundPad? _dragged;
    private int _from;
    private int _to;
    private Point _grab;
    private Point _lastPoint;
    private ScrollViewer? _scroller;
    private DispatcherQueueTimer? _scroll;
    private double _scrollSpeed;
    private long _settle;

    /// <summary>A pad was dropped somewhere new: from and to are indexes in the order before the move.</summary>
    public event Action<SoundPad, int, int>? Moved;

    public SoundboardViewMode Mode
    {
        get => _mode;
        set
        {
            if (_mode == value) { return; }
            _mode = value;
            InvalidateMeasure();
        }
    }

    public int Columns => _grid.Columns;
    public bool IsDragging => _dragged is not null;
    public IEnumerable<SoundPad> Pads => Children.OfType<SoundPad>();

    public void Add(SoundPad pad)
    {
        pad.AddHandler(PointerPressedEvent, new PointerEventHandler(OnPressed), true);
        pad.AddHandler(PointerMovedEvent, new PointerEventHandler(OnMoved), true);
        pad.AddHandler(PointerReleasedEvent, new PointerEventHandler(OnReleased), true);
        pad.AddHandler(PointerCanceledEvent, new PointerEventHandler(OnCanceled), true);
        pad.PointerCaptureLost += OnCaptureLost;
        if (Motion.Enabled) { pad.TranslationTransition = Slide(); }
        Children.Add(pad);
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        var width = double.IsFinite(availableSize.Width) ? availableSize.Width : 800;
        _grid = PadGrid.For(_mode, width);
        foreach (var child in Children) { child.Measure(new Size(_grid.ItemWidth, _grid.ItemHeight)); }
        return new Size(width, _grid.Height(Children.Count));
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        _grid = PadGrid.For(_mode, finalSize.Width);
        for (var i = 0; i < Children.Count; i++)
        {
            var slot = _grid.Slot(i);
            Children[i].Arrange(new Rect(slot.X, slot.Y, slot.Width, slot.Height));
        }
        if (_dragged is not null) { ShowDrag(); }
        return finalSize;
    }

    /// <summary>Where the pad at <paramref name="index"/> sits, for keeping it in view.</summary>
    public Rect SlotRect(int index) => _grid.Slot(index) is var slot ? new Rect(slot.X, slot.Y, slot.Width, slot.Height) : default;

    /// <summary>
    /// Moves a pad to a new place by keyboard or menu, sliding it and the pads
    /// it passes, and reports it like a drop.
    /// </summary>
    public void Move(SoundPad pad, int to)
    {
        var from = Children.IndexOf(pad);
        if (from < 0 || _dragged is not null) { return; }
        to = Math.Clamp(to, 0, Children.Count - 1);
        if (to == from) { return; }
        Rearrange(pad, from, to);
        Moved?.Invoke(pad, from, to);
    }

    /// <summary>Drops a pad being dragged back where it was (Esc).</summary>
    public void CancelDrag() => EndDrag(commit: false);

    private void OnPressed(object sender, PointerRoutedEventArgs e)
    {
        if (_dragged is not null || sender is not SoundPad pad || Children.Count < 2) { return; }
        var point = e.GetCurrentPoint(this);
        if (e.Pointer.PointerDeviceType == PointerDeviceType.Mouse && !point.Properties.IsLeftButtonPressed) { return; }
        if (!pad.CanStartDrag(e.OriginalSource)) { return; }
        CancelPress();
        _pressed = pad;
        _pointer = e.Pointer;
        _pressPoint = point.Position;
        _lastPoint = e.GetCurrentPoint(null).Position;
        _hold ??= CreateTimer(HoldTime, () => { if (_pressed is not null && _dragged is null) { StartDrag(); } });
        _hold.Start();
    }

    private void OnMoved(object sender, PointerRoutedEventArgs e)
    {
        if (_pointer is null || e.Pointer.PointerId != _pointer.PointerId) { return; }
        if (_dragged is not null)
        {
            _lastPoint = e.GetCurrentPoint(null).Position;
            ShowDrag();
            UpdateAutoScroll();
            e.Handled = true;
            return;
        }
        if (_pressed is null) { return; }
        var point = e.GetCurrentPoint(this).Position;
        if (Math.Abs(point.X - _pressPoint.X) < MoveThreshold && Math.Abs(point.Y - _pressPoint.Y) < MoveThreshold) { return; }
        // A touch that moves before the hold is a scroll, not a pickup.
        if (e.Pointer.PointerDeviceType == PointerDeviceType.Touch) { CancelPress(); return; }
        _lastPoint = e.GetCurrentPoint(null).Position;
        StartDrag();
        e.Handled = true;
    }

    private void OnReleased(object sender, PointerRoutedEventArgs e)
    {
        if (_pointer is null || e.Pointer.PointerId != _pointer.PointerId) { return; }
        if (_dragged is not null)
        {
            _lastPoint = e.GetCurrentPoint(null).Position;
            ShowDrag();
            EndDrag(commit: true);
            e.Handled = true;
            return;
        }
        CancelPress();
    }

    private void OnCanceled(object sender, PointerRoutedEventArgs e)
    {
        if (_pointer is null || e.Pointer.PointerId != _pointer.PointerId) { return; }
        if (_dragged is not null) { EndDrag(commit: false); } else { CancelPress(); }
    }

    private void OnCaptureLost(object sender, PointerRoutedEventArgs e)
    {
        // Lost to something else (a window switch, a flyout): put the pad back.
        if (_dragged is not null && ReferenceEquals(sender, _dragged)) { EndDrag(commit: false); }
    }

    private void CancelPress()
    {
        _hold?.Stop();
        _pressed = null;
        if (_dragged is null) { _pointer = null; }
    }

    private void StartDrag()
    {
        _hold?.Stop();
        if (_pressed is not { } pad || _pointer is null) { return; }
        // Taking the pointer from the pad's button means its click never fires.
        pad.Main.ReleasePointerCapture(_pointer);
        if (!pad.CapturePointer(_pointer)) { CancelPress(); return; }
        _pressed = null;
        _dragged = pad;
        _from = _to = Children.IndexOf(pad);
        var slot = _grid.Slot(_from);
        _grab = new Point(_pressPoint.X - slot.X, _pressPoint.Y - slot.Y);
        _settle++;
        Canvas.SetZIndex(pad, 10);
        // The held pad follows the pointer exactly; the others glide.
        pad.TranslationTransition = null;
        pad.SetLifted(true);
        _scroller ??= FindScroller();
        ShowDrag();
    }

    private void ShowDrag()
    {
        if (_dragged is not { } pad) { return; }
        var point = PointInPanel(_lastPoint);
        var home = _grid.Slot(_from);
        var x = Math.Clamp(point.X - _grab.X, -home.Width / 3, Math.Max(0, ActualWidth - home.Width * 2 / 3));
        var y = Math.Clamp(point.Y - _grab.Y, -home.Height / 3, Math.Max(0, ActualHeight - home.Height * 2 / 3));
        pad.Translation = new Vector3((float)(x - home.X), (float)(y - home.Y), 0);
        _to = _grid.IndexAt(x + home.Width / 2, y + home.Height / 2, Children.Count);
        for (var i = 0; i < Children.Count; i++)
        {
            if (ReferenceEquals(Children[i], pad)) { continue; }
            var from = _grid.Slot(i);
            var shown = _grid.Slot(Reorder.Shown(i, _from, _to));
            Children[i].Translation = new Vector3((float)(shown.X - from.X), (float)(shown.Y - from.Y), 0);
        }
    }

    private void EndDrag(bool commit)
    {
        if (_dragged is not { } pad) { return; }
        _dragged = null;
        _pointer = null;
        StopAutoScroll();
        var from = _from;
        var to = commit ? _to : _from;
        pad.ReleasePointerCaptures();
        pad.SetLifted(false);
        Rearrange(pad, from, to);
        if (to != from) { Moved?.Invoke(pad, from, to); }
    }

    /// <summary>
    /// Moves <paramref name="pad"/> from one index to another and lets every
    /// pad slide from where it shows now to its slot in the new order.
    /// </summary>
    private void Rearrange(SoundPad pad, int from, int to)
    {
        var shownAt = new Dictionary<UIElement, Point>();
        for (var i = 0; i < Children.Count; i++)
        {
            var slot = _grid.Slot(i);
            var offset = Children[i].Translation;
            shownAt[Children[i]] = new Point(slot.X + offset.X, slot.Y + offset.Y);
        }
        foreach (var child in Children) { child.TranslationTransition = null; }
        if (to != from) { Children.Move((uint)from, (uint)to); }
        UpdateLayout();
        for (var i = 0; i < Children.Count; i++)
        {
            var slot = _grid.Slot(i);
            var was = shownAt[Children[i]];
            Children[i].Translation = new Vector3((float)(was.X - slot.X), (float)(was.Y - slot.Y), 0);
        }
        var settle = ++_settle;
        // Next tick: with the start positions on screen, slide everything home.
        DispatcherQueue.TryEnqueue(DispatcherQueuePriority.Low, () =>
        {
            foreach (var child in Children)
            {
                if (Motion.Enabled) { child.TranslationTransition = Slide(); }
                child.Translation = Vector3.Zero;
            }
            var timer = CreateTimer(SlideTime + TimeSpan.FromMilliseconds(40), () => { if (settle == _settle) { Canvas.SetZIndex(pad, 0); } });
            timer.Start();
        });
    }

    private void UpdateAutoScroll()
    {
        if (_scroller is not { } scroller) { return; }
        var y = scroller.TransformToVisual(null).Inverse.TransformPoint(_lastPoint).Y;
        var height = scroller.ActualHeight;
        _scrollSpeed = y < ScrollEdge ? -(ScrollEdge - y) / ScrollEdge * 18
            : y > height - ScrollEdge ? (y - (height - ScrollEdge)) / ScrollEdge * 18
            : 0;
        _scrollSpeed = Math.Clamp(_scrollSpeed, -24, 24);
        if (_scrollSpeed == 0) { StopAutoScroll(); return; }
        _scroll ??= CreateTimer(TimeSpan.FromMilliseconds(16), () =>
        {
            if (_dragged is null || _scroller is null || _scrollSpeed == 0) { StopAutoScroll(); return; }
            _scroller.ChangeView(null, Math.Clamp(_scroller.VerticalOffset + _scrollSpeed, 0, _scroller.ScrollableHeight), null, disableAnimation: true);
            ShowDrag();
        }, repeating: true);
        if (!_scroll.IsRunning) { _scroll.Start(); }
    }

    private void StopAutoScroll()
    {
        _scrollSpeed = 0;
        _scroll?.Stop();
    }

    private Point PointInPanel(Point window)
    {
        try { return TransformToVisual(null).Inverse.TransformPoint(window); }
        catch (ArgumentException) { return _pressPoint; }
    }

    private ScrollViewer? FindScroller()
    {
        for (var node = VisualTreeHelper.GetParent(this); node is not null; node = VisualTreeHelper.GetParent(node))
        {
            if (node is ScrollViewer scroller) { return scroller; }
        }
        return null;
    }

    private DispatcherQueueTimer CreateTimer(TimeSpan interval, Action tick, bool repeating = false)
    {
        var timer = DispatcherQueue.CreateTimer();
        timer.Interval = interval;
        timer.IsRepeating = repeating;
        timer.Tick += (_, _) => { if (!repeating) { timer.Stop(); } tick(); };
        return timer;
    }

    private static Vector3Transition Slide() => new() { Duration = SlideTime };
}

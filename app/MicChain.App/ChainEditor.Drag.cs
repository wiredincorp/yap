using System.Numerics;
using Microsoft.UI;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;
using Windows.System;
using Windows.UI;
using DispatcherQueueTimer = Microsoft.UI.Dispatching.DispatcherQueueTimer;

namespace MicChain.App;

public sealed partial class ChainEditor
{
    private const double AutoScrollEdge = 40;
    private const double AutoScrollMaxStep = 10;
    private static readonly TimeSpan DragSlideTime = TimeSpan.FromMilliseconds(160);

    private sealed class RowSlot
    {
        public required Model Model;
        public ListViewItem? Container;
        public double Left;
        public double Top;
        public double Width;
        public double Height;
        public double Span;
        public double Center => Top + Height / 2;
    }

    private sealed class RowDragState
    {
        public required Model Model;
        public required Grid Row;
        public required ListViewItem Container;
        public required Pointer Pointer;
        public required uint PointerId;
        public required PointerDeviceType DeviceType;
        public Point PressInHost;
        public Point LastInHost;
        public double GrabOffsetY;
        public double InitialScrollOffset;
        public int From;
        public int To;
        public bool Active;
        public bool Held;
        public bool RemoveArmed;
        public bool MovedVertically;
        public RowSlot[] Slots = [];
        public double[] Centers = [];
        public double[] Tops = [];
        public double[] Heights = [];
        public ScrollViewer? Scroller;
        public Border? Preview;
        public SolidColorBrush? PreviewBgBrush;
        public TextBlock? PreviewSummary;
        public string NormalSummary = string.Empty;
        public FrameworkElement? PreviewNormalRight;
        public Border? PreviewRemoveBadge;
        public Border? SlotHint;
        public SolidColorBrush? SlotBgBrush;
        public StackPanel? SlotRemoveContent;
        public double PreviewVisualX;
        public double PreviewVisualTop;
        public double AutoScrollVelocity;
    }

    private readonly Canvas _dragLayer = new()
    {
        IsHitTestVisible = false,
        Visibility = Visibility.Collapsed,
        Margin = new(-8, 0, -8, 0),
    };
    private Grid? _dragHost;
    private RowDragState? _rowDrag;
    private DispatcherQueueTimer? _dragHoldTimer;
    private DispatcherQueueTimer? _dragScrollTimer;
    private long _suppressTapUntilTick;

    private void SetUpRowDrag(Grid host)
    {
        _dragHost = host;
        // Clip the overlay to the list's bounds so sideways removal never collides
        // with the editor pane (or a docked native plugin HWND).
        _dragLayer.SizeChanged += (_, e) =>
            _dragLayer.Clip = new RectangleGeometry { Rect = new Rect(0, 0, e.NewSize.Width, e.NewSize.Height) };
        PreviewKeyDown += (_, e) =>
        {
            if (e.Key == VirtualKey.Escape && CancelRowDrag()) { e.Handled = true; }
        };
    }

    private void WireRowDrag(Grid row, Model model)
    {
        row.AddHandler(PointerPressedEvent, new PointerEventHandler((_, e) => OnRowPointerPressed(row, model, e)), true);
        row.AddHandler(PointerMovedEvent, new PointerEventHandler((_, e) => OnRowPointerMoved(e)), true);
        row.AddHandler(PointerReleasedEvent, new PointerEventHandler((_, e) => OnRowPointerReleased(e)), true);
        row.AddHandler(PointerCanceledEvent, new PointerEventHandler((_, e) => OnRowPointerCanceled(e)), true);
        row.PointerCaptureLost += (_, e) => OnRowPointerCaptureLost(e);
    }

    private bool IsRowTapSuppressed => _rowDrag?.Active == true || Environment.TickCount64 < _suppressTapUntilTick;

    /// <summary>Cancels an active row drag and puts every row cleanly back in place.</summary>
    public bool CancelRowDrag() => FinishRowDrag(commit: false);

    private void OnRowPointerPressed(Grid row, Model model, PointerRoutedEventArgs e)
    {
        if (_dragHost is null || _confirmingRemoval || !_effects.Contains(model)) { return; }
        if (_rowDrag is { Active: true })
        {
            if (e.GetCurrentPoint(_dragHost).Properties.IsRightButtonPressed) { CancelRowDrag(); e.Handled = true; }
            return;
        }
        if (FromRowControl(e.OriginalSource, row)) { return; }
        var point = e.GetCurrentPoint(_dragHost);
        if (e.Pointer.PointerDeviceType == PointerDeviceType.Mouse && !point.Properties.IsLeftButtonPressed) { return; }
        if (_list.ContainerFromItem(row) is not ListViewItem container) { return; }

        CancelPendingDrag();
        var state = new RowDragState
        {
            Model = model,
            Row = row,
            Container = container,
            Pointer = e.Pointer,
            PointerId = e.Pointer.PointerId,
            DeviceType = e.Pointer.PointerDeviceType,
            PressInHost = point.Position,
            LastInHost = point.Position,
        };
        _rowDrag = state;
        _dragHoldTimer ??= CreateDragTimer(TimeSpan.FromMilliseconds(ChainDragPolicy.HoldMs), OnDragHoldElapsed);
        _dragHoldTimer.Start();
    }

    private void OnDragHoldElapsed()
    {
        if (_rowDrag is not { Active: false } drag) { return; }
        BeginRowDrag(drag, held: true);
    }

    private void OnRowPointerMoved(PointerRoutedEventArgs e)
    {
        if (_dragHost is null || _rowDrag is not { } drag) { return; }
        if (e.Pointer.PointerId != drag.PointerId) { return; }
        var point = e.GetCurrentPoint(_dragHost);
        if (drag.Active)
        {
            if (drag.DeviceType == PointerDeviceType.Mouse && point.Properties.IsRightButtonPressed)
            {
                CancelRowDrag();
                e.Handled = true;
                return;
            }
            drag.LastInHost = point.Position;
            UpdateRowDrag(drag);
            UpdateDragAutoScroll(drag);
            e.Handled = true;
            return;
        }

        drag.LastInHost = point.Position;
        var dx = point.Position.X - drag.PressInHost.X;
        var dy = point.Position.Y - drag.PressInHost.Y;
        if (Math.Sqrt(dx * dx + dy * dy) < ChainDragPolicy.Slop) { return; }

        // Touch movement before the hold completes scrolls the list normally.
        if (drag.DeviceType == PointerDeviceType.Touch || _effects.Count < 2)
        {
            CancelPendingDrag();
            return;
        }

        BeginRowDrag(drag, held: false);
        if (_rowDrag == drag && drag.Active)
        {
            UpdateRowDrag(drag);
            UpdateDragAutoScroll(drag);
            e.Handled = true;
        }
    }

    private void OnRowPointerReleased(PointerRoutedEventArgs e)
    {
        if (_dragHost is null || _rowDrag is not { } drag || e.Pointer.PointerId != drag.PointerId) { return; }
        if (!drag.Active)
        {
            CancelPendingDrag();
            return;
        }
        drag.LastInHost = e.GetCurrentPoint(_dragHost).Position;
        UpdateRowDrag(drag);
        FinishRowDrag(commit: true);
        e.Handled = true;
    }

    private void OnRowPointerCanceled(PointerRoutedEventArgs e)
    {
        if (_rowDrag is not { } drag || e.Pointer.PointerId != drag.PointerId) { return; }
        if (drag.Active) { CancelRowDrag(); } else { CancelPendingDrag(); }
    }

    private void OnRowPointerCaptureLost(PointerRoutedEventArgs e)
    {
        if (_rowDrag is { Active: true } drag && e.Pointer.PointerId == drag.PointerId)
        {
            CancelRowDrag();
        }
    }

    private void CancelPendingDrag()
    {
        _dragHoldTimer?.Stop();
        if (_rowDrag is { Active: false }) { _rowDrag = null; }
    }

    private void BeginRowDrag(RowDragState drag, bool held)
    {
        _dragHoldTimer?.Stop();
        if (_dragHost is null || !ReferenceEquals(_rowDrag, drag) || drag.Active) { return; }
        var from = _effects.IndexOf(drag.Model);
        if (from < 0 || !drag.Row.CapturePointer(drag.Pointer))
        {
            CancelPendingDrag();
            return;
        }

        var slots = CaptureRowSlots();
        if (from >= slots.Length || slots[from].Height <= 0)
        {
            drag.Row.ReleasePointerCapture(drag.Pointer);
            CancelPendingDrag();
            return;
        }

        drag.Active = true;
        drag.Held = held;
        drag.From = from;
        drag.To = from;
        drag.Slots = slots;
        drag.Centers = slots.Select(slot => slot.Center).ToArray();
        drag.Tops = slots.Select(slot => slot.Top).ToArray();
        drag.Heights = slots.Select(slot => slot.Height).ToArray();
        drag.Scroller = FindScrollViewer(_list);
        drag.InitialScrollOffset = drag.Scroller?.VerticalOffset ?? 0;
        drag.GrabOffsetY = Math.Clamp(drag.PressInHost.Y - slots[from].Top, 0, slots[from].Height);
        _suppressTapUntilTick = Environment.TickCount64 + 300;

        // Hide the real row container completely (zero ghost label underneath)
        // while keeping it in the visual tree so pointer capture stays intact.
        drag.Container.Opacity = 0;

        if (Motion.Enabled)
        {
            for (var i = 0; i < slots.Length; i++)
            {
                if (i == from || slots[i].Container is not { } sibling) { continue; }
                sibling.TranslationTransition = new Vector3Transition { Duration = DragSlideTime };
            }
        }

        BuildDragVisuals(drag);
        UpdateRowDrag(drag);
    }

    private RowSlot[] CaptureRowSlots()
    {
        var host = _dragLayer;
        var slots = new RowSlot[_effects.Count];
        double fallbackLeft = 0;
        double fallbackWidth = Math.Max(0, _dragLayer.ActualWidth);
        double fallbackHeight = 52;
        double fallbackSpan = 56;

        for (var i = 0; i < _effects.Count; i++)
        {
            var model = _effects[i];
            var container = model.Row is { } r ? _list.ContainerFromItem(r) as ListViewItem : null;
            var slot = new RowSlot { Model = model, Container = container };
            if (container is not null && container.ActualHeight > 0)
            {
                var origin = container.TransformToVisual(host).TransformPoint(default);
                slot.Left = origin.X;
                slot.Top = origin.Y;
                slot.Width = container.ActualWidth;
                slot.Height = container.ActualHeight;
                fallbackLeft = slot.Left;
                fallbackWidth = slot.Width;
                fallbackHeight = slot.Height;
            }
            slots[i] = slot;
        }

        // Compute inter-row gap from any two adjacent realized rows.
        for (var i = 0; i + 1 < slots.Length; i++)
        {
            if (slots[i].Height > 0 && slots[i + 1].Height > 0)
            {
                fallbackSpan = Math.Max(slots[i].Height, slots[i + 1].Top - slots[i].Top);
                break;
            }
        }

        // Extrapolate any virtualized rows outside the viewport so centers stay monotonic.
        var firstRealized = Array.FindIndex(slots, s => s.Height > 0);
        if (firstRealized >= 0)
        {
            for (var i = firstRealized - 1; i >= 0; i--)
            {
                slots[i].Left = fallbackLeft;
                slots[i].Width = fallbackWidth;
                slots[i].Height = fallbackHeight;
                slots[i].Top = slots[i + 1].Top - fallbackSpan;
            }
            for (var i = firstRealized + 1; i < slots.Length; i++)
            {
                if (slots[i].Height > 0) { continue; }
                slots[i].Left = fallbackLeft;
                slots[i].Width = fallbackWidth;
                slots[i].Height = fallbackHeight;
                slots[i].Top = slots[i - 1].Top + fallbackSpan;
            }
        }

        for (var i = 0; i < slots.Length; i++)
        {
            slots[i].Span = i + 1 < slots.Length
                ? Math.Max(slots[i].Height, slots[i + 1].Top - slots[i].Top)
                : i > 0
                    ? Math.Max(slots[i].Height, slots[i].Top - slots[i - 1].Top)
                    : slots[i].Height + 4;
        }

        return slots;
    }

    private void BuildDragVisuals(RowDragState drag)
    {
        var slot = drag.Slots[drag.From];
        var light = ActualTheme == ElementTheme.Light;

        // Target insertion / sideways-remove slot behind the floating card.
        var removeIcon = new FontIcon
        {
            Glyph = "\uE74D",
            FontSize = 15,
            VerticalAlignment = VerticalAlignment.Center,
            Foreground = new SolidColorBrush(RemoveAccentColor(light)),
        };
        var removeLabel = TextStyles.Text("Remove", TextStyles.BodyStrong);
        removeLabel.VerticalAlignment = VerticalAlignment.Center;
        removeLabel.Foreground = new SolidColorBrush(RemoveAccentColor(light));
        var removeContent = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            Opacity = 0,
            Children = { removeIcon, removeLabel },
        };
        var slotBgBrush = new SolidColorBrush(SlotAccentFill(light));
        var slotHint = new Border
        {
            Width = slot.Width,
            Height = slot.Height,
            CornerRadius = new(8),
            BorderThickness = new(_highContrast ? 1 : 0),
            Background = slotBgBrush,
            Child = removeContent,
            IsHitTestVisible = false,
        };
        drag.SlotBgBrush = slotBgBrush;
        if (_highContrast)
        {
            slotHint.BorderBrush = new SolidColorBrush(Color.FromArgb(255, 255, 255, 255));
        }

        // Single opaque floating card mirroring the dragged row (no translucent ghosting).
        var normalSummary = RowSummary(drag.Model);
        drag.NormalSummary = normalSummary;
        var previewGrid = new Grid
        {
            ColumnSpacing = 8,
            Padding = new(8, 8, 8, 8),
            IsHitTestVisible = false,
        };
        previewGrid.ColumnDefinitions.Add(new() { Width = new(34) });
        previewGrid.ColumnDefinitions.Add(new() { Width = new(1, GridUnitType.Star) });
        previewGrid.ColumnDefinitions.Add(new() { Width = GridLength.Auto });

        var previewKnob = SidebarAmountKnob.CreatePreview(drag.Model.Value.Mix, drag.Model.Value.Enabled);
        previewGrid.Children.Add(previewKnob);

        var text = new StackPanel
        {
            VerticalAlignment = VerticalAlignment.Center,
            Opacity = drag.Model.Value.Enabled ? 1 : 0.55,
        };
        text.Children.Add(TextStyles.Text(EffectName(drag.Model.Value), TextStyles.BodyStrong));
        var summaryText = TextStyles.Text(drag.Held ? "Slide sideways to remove" : normalSummary, TextStyles.SecondaryCaption);
        drag.PreviewSummary = summaryText;
        text.Children.Add(summaryText);
        previewGrid.Children.Add(text);
        Grid.SetColumn(text, 1);

        // Right-side mirror: preserves the resting row geometry so lifting never jumps.
        var normalRight = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            VerticalAlignment = VerticalAlignment.Center,
        };
        if (drag.Model.Delay is { Visibility: Visibility.Visible } delay)
        {
            var delayMirror = TextStyles.Text(delay.Text, TextStyles.SecondaryCaption);
            delayMirror.VerticalAlignment = VerticalAlignment.Center;
            normalRight.Children.Add(delayMirror);
        }
        if (drag.Model.Status is { Visibility: Visibility.Visible })
        {
            normalRight.Children.Add(new FontIcon
            {
                Glyph = "\uE7BA",
                FontSize = 16,
                Foreground = new SolidColorBrush(Color.FromArgb(255, 255, 110, 90)),
                VerticalAlignment = VerticalAlignment.Center,
            });
        }
        normalRight.Children.Add(new FontIcon
        {
            Glyph = "\uE712",
            FontSize = 16,
            Width = 28,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            Opacity = 0.65,
        });
        normalRight.Children.Add(BuildSwitchMirror(drag.Model.Value.Enabled, light));
        drag.PreviewNormalRight = normalRight;

        // Opaque 8px rounded remove pill shown on the card once removal is armed.
        var badgeContent = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
        badgeContent.Children.Add(new FontIcon
        {
            Glyph = "\uE74D",
            FontSize = 13,
            Foreground = new SolidColorBrush(Colors.White),
            VerticalAlignment = VerticalAlignment.Center,
        });
        var badgeText = TextStyles.Text("Release to remove", TextStyles.Caption);
        badgeText.Foreground = new SolidColorBrush(Colors.White);
        badgeText.VerticalAlignment = VerticalAlignment.Center;
        badgeContent.Children.Add(badgeText);
        var removeBadge = new Border
        {
            CornerRadius = new(8),
            Padding = new(10, 5, 10, 5),
            Background = new SolidColorBrush(RemovePillFill(light)),
            VerticalAlignment = VerticalAlignment.Center,
            Visibility = Visibility.Collapsed,
            Child = badgeContent,
        };
        drag.PreviewRemoveBadge = removeBadge;

        var rightHost = new Grid { VerticalAlignment = VerticalAlignment.Center };
        rightHost.Children.Add(normalRight);
        rightHost.Children.Add(removeBadge);
        previewGrid.Children.Add(rightHost);
        Grid.SetColumn(rightHost, 2);

        var previewBgBrush = new SolidColorBrush(LiftedSurfaceFill(light, removeArmed: false));
        var preview = new Border
        {
            Width = slot.Width,
            MinHeight = slot.Height,
            CornerRadius = new(8),
            BorderThickness = new(_highContrast ? 1 : 0),
            Background = previewBgBrush,
            Child = previewGrid,
            IsHitTestVisible = false,
            CenterPoint = new Vector3((float)slot.Width / 2, (float)slot.Height / 2, 0),
            Scale = new Vector3(drag.Held ? 1.018f : 1.01f, drag.Held ? 1.018f : 1.01f, 1),
        };
        drag.PreviewBgBrush = previewBgBrush;
        if (_highContrast)
        {
            preview.BorderBrush = new SolidColorBrush(Colors.White);
        }
        if (Motion.Enabled)
        {
            preview.ScaleTransition = new Vector3Transition { Duration = Motion.Fast };
        }
        AutomationProperties.SetAccessibilityView(preview, AccessibilityView.Raw);
        AutomationProperties.SetAccessibilityView(slotHint, AccessibilityView.Raw);

        drag.SlotHint = slotHint;
        drag.SlotRemoveContent = removeContent;
        drag.Preview = preview;

        _dragLayer.Children.Clear();
        _dragLayer.Children.Add(slotHint);
        _dragLayer.Children.Add(preview);
        _dragLayer.Visibility = Visibility.Visible;
    }

    private FrameworkElement BuildSwitchMirror(bool enabled, bool light)
    {
        var trackColor = enabled
            ? (light ? Color.FromArgb(255, 63, 115, 0) : Color.FromArgb(255, 166, 255, 0))
            : (light ? Color.FromArgb(90, 0, 0, 0) : Color.FromArgb(90, 255, 255, 255));
        var knobColor = enabled
            ? (light ? Colors.White : Color.FromArgb(255, 21, 32, 0))
            : (light ? Color.FromArgb(210, 60, 66, 60) : Color.FromArgb(210, 215, 220, 215));
        var track = new Border
        {
            Width = 40,
            Height = 20,
            CornerRadius = new(10),
            Padding = new(3),
            Background = enabled ? new SolidColorBrush(trackColor) : new SolidColorBrush(Colors.Transparent),
            BorderBrush = new SolidColorBrush(trackColor),
            BorderThickness = new(enabled ? 0 : 1),
            VerticalAlignment = VerticalAlignment.Center,
        };
        track.Child = new Border
        {
            Width = 12,
            Height = 12,
            CornerRadius = new(6),
            Background = new SolidColorBrush(knobColor),
            HorizontalAlignment = enabled ? HorizontalAlignment.Right : HorizontalAlignment.Left,
            VerticalAlignment = VerticalAlignment.Center,
        };
        return track;
    }

    private void UpdateRowDrag(RowDragState drag)
    {
        if (!drag.Active || drag.Preview is null || drag.SlotHint is null) { return; }
        var fromSlot = drag.Slots[drag.From];
        var scrollDelta = (drag.Scroller?.VerticalOffset ?? 0) - drag.InitialScrollOffset;
        var dx = drag.LastInHost.X - drag.PressInHost.X;
        var dy = drag.LastInHost.Y + scrollDelta - drag.PressInHost.Y;

        if (!drag.MovedVertically && Math.Abs(dy) > 14)
        {
            drag.MovedVertically = true;
        }

        var removeArmed = ChainDragPolicy.Remove(drag.Held, drag.RemoveArmed, dx, dy, fromSlot.Width);
        drag.RemoveArmed = removeArmed;

        var firstTop = drag.Slots[0].Top - scrollDelta;
        var lastTop = drag.Slots[^1].Top + drag.Slots[^1].Height - fromSlot.Height - scrollDelta;
        var rawTop = drag.LastInHost.Y - drag.GrabOffsetY;
        var visualTop = Math.Clamp(rawTop, firstTop - 8, Math.Max(firstTop - 8, lastTop + 8));
        var contentCenter = visualTop + scrollDelta + fromSlot.Height / 2;

        drag.To = removeArmed
            ? drag.From
            : _effects.Count > 1
                ? ChainDragPolicy.Target(drag.Centers, drag.To, contentCenter)
                : 0;

        // Pure vertical rail for quick reorder; full sideways travel after press-hold.
        var visualX = drag.Held
            ? Math.Clamp(dx, -fromSlot.Width * 0.72, fromSlot.Width * 0.72)
            : 0;
        drag.PreviewVisualX = visualX;
        drag.PreviewVisualTop = visualTop;

        Canvas.SetLeft(drag.Preview, fromSlot.Left + visualX);
        Canvas.SetTop(drag.Preview, visualTop);

        var light = ActualTheme == ElementTheme.Light;
        var sidewaysProgress = drag.Held ? ChainDragPolicy.RemoveProgress(dx, fromSlot.Width) : 0;
        var showingRemoveIntent = drag.Held && (removeArmed || Math.Abs(dx) > 16);

        if (drag.PreviewBgBrush is not null)
        {
            drag.PreviewBgBrush.Color = LiftedSurfaceFill(light, removeArmed);
        }
        drag.Preview.Opacity = removeArmed ? 0.94 : 1;
        drag.Preview.Scale = removeArmed
            ? new Vector3(0.985f, 0.985f, 1)
            : new Vector3(drag.Held ? 1.018f : 1.01f, drag.Held ? 1.018f : 1.01f, 1);

        if (drag.PreviewNormalRight is not null)
        {
            drag.PreviewNormalRight.Visibility = removeArmed ? Visibility.Collapsed : Visibility.Visible;
        }
        if (drag.PreviewRemoveBadge is not null)
        {
            drag.PreviewRemoveBadge.Visibility = removeArmed ? Visibility.Visible : Visibility.Collapsed;
        }
        if (drag.PreviewSummary is not null)
        {
            var nextSummary = removeArmed
                ? (ConfirmEffectRemoval ? "Asks before removing" : "Removes from chain")
                : drag.Held && !drag.MovedVertically && Math.Abs(dx) <= 16
                    ? "Slide sideways to remove"
                    : drag.NormalSummary;
            if (drag.PreviewSummary.Text != nextSummary) { drag.PreviewSummary.Text = nextSummary; }
        }

        // Position the open slot hint at the exact target gap (or original slot while removing).
        var slotTop = ChainDragPolicy.TargetSlotTop(drag.Tops, drag.Heights, drag.From, drag.To) - scrollDelta;
        Canvas.SetLeft(drag.SlotHint, fromSlot.Left);
        Canvas.SetTop(drag.SlotHint, slotTop);
        if (drag.SlotBgBrush is not null)
        {
            drag.SlotBgBrush.Color = showingRemoveIntent
                ? RemoveSlotFill(light, removeArmed, sidewaysProgress)
                : SlotAccentFill(light);
        }
        if (drag.SlotRemoveContent is not null)
        {
            drag.SlotRemoveContent.Opacity = removeArmed ? 1 : showingRemoveIntent ? Math.Clamp(sidewaysProgress, 0.25, 0.85) : 0;
        }

        for (var i = 0; i < drag.Slots.Length; i++)
        {
            if (i == drag.From || drag.Slots[i].Container is not { } sibling) { continue; }
            var offset = ChainDragPolicy.SiblingOffset(i, drag.From, drag.To, fromSlot.Span);
            sibling.Translation = new Vector3(0, (float)offset, 0);
        }
    }

    private void UpdateDragAutoScroll(RowDragState drag)
    {
        if (_dragHost is null || drag.Scroller is not { ScrollableHeight: > 0 } || drag.RemoveArmed)
        {
            StopDragAutoScroll();
            return;
        }
        var y = drag.LastInHost.Y;
        var height = _dragHost.ActualHeight;
        double velocity = 0;
        if (y < AutoScrollEdge) { velocity = -AutoScrollMaxStep * Math.Clamp((AutoScrollEdge - y) / AutoScrollEdge, 0, 1); }
        else if (y > height - AutoScrollEdge) { velocity = AutoScrollMaxStep * Math.Clamp((y - (height - AutoScrollEdge)) / AutoScrollEdge, 0, 1); }

        drag.AutoScrollVelocity = velocity;
        if (Math.Abs(velocity) < 0.5)
        {
            StopDragAutoScroll();
            return;
        }
        _dragScrollTimer ??= CreateDragTimer(TimeSpan.FromMilliseconds(16), OnDragAutoScrollTick, repeating: true);
        if (!_dragScrollTimer.IsRunning) { _dragScrollTimer.Start(); }
    }

    private void OnDragAutoScrollTick()
    {
        if (_rowDrag is not { Active: true } drag || drag.Scroller is not { } scroller || Math.Abs(drag.AutoScrollVelocity) < 0.5)
        {
            StopDragAutoScroll();
            return;
        }
        var next = Math.Clamp(scroller.VerticalOffset + drag.AutoScrollVelocity, 0, scroller.ScrollableHeight);
        if (Math.Abs(next - scroller.VerticalOffset) < 0.25) { return; }
        scroller.ChangeView(null, next, null, disableAnimation: true);
        UpdateRowDrag(drag);
    }

    private void StopDragAutoScroll() => _dragScrollTimer?.Stop();

    private bool FinishRowDrag(bool commit)
    {
        _dragHoldTimer?.Stop();
        StopDragAutoScroll();
        if (_rowDrag is not { } drag) { return false; }
        _rowDrag = null;

        if (!drag.Active) { return false; }

        drag.Row.ReleasePointerCaptures();
        _dragLayer.Children.Clear();
        _dragLayer.Visibility = Visibility.Collapsed;

        // Restore the hidden container and clear every sibling translation before layout changes.
        drag.Container.Opacity = 1;
        foreach (var slot in drag.Slots)
        {
            if (slot.Container is not { } container) { continue; }
            container.TranslationTransition = null;
            container.Translation = Vector3.Zero;
        }

        _suppressTapUntilTick = Environment.TickCount64 + 250;

        var currentIndex = _effects.IndexOf(drag.Model);
        if (currentIndex < 0) { return true; }

        if (commit && drag.RemoveArmed)
        {
            Remove(drag.Model, confirm: ConfirmEffectRemoval);
            return true;
        }

        var target = commit ? Math.Clamp(drag.To, 0, _effects.Count - 1) : currentIndex;
        if (commit && target != currentIndex)
        {
            var droppedFromTop = drag.PreviewVisualTop;
            _effects.RemoveAt(currentIndex);
            _effects.Insert(target, drag.Model);
            var transitions = _list.ItemContainerTransitions;
            _list.ItemContainerTransitions = new Microsoft.UI.Xaml.Media.Animation.TransitionCollection();
            RenderRows();
            _list.UpdateLayout();
            _list.ItemContainerTransitions = transitions;
            SlideRow(drag.Model.Row, droppedFromTop);
            EditChanged();
            return true;
        }

        // Cancelled or dropped back in its original slot: glide cleanly back to rest.
        if (Motion.Enabled && drag.Model.Row is { } row && _list.ContainerFromItem(row) is UIElement settled)
        {
            var restTop = settled.TransformToVisual(_dragLayer).TransformPoint(default).Y;
            var dx = (float)drag.PreviewVisualX;
            var dy = (float)(drag.PreviewVisualTop - restTop);
            if (Math.Abs(dx) > 0.5f || Math.Abs(dy) > 0.5f)
            {
                var compositor = CompositionTarget.GetCompositorForCurrentThread();
                var slide = compositor.CreateVector3KeyFrameAnimation();
                slide.Target = "Translation";
                slide.Duration = DragSlideTime;
                slide.InsertKeyFrame(0, new Vector3(dx, dy, 0));
                slide.InsertKeyFrame(1, Vector3.Zero, compositor.CreateCubicBezierEasingFunction(new(0.1f, 0.9f), new(0.2f, 1f)));
                settled.StartAnimation(slide);
            }
        }
        return true;
    }

    private DispatcherQueueTimer CreateDragTimer(TimeSpan interval, Action tick, bool repeating = false)
    {
        var timer = DispatcherQueue.CreateTimer();
        timer.Interval = interval;
        timer.IsRepeating = repeating;
        timer.Tick += (_, _) =>
        {
            if (!repeating) { timer.Stop(); }
            tick();
        };
        return timer;
    }

    private Color LiftedSurfaceFill(bool light, bool removeArmed)
    {
        if (_highContrast) { return _contrastBackground; }
        if (removeArmed)
        {
            return light ? Color.FromArgb(255, 250, 224, 222) : Color.FromArgb(255, 68, 36, 34);
        }
        return light ? Color.FromArgb(255, 240, 243, 238) : Color.FromArgb(255, 46, 51, 47);
    }

    private static Color SlotAccentFill(bool light) =>
        light ? Color.FromArgb(28, 63, 115, 0) : Color.FromArgb(24, 166, 255, 0);

    private static Color RemoveSlotFill(bool light, bool armed, double progress)
    {
        var alpha = armed ? (byte)(light ? 56 : 72) : (byte)Math.Round(16 + progress * 34);
        return light ? Color.FromArgb(alpha, 200, 50, 38) : Color.FromArgb(alpha, 232, 76, 61);
    }

    private static Color RemoveAccentColor(bool light) =>
        light ? Color.FromArgb(255, 180, 35, 24) : Color.FromArgb(255, 255, 118, 102);

    private static Color RemovePillFill(bool light) =>
        light ? Color.FromArgb(255, 180, 35, 24) : Color.FromArgb(255, 198, 52, 40);
}

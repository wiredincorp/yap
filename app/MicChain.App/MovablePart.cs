using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace MicChain.App;

/// <summary>
/// A part of the window that moves between layouts, such as the presets between
/// the title bar and the Routing view.
/// </summary>
/// <remarks>
/// WinUI keeps the accessibility parent a control had in its old place. After a
/// move out of the scrolling Routing view, screen readers and UI Automation would
/// look for the part among that hidden view's children, and lose everything after
/// it in the window. This part's peer finds its parent and neighbours where the
/// part is now. The controls inside take the part as their parent, which never
/// changes. The part itself is left out of the control and content views, so
/// it adds no element of its own.
/// </remarks>
public sealed partial class MovablePart : UserControl
{
    protected override AutomationPeer OnCreateAutomationPeer() => new Peer(this);

    private sealed partial class Peer(MovablePart owner) : FrameworkElementAutomationPeer(owner)
    {
        protected override string GetClassNameCore() => nameof(MovablePart);
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Group;
        protected override bool IsControlElementCore() => false;
        protected override bool IsContentElementCore() => false;

        protected override object? NavigateCore(AutomationNavigationDirection direction)
        {
            if (direction is not (AutomationNavigationDirection.Parent or AutomationNavigationDirection.NextSibling or AutomationNavigationDirection.PreviousSibling))
            {
                return base.NavigateCore(direction);
            }
            var parent = CurrentParent();
            if (direction == AutomationNavigationDirection.Parent || parent is null) { return parent; }
            var siblings = parent.GetChildren();
            var index = siblings?.IndexOf(this) ?? -1;
            if (index < 0) { return null; }
            index += direction == AutomationNavigationDirection.NextSibling ? 1 : -1;
            return index >= 0 && index < siblings!.Count ? siblings[index] : null;
        }

        /// <summary>The nearest ancestor with a peer, or else the window's own root.</summary>
        private AutomationPeer? CurrentParent()
        {
            DependencyObject top = Owner;
            for (var element = VisualTreeHelper.GetParent(Owner); element is not null; element = VisualTreeHelper.GetParent(element))
            {
                if (PeerOf(element) is { } peer) { return peer; }
                top = element;
            }
            // Nothing above has a peer, so the parent is the window's root, which
            // has no element of its own. It is the parent of any other control
            // with no peer above it.
            return TopLevelPeer(top)?.Navigate(AutomationNavigationDirection.Parent) as AutomationPeer;
        }

        private AutomationPeer? TopLevelPeer(DependencyObject element)
        {
            for (var i = 0; i < VisualTreeHelper.GetChildrenCount(element); i++)
            {
                var child = VisualTreeHelper.GetChild(element, i);
                // Another moving part could still report an old parent, and a
                // collapsed control (Settings' back arrow in the mixer) is out
                // of the tree, so its parent is meaningless.
                if (child is MovablePart or UIElement { Visibility: Visibility.Collapsed }) { continue; }
                if (PeerOf(child) is { } peer) { return peer; }
                if (TopLevelPeer(child) is { } found) { return found; }
            }
            return null;
        }

        private static AutomationPeer? PeerOf(DependencyObject element) =>
            element is UIElement ui
                ? FrameworkElementAutomationPeer.FromElement(ui) ?? FrameworkElementAutomationPeer.CreatePeerForElement(ui)
                : null;
    }
}

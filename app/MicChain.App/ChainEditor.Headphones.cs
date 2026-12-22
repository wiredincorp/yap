using MicChain.EngineClient;

namespace MicChain.App;

public sealed partial class ChainEditor
{
    // Keep the overview visible and any popped-out editor in sync. Going through
    // ShowDraft on a drag would close windows and cancel the pending edit timer.
    internal void AdjustPlaybackEq(int? band, float gainDb)
    {
        if (Overview is not PlaybackOverview) { return; }
        var index = PlaybackEq.Find(Effects);
        if (index >= 0)
        {
            var model = _effects[index];
            UpdateEffect(model, PlaybackEq.Adjust(model.Value, band, gainDb));
            return;
        }
        if (band is null || gainDb == 0 || _effects.Count >= AnalysisSnapshot.Stages) { return; }
        _effects.Add(new Model { Value = PlaybackEq.Adjust(null, band, gainDb) });
        RenderRows();
        EditChanged();
    }

    /// <summary>Opens the playback EQ in the detailed editor, reusing any existing EQ.</summary>
    internal void OpenPlaybackEq()
    {
        if (Overview is not PlaybackOverview) { return; }
        var index = PlaybackEq.FindEditable(Effects);
        if (index < 0)
        {
            if (_effects.Count >= AnalysisSnapshot.Stages)
            {
                Message?.Invoke(this, "A chain holds at most 16 effects.");
                return;
            }
            _effects.Add(new Model { Value = PlaybackEq.Adjust(null, null, 0) });
            index = _effects.Count - 1;
            RenderRows();
            EditChanged();
        }
        SelectEffect(index);
    }

    internal void SetPlaybackHint()
    {
        _empty.Children.Clear();
        _empty.Children.Add(TextStyles.Text("No playback effects yet", TextStyles.BodyStrong, wrap: true));
        _empty.Children.Add(TextStyles.Text("Move an EQ slider or add an effect with +.", TextStyles.SecondaryBody, wrap: true));
    }
}

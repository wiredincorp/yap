namespace MicChain.App;

/// <summary>One thing the Ctrl+K palette can do: jump to, add, load, open or switch.</summary>
/// <param name="Title">What the row says, such as an effect or preset name.</param>
/// <param name="Section">The kind of thing, shown at the row's end: "Add effect", "Preset"…</param>
/// <param name="Glyph">A Segoe Fluent Icons glyph.</param>
/// <param name="Run">What choosing the row does.</param>
/// <param name="Detail">A second line, searched too.</param>
/// <param name="Keywords">Other words that find the row, never shown.</param>
public sealed record Command(string Title, string Section, string Glyph, Action Run, string Detail = "", string Keywords = "");

/// <summary>
/// Ranks palette commands for a search. Every word must appear somewhere in a
/// command; names that start with the search come first, then names that
/// contain it, then commands found only by their detail, section or keywords.
/// Ties keep the order the commands were given in.
/// </summary>
public static class CommandSearch
{
    public const int Limit = 80;

    public static IReadOnlyList<Command> Find(IEnumerable<Command> commands, string query, int limit = Limit)
    {
        var words = PluginLibrary.Words(query);
        if (words.Length == 0) { return commands.Take(limit).ToList(); }
        var phrase = string.Join(' ', words);
        return commands
            .Select((command, index) => (command, index, score: Score(command, words, phrase)))
            .Where(match => match.score >= 0)
            .OrderBy(match => match.score).ThenBy(match => match.index)
            .Take(limit)
            .Select(match => match.command)
            .ToList();
    }

    /// <summary>Lower is better; -1 when a word is missing.</summary>
    public static int Score(Command command, IReadOnlyList<string> words, string phrase)
    {
        var all = $"{command.Title} {command.Detail} {command.Section} {command.Keywords}";
        if (!words.All(word => PluginLibrary.Has(all, word))) { return -1; }
        var title = command.Title;
        if (title.Equals(phrase, StringComparison.CurrentCultureIgnoreCase)) { return 0; }
        if (title.StartsWith(phrase, StringComparison.CurrentCultureIgnoreCase)) { return 1; }
        var titleWords = PluginLibrary.Words(title);
        if (words.All(word => titleWords.Any(t => t.StartsWith(word, StringComparison.CurrentCultureIgnoreCase)))) { return 2; }
        if (words.All(word => PluginLibrary.Has(title, word))) { return 3; }
        return 4;
    }
}

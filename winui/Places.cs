using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly ListView places = new(), history = new();
    private readonly ComboBox destinationPane = new() { ItemsSource = new[] { "Left pane", "Right pane" }, SelectedIndex = 0 };

    private static void ShowAddress(Pane pane, bool editing)
    {
        pane.AddressPanel.Visibility = ShowIf(editing);
        pane.BreadcrumbPanel.Visibility = ShowIf(!editing);
    }

    private static void EditAddress(Pane pane)
    {
        ShowAddress(pane, true);
        pane.Address.Focus(FocusState.Keyboard);
        pane.Address.SelectAll();
    }

    private static void RefreshBreadcrumbs(Pane pane)
    {
        var parents = new Stack<string>();
        for (string? path = pane.Location; !string.IsNullOrEmpty(path); path = Path.GetDirectoryName(path))
            parents.Push(path);
        pane.Parents = parents.ToArray();
        pane.Breadcrumbs.ItemsSource = pane.Parents.Select(p => Path.GetFileName(p) is { Length: > 0 } name ? name : p).ToArray();
        ToolTipService.SetToolTip(pane.Breadcrumbs, pane.Location);
        AutomationProperties.SetName(pane.Breadcrumbs, $"{pane.Title} folder path");
        ShowAddress(pane, false);
    }

    private void BuildPlaces()
    {
        AutomationProperties.SetName(places, "Favorite folders and drives");
        AutomationProperties.SetName(history, "Active tab history");
        AutomationProperties.SetName(destinationPane, "Target pane");
        destinationPane.SelectionChanged += (_, _) => ListHistory();
        var split = new Grid { ColumnSpacing = 12 };
        split.ColumnDefinitions.Add(new ColumnDefinition());
        split.ColumnDefinitions.Add(new ColumnDefinition());
        var folders = new Grid { RowSpacing = 10 };
        CmdRow(folders, Heading("Favorites and drives"));
        CmdRow(folders, places, true);
        CmdRow(folders, CmdLine(ActionButton("Go", GoPlace, true), ActionButton("Unpin", UnpinPlace)));
        split.Children.Add(Card(folders));
        var recent = new Grid { RowSpacing = 10 };
        CmdRow(recent, Heading("Tab history"));
        CmdRow(recent, history, true);
        CmdRow(recent, ActionButton("Go to location", GoHistory));
        var card = Card(recent);
        Grid.SetColumn(card, 1);
        split.Children.Add(card);
        places.DoubleTapped += async (_, _) => await GuardAsync(GoPlace);
        history.DoubleTapped += async (_, _) => await GuardAsync(GoHistory);
        places.KeyDown += async (_, e) =>
        {
            if (e.Key == VirtualKey.Enter) { e.Handled = true; await GuardAsync(GoPlace); }
        };
        history.KeyDown += async (_, e) =>
        {
            if (e.Key == VirtualKey.Enter) { e.Handled = true; await GuardAsync(GoHistory); }
        };
        AddPage("Places", "\uE734", split, async () =>
        {
            destinationPane.SelectedIndex = active;
            await ListPlaces();
        }, CmdLine(destinationPane, ActionButton("Refresh drives", ListPlaces)));
    }

    private async Task ListPlaces()
    {
        var data = await CallAsync(new { op = "places" });
        places.Items.Clear();
        foreach (string key in new[] { "favorites", "drives" })
        {
            foreach (var row in data.GetProperty(key).EnumerateArray())
            {
                string path = row.GetString()!;
                var item = new ListViewItem
                {
                    Tag = (path, key == "favorites"), Content = new StackPanel
                    {
                        Spacing = 3, Children = { Label(path), Caption(key == "favorites" ? "Favorite" : "Drive") }
                    }
                };
                ToolTipService.SetToolTip(item, path);
                places.Items.Add(item);
            }
        }
        ListHistory();
    }

    private void ListHistory()
    {
        if (destinationPane.SelectedIndex < 0) return;
        var pane = panes[destinationPane.SelectedIndex];
        history.ItemsSource = pane.History.ToArray();
        history.SelectedIndex = pane.Cursor;
        if (history.SelectedItem != null) history.ScrollIntoView(history.SelectedItem);
    }

    private async Task UnpinPlace()
    {
        if (places.SelectedItem is not ListViewItem { Tag: ValueTuple<string, bool> item } || !item.Item2)
            throw new InvalidOperationException("Choose a favorite to remove.");
        await TogglePlace(item.Item1);
        await ListPlaces();
    }

    private async Task GoPlace()
    {
        if (places.SelectedItem is not ListViewItem { Tag: ValueTuple<string, bool> item })
            throw new InvalidOperationException("Choose a favorite or drive.");
        var pane = panes[destinationPane.SelectedIndex];
        await Navigate(pane, item.Item1);
        ActivatePane(pane);
        GoTo(0);
    }

    private async Task GoHistory()
    {
        var pane = panes[destinationPane.SelectedIndex];
        int i = history.SelectedIndex;
        if (i < 0 || i >= pane.History.Count || history.SelectedItem as string != pane.History[i])
            throw new InvalidOperationException("Choose a location from the current tab history.");
        await Navigate(pane, pane.History[i], i);
        ActivatePane(pane);
        GoTo(0);
    }
}

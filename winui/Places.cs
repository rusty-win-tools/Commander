using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly ListView places = new(), history = new();
    private readonly ComboBox destinationPane = new() { ItemsSource = new[] { "Left pane", "Right pane" }, SelectedIndex = 0 };
    private readonly Border noPlaces = RustyUi.Empty("\uE734", "No locations", "Pin a folder from its pane or refresh the available drives.");
    private readonly Border noHistory = RustyUi.Empty("\uE81C", "No tab history", "Browse to a folder in this pane to start its history.");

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
        var go = ActionButton("Go", GoPlace, true);
        var unpin = new Button { Content = "Unpin" };
        var revisit = ActionButton("Go to location", GoHistory);
        go.IsEnabled = unpin.IsEnabled = revisit.IsEnabled = false;
        void SetActions()
        {
            go.IsEnabled = places.SelectedItem != null;
            unpin.IsEnabled = places.SelectedItem is ListViewItem { Tag: ValueTuple<string, bool> entry } && entry.Item2;
        }
        places.SelectionChanged += (_, _) => SetActions();
        unpin.Click += async (_, _) =>
        {
            unpin.IsEnabled = false;
            await GuardAsync(UnpinPlace);
            SetActions();
        };
        history.SelectionChanged += (_, _) => revisit.IsEnabled = history.SelectedIndex >= 0;
        var folders = new Grid { RowSpacing = 10 };
        CmdRow(folders, Heading("Favorites and drives"));
        CmdRow(folders, new Grid { Children = { places, noPlaces } }, true);
        CmdRow(folders, RustyUi.Toolbar(go, unpin));
        var recent = new Grid { RowSpacing = 10 };
        CmdRow(recent, Heading("Tab history"));
        CmdRow(recent, new Grid { Children = { history, noHistory } }, true);
        CmdRow(recent, revisit);
        var locations = Card(folders);
        var visits = Card(recent);
        var split = new ScrollViewer { Content = RustyUi.Pair(locations, visits, 640) };
        split.SizeChanged += (_, e) =>
        {
            double height = e.NewSize.Height;
            locations.Height = visits.Height = Math.Max(270, e.NewSize.Width < 640 ? (height - 12) / 2 : height);
        };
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
        }, RustyUi.Toolbar(destinationPane, ActionButton("Refresh drives", ListPlaces)));
    }

    private static ListViewItem LocationItem(string path, string kind, object tag)
    {
        var name = Path.GetFileName(Path.TrimEndingDirectorySeparator(path));
        var title = new StackPanel { Spacing = 2, Children = { RustyUi.Cell(name.Length == 0 ? path : name) } };
        if (name.Length > 0) title.Children.Add(Caption(path));
        var item = new ListViewItem
        {
            Style = StyleFor("ResultItem"), Tag = tag, Padding = new Thickness(6, 8, 6, 8),
            Content = CmdFlex(title, Caption(kind))
        };
        ToolTipService.SetToolTip(item, path);
        AutomationProperties.SetName(item, $"{path} · {kind}");
        return item;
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
                places.Items.Add(LocationItem(path, key == "favorites" ? "Favorite" : "Drive", (path, key == "favorites")));
            }
        }
        noPlaces.Visibility = ShowIf(places.Items.Count == 0);
        ListHistory();
    }

    private void ListHistory()
    {
        if (destinationPane.SelectedIndex < 0) return;
        var pane = panes[destinationPane.SelectedIndex];
        history.Items.Clear();
        for (int i = 0; i < pane.History.Count; i++)
        {
            string path = pane.History[i];
            history.Items.Add(LocationItem(path, i == pane.Cursor ? "Current" : i < pane.Cursor ? "Back" : "Forward", path));
        }
        noHistory.Visibility = ShowIf(history.Items.Count == 0);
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
        if (i < 0 || i >= pane.History.Count || history.SelectedItem is not ListViewItem { Tag: string path } || path != pane.History[i])
            throw new InvalidOperationException("Choose a location from the current tab history.");
        await Navigate(pane, pane.History[i], i);
        ActivatePane(pane);
        GoTo(0);
    }
}

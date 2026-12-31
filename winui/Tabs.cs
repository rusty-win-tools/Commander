using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private const int TabLimit = 96;
    private sealed record FolderTab(string Path, string[] History, int Cursor, int Page, string Filter,
        string Sort, bool Descending, bool Hidden, string[]? Highlights);

    private static void NamePane(Pane pane)
    {
        AutomationProperties.SetName(pane.Address, $"{pane.Title} address");
        AutomationProperties.SetName(pane.Filter, $"{pane.Title} name filter");
        AutomationProperties.SetName(pane.Sort, $"{pane.Title} sort order");
        AutomationProperties.SetName(pane.List, $"{pane.Title} files and folders");
        AutomationProperties.SetName(pane.Tabs, $"{pane.Title} folder tabs");
    }

    private void ConfigureTabs(Pane pane)
    {
        pane.Tabs.AddTabButtonClick += async (_, _) => await GuardAsync(() => NewTab(pane));
        pane.Tabs.TabCloseRequested += async (_, args) => await GuardAsync(() => CloseTab(pane, args.Tab));
        pane.Tabs.SelectionChanged += async (_, _) =>
        {
            if (!pane.Loading && pane.Tabs.SelectedItem is TabViewItem item && item != pane.CurrentTab)
                await GuardAsync(() => SwitchTab(pane, item));
        };
    }

    private static void SetTab(TabViewItem item, FolderTab tab)
    {
        string title = Path.GetFileName(tab.Path);
        item.Header = title.Length == 0 ? tab.Path : title;
        item.Tag = tab;
        ToolTipService.SetToolTip(item, tab.Path);
    }

    // Keep only a navigation snapshot for inactive tabs, never an old listing or transfer selection.
    private static void SaveTab(Pane pane)
    {
        if (pane.CurrentTab == null)
        {
            pane.CurrentTab = new TabViewItem { IsClosable = false };
            pane.Tabs.TabItems.Add(pane.CurrentTab);
        }
        SetTab(pane.CurrentTab, new FolderTab(pane.Location, pane.History.ToArray(), pane.Cursor, pane.Page,
            pane.Filter.Text, pane.Sort.SelectedItem?.ToString() ?? "Name", pane.Descending, pane.Hidden.IsChecked == true, null));
        pane.Tabs.SelectedItem = pane.CurrentTab;
    }

    private static TabViewItem AppendTab(Pane pane, string path, string[]? highlights = null)
    {
        if (pane.Tabs.TabItems.Count >= TabLimit) throw new InvalidOperationException("Close a tab first. Each pane holds up to 96.");
        var item = new TabViewItem();
        SetTab(item, new FolderTab(path, [path], 0, 0, "", "Name", false, false, highlights));
        if (pane.CurrentTab != null) pane.CurrentTab.IsClosable = true;
        pane.Tabs.TabItems.Add(item);
        return item;
    }

    private async Task SwitchTab(Pane pane, TabViewItem item)
    {
        if (pane.Loading || pane.CurrentTab == item || item.Tag is not FolderTab tab) return;
        ActivatePane(pane);
        try
        {
            await ReadPane(pane, "browse", tab.Path, tab.Page, null, true, item, tab.Highlights);
        }
        finally { pane.Tabs.SelectedItem = pane.CurrentTab; }
    }

    private async Task NewTab(Pane pane)
    {
        if (pane.Loading || pane.CurrentTab == null) return;
        var item = AppendTab(pane, pane.Location);
        await SwitchTab(pane, item);
    }

    private Task CycleTab(Pane pane, int step)
    {
        var tabs = pane.Tabs.TabItems;
        if (pane.CurrentTab == null || tabs.Count < 2) return Task.CompletedTask;
        int index = (tabs.IndexOf(pane.CurrentTab) + step + tabs.Count) % tabs.Count;
        return SwitchTab(pane, (TabViewItem)tabs[index]);
    }

    private async Task CloseTab(Pane pane, TabViewItem? item)
    {
        var tabs = pane.Tabs.TabItems;
        if (pane.Loading || item == null || tabs.Count < 2) return;
        if (pane.CurrentTab == item) await CycleTab(pane, tabs.IndexOf(item) == tabs.Count - 1 ? -1 : 1);
        if (pane.CurrentTab != item) tabs.Remove(item);
        if (pane.CurrentTab != null) pane.CurrentTab.IsClosable = tabs.Count > 1;
    }

    private async Task BrowseInputs(Pane pane, string[] paths, bool localOnly = false)
    {
        if (pane.Loading) throw new InvalidOperationException("Wait for this pane to finish loading.");
        var groups = await CallAsync(new { op = "locations", paths, localOnly });
        if (pane.Loading) throw new InvalidOperationException("Wait for this pane to finish loading.");
        if (groups.GetArrayLength() + Math.Max(0, pane.Tabs.TabItems.Count - 1) > TabLimit)
            throw new InvalidOperationException("Close some tabs or drop fewer folders.");
        int group = 0;
        foreach (var row in groups.EnumerateArray())
        {
            string folder = row.GetProperty("folder").GetString()!;
            var files = row.GetProperty("highlights");
            string[]? selection = files.GetArrayLength() == 0 ? null : files.EnumerateArray().Select(x => x.GetString()!).ToArray();
            if (group++ == 0) await ReadPane(pane, "browse", folder, 0, null, false, highlights: selection);
            else AppendTab(pane, folder, selection);
        }
    }
}

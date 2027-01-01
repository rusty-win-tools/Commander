using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Text.Json;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.Storage.Streams;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private Entry[] held = [];
    private bool heldCut, working;
    private readonly StackPanel jobPanel = new() { Visibility = Visibility.Collapsed, Spacing = 4 };
    private readonly TextBlock jobStatus = Caption("");
    private readonly ProgressBar jobProgress = new();
    private readonly ListView activity = new() { SelectionMode = ListViewSelectionMode.None, ItemContainerStyle = StyleFor("ResultItem") };
    private readonly Border noActivity = RustyUi.Empty("\uE81C", "No operations yet", "Completed and stopped operations appear here for this session.");
    private readonly TextBox searchRoot = new() { Header = "Search in" };
    private readonly TextBox searchTerm = new() { Header = "Name contains", PlaceholderText = "Part of a file or folder name" };
    private readonly ComboBox searchKind = new() { ItemsSource = new[] { "All", "Files", "Folders" }, SelectedIndex = 0, MinWidth = 100 };
    private readonly CheckBox searchChildren = new() { Content = "Subfolders", IsChecked = true, MinWidth = 0 };
    private readonly CheckBox searchHidden = new() { Content = "Hidden", MinWidth = 0 };
    private readonly ListView hits = new();
    private readonly TextBlock searchStatus = Caption("Links and offline items are skipped.");
    private readonly Border searchEmpty = new() { VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false };
    private readonly Button hitBack = new(), hitForward = new();
    private int hitPage;

    private static TextBlock Message(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };

    private async Task<ContentDialogResult> Dialog(ContentDialog dialog)
    {
        if (hostDialog || hostClosing) return ContentDialogResult.None;
        hostDialog = true;
        dialog.XamlRoot = Root.XamlRoot;
        dialog.RequestedTheme = Root.RequestedTheme;
        dialog.DefaultButton = ContentDialogButton.Close;
        try { return await dialog.ShowAsync(); }
        finally { hostDialog = false; }
    }

    private async Task<Entry[]> RequireSelection(Pane pane)
    {
        if (pane.Loading || pane.List.SelectedItems.Count + pane.OtherCount == 0)
            throw new InvalidOperationException("Select files or folders in the source pane.");
        if (pane.OtherCount == 0) return pane.Selected;
        int version = pane.SelectionVersion;
        var data = await CallAsync(new
        {
            op = "selection", side = pane.Side, revision = pane.Revision, fromPage = pane.Page,
            pageSelection = pane.PageSelection, replaceSelection = pane.ReplaceSelection
        });
        if (pane.Loading || version != pane.SelectionVersion || data.GetArrayLength() != pane.List.SelectedItems.Count + pane.OtherCount)
            throw new InvalidOperationException("The selection changed. Review the marked items again.");
        return data.EnumerateArray().Select(ReadEntry).ToArray();
    }

    private static void ToClipboard(string text)
    {
        var data = new DataPackage();
        data.SetText(text);
        Clipboard.SetContent(data);
    }

    private async Task CopyPaths()
    {
        ToClipboard(string.Join(Environment.NewLine, (await RequireSelection(Source)).Select(x => x.Path)));
        Notify("Paths copied as text.");
    }

    private async Task SendToShell(bool reveal)
    {
        var pane = Source;
        var chosen = await RequireSelection(pane);
        if (chosen.Length > 1_024)
            throw new InvalidOperationException("Select up to 1,024 items for a Windows handoff. Use Copy or Move for a larger batch.");
        await CallAsync(new { op = "shellItems", side = pane.Side, revision = pane.Revision, paths = chosen.Select(x => x.Path) });
        var items = new List<IStorageItem>(chosen.Length);
        foreach (var item in chosen)
        {
            if (item.Folder) items.Add(await StorageFolder.GetFolderFromPathAsync(item.Path));
            else items.Add(await StorageFile.GetFileFromPathAsync(item.Path));
        }
        if (reveal)
        {
            var folder = await StorageFolder.GetFolderFromPathAsync(Path.GetDirectoryName(chosen[0].Path)!);
            var options = new FolderLauncherOptions();
            foreach (var item in items) options.ItemsToSelect.Add(item);
            if (!await Launcher.LaunchFolderAsync(folder, options))
                throw new IOException("Explorer could not reveal the selected items.");
        }
        else
        {
            var package = new DataPackage { RequestedOperation = DataPackageOperation.Copy };
            package.SetStorageItems(items, true);
            Clipboard.SetContent(package);
            Notify($"{items.Count:N0} references copied to the Windows clipboard. Commander’s pending list is unchanged.");
        }
    }

    private async Task Stash(bool moving)
    {
        var pane = Source;
        var entries = await RequireSelection(pane);
        await CallAsync(new { op = "stash", side = pane.Side, revision = pane.Revision, paths = entries.Select(x => x.Path), moving });
        held = entries;
        heldCut = moving;
        clipboardSummary.Text = $"{entries.Length} for {(moving ? "move" : "copy")} · Esc to clear";
    }

    private async Task ClearSelection()
    {
        var pane = Source;
        held = [];
        clipboardSummary.Text = "";
        await CallAsync(new { op = "clear" });
        await Arrange(pane, pane.Page, "clear");
    }

    private async Task Review(string action)
    {
        if (working || panes.Any(p => p.Loading)) throw new InvalidOperationException("Wait for the current operation.");
        var pane = Source;
        if (pane.Revision == 0) throw new InvalidOperationException("Open a folder first.");
        var entries = action switch
        {
            "New folder" => Array.Empty<Entry>(),
            "Paste" => held,
            _ => await RequireSelection(pane)
        };
        if (action == "Paste" && entries.Length == 0) throw new InvalidOperationException("Use Copy for paste or Cut for paste in a file's menu first.");
        if (action is "Rename" or "Open in Windows" && entries.Length != 1) throw new InvalidOperationException("Select exactly one item.");
        if (entries.Any(x => x.Blocked)) throw new InvalidOperationException("Links and offline items cannot be used.");
        var paths = entries.Select(x => x.Path).ToArray();
        var revision = pane.Revision;
        var moving = action == "Move" || (action == "Paste" && heldCut);
        var label = action == "Paste" ? moving ? "Move" : "Copy" : action;
        var form = new StackPanel { Spacing = 10 };
        if (entries.Length > 0)
        {
            var summary = Caption($"{entries.Length:N0} items · {entries.Count(x => x.Folder):N0} folders · {entries.Sum(x => (decimal)x.Bytes):N0} bytes excluding folder contents");
            summary.TextWrapping = TextWrapping.Wrap;
            form.Children.Add(summary);
            var review = new ListView { MaxHeight = 145, SelectionMode = ListViewSelectionMode.None, ItemsSource = paths };
            AutomationProperties.SetName(review, "All source paths, including selections on other pages");
            ScrollViewer.SetHorizontalScrollBarVisibility(review, ScrollBarVisibility.Auto);
            form.Children.Add(review);
            if (action != "Paste" && pane.OtherCount > 0)
                form.Children.Add(Message($"Includes {pane.OtherCount:N0} selected items from other pages."));
        }
        else form.Children.Add(Message(pane.Location));
        var target = new TextBox { Header = "Destination folder", Text = action == "Paste" ? pane.Location : Other.Location };
        var name = new TextBox { Header = "New name", Text = action == "Rename" ? entries[0].Name : "" };
        var keepBoth = new CheckBox { Content = "Keep both · number incoming names" };
        var reviewed = new CheckBox { Content = "I reviewed these items" };
        switch (label)
        {
            case "Copy":
            case "Move":
                form.Children.Add(CmdFlex(target, ActionButton("Browse", async () =>
                {
                    if (await OpenFolderAsync() is { } path) target.Text = path;
                })));
                form.Children.Add(keepBoth);
                form.Children.Add(Message("Existing names stop the batch by default. No overwrite or folder merge."));
                if (moving) form.Children.Add(Message("Move removes the originals. Across volumes they are removed only after verification."));
                break;
            case "Rename":
            case "New folder":
                form.Children.Add(name);
                form.Children.Add(Message("Enter a single Windows name, including the extension for files. Existing names are never replaced."));
                break;
            case "Recycle":
                form.Children.Add(Message("Send all selected items, including hidden folder contents, to the Windows Recycle Bin? Local fixed drives only. Cancel if Windows offers permanent removal."));
                form.Children.Add(reviewed);
                break;
            case "Open in Windows":
                form.Children.Add(Message("This may run programs or scripts using your Windows defaults. Only open trusted files."));
                break;
        }
        var dialog = new ContentDialog
        {
            Title = label, Content = new ScrollViewer { Content = form }, CloseButtonText = "Cancel",
            PrimaryButtonText = label, IsPrimaryButtonEnabled = action != "Recycle"
        };
        reviewed.Click += (_, _) => dialog.IsPrimaryButtonEnabled = reviewed.IsChecked == true;
        if (await Dialog(dialog) != ContentDialogResult.Primary) return;
        var destination = target.Text.Trim().Trim('"');
        var detail = paths.Length == 0 ? pane.Location : string.Join(Environment.NewLine, paths.Take(100));
        if (paths.Length > 100) detail += $"\n… and {paths.Length - 100:N0} more";
        if (label is "Move" or "Copy") detail += $"\n→ {destination}";
        if (label is "New folder" or "Rename") detail += $"\n→ {name.Text}";
        try
        {
            var outcome = await RunWork(new
            {
                op = "start", action, side = pane.Side, revision, paths, destination,
                name = name.Text, confirmed = true, moving, reviewed = reviewed.IsChecked == true, keepBoth = keepBoth.IsChecked == true
            }, label, detail);
            if (action == "Paste" && moving) { held = []; clipboardSummary.Text = ""; }
            if (action != "Open in Windows" && outcome.TryGetProperty("targets", out var targets))
            {
                var pathsToMark = targets.EnumerateArray().Select(p => p.GetString()!).ToArray();
                foreach (var p in panes)
                {
                    if (pathsToMark.Length is > 0 and <= 64 &&
                        string.Equals(p.Location, Path.GetDirectoryName(pathsToMark[0]), StringComparison.OrdinalIgnoreCase))
                        await GuardAsync(() => ReadPane(p, "browse", p.Location, 0, p.Cursor, false, highlights: pathsToMark));
                    else await GuardAsync(() => Refresh(p));
                }
            }
            Notify($"{label} completed.", InfoBarSeverity.Success);
        }
        catch
        {
            if (action != "Open in Windows")
                foreach (var p in panes) await GuardAsync(() => Refresh(p));
            throw;
        }
    }

    private void Log(string label, string detail)
    {
        noActivity.Visibility = Visibility.Collapsed;
        activity.Items.Insert(0, new StackPanel
        {
            Margin = new Thickness(0, 8, 0, 8), Spacing = 6,
            Children = { CmdFlex(Label(label), Caption($"{DateTime.Now:T}")), Message(detail) },
        });
        if (activity.Items.Count > 100) activity.Items.RemoveAt(100);
    }

    private async Task<JsonElement> RunWork(object request, string label, string detail)
    {
        if (working) throw new InvalidOperationException("Another operation is running.");
        working = true;
        jobPanel.Visibility = Visibility.Visible;
        jobProgress.IsIndeterminate = true;
        jobStatus.Text = $"{label}…";
        try
        {
            await CallAsync(request);
            while (true)
            {
                var result = await CallAsync(new { op = "poll" });
                if (result.GetProperty("finished").GetBoolean())
                {
                    Log($"{label} completed", detail);
                    return result;
                }
                var stats = result.GetProperty("stats");
                long size = stats.GetProperty("size").GetInt64();
                jobProgress.IsIndeterminate = size == 0;
                if (size > 0) jobProgress.Value = stats.GetProperty("current").GetInt64() * 100.0 / size;
                jobStatus.Text = $"{stats.GetProperty("done")} / {stats.GetProperty("total")}  ·  {stats.GetProperty("label")}";
                if (label == "Search") searchStatus.Text = $"{stats.GetProperty("scanned")} visited · {stats.GetProperty("label")}";
                await Task.Delay(160);
            }
        }
        catch (Exception error)
        {
            Log($"{label} stopped", $"{error.Message}\n{detail}");
            if (label == "Search") searchStatus.Text = error.Message;
            throw;
        }
        finally
        {
            working = false;
            jobPanel.Visibility = Visibility.Collapsed;
        }
    }

    private async Task CancelWork()
    {
        if (!working) return;
        await CallAsync(new { op = "cancel" });
        Notify("Stopping at the next safe point. Completed items are kept.");
    }

    private async Task PreviewSelected()
    {
        var pane = Source;
        var entries = await RequireSelection(pane);
        if (entries.Length != 1) throw new InvalidOperationException("Select exactly one item to preview.");
        await Preview(pane, entries[0]);
    }

    private async Task Preview(Pane pane, Entry item)
    {
        pane.Progress.Visibility = Visibility.Visible;
        try
        {
            var preview = await CallAsync(new { op = "preview", side = pane.Side, revision = pane.Revision, paths = new[] { item.Path } });
            var panel = new StackPanel { Spacing = 10 };
            var limited = preview.GetProperty("limited").GetBoolean() ? " · Sample only" : "";
            panel.Children.Add(Caption($"{preview.GetProperty("kind")}{limited}"));
            if (preview.TryGetProperty("png", out var png))
            {
                using var stream = new InMemoryRandomAccessStream();
                using var writer = new DataWriter(stream);
                writer.WriteBytes(Convert.FromBase64String(png.GetString()!));
                await writer.StoreAsync();
                writer.DetachStream();
                stream.Seek(0);
                var bitmap = new BitmapImage();
                await bitmap.SetSourceAsync(stream);
                panel.Children.Add(new Image { Source = bitmap, MaxHeight = 400, Stretch = Stretch.Uniform });
            }
            else
            {
                var text = preview.GetProperty("text").GetString()!;
                var block = Message(text.Length == 0 ? "(Empty)" : text);
                block.FontFamily = new FontFamily("Consolas");
                panel.Children.Add(new ScrollViewer { Content = block, MaxHeight = 360 });
                if (text.Length != 0) panel.Children.Add(ActionButton("Copy sample", () => { ToClipboard(text); return Task.CompletedTask; }));
            }
            await Dialog(new ContentDialog { Title = item.Name, Content = panel, CloseButtonText = "Close" });
        }
        finally { pane.Progress.Visibility = Visibility.Collapsed; }
    }

    private async Task TogglePlace(string path)
    {
        var data = await CallAsync(new { op = "places", toggle = path });
        bool pinned = data.GetProperty("favorites").EnumerateArray().Any(x => x.GetString() == path);
        Notify(pinned ? "Folder pinned." : "Folder unpinned.");
    }

    private async Task ShowPlaces()
    {
        var pane = Source;
        var data = await CallAsync(new { op = "places" });
        var list = new ListView { MaxHeight = 380 };
        var pins = data.GetProperty("favorites").EnumerateArray().Select(x => x.GetString()!).ToArray();
        foreach (var path in pins.Concat(data.GetProperty("drives").EnumerateArray().Select(x => x.GetString()!)).Distinct())
            list.Items.Add(path);
        AutomationProperties.SetName(list, "Pinned folders and drives");
        var dialog = new ContentDialog
        {
            Title = $"Places · {pane.Title} pane", Content = list, PrimaryButtonText = "Go",
            SecondaryButtonText = "Unpin", CloseButtonText = "Cancel", IsPrimaryButtonEnabled = false, IsSecondaryButtonEnabled = false,
        };
        list.SelectionChanged += (_, _) =>
        {
            dialog.IsPrimaryButtonEnabled = list.SelectedItem != null;
            dialog.IsSecondaryButtonEnabled = list.SelectedItem is string path && pins.Contains(path);
        };
        var choice = await Dialog(dialog);
        if (list.SelectedItem is not string selected) return;
        if (choice == ContentDialogResult.Primary) await Navigate(pane, selected);
        if (choice == ContentDialogResult.Secondary) await TogglePlace(selected);
    }

    private Task OpenSearch()
    {
        searchRoot.Text = Source.Location;
        searchHidden.IsChecked = Source.Hidden.IsChecked;
        GoTo(1);
        searchTerm.Focus(FocusState.Programmatic);
        return Task.CompletedTask;
    }

    private void BuildSearch()
    {
        var grid = new Grid { RowSpacing = 10 };
        AutomationProperties.SetName(searchTerm, "Name contains");
        AutomationProperties.SetName(searchKind, "Item type");
        AutomationProperties.SetName(hits, "Found files and folders");
        hits.KeyDown += async (_, e) =>
        {
            if (e.Key != VirtualKey.Enter) return;
            e.Handled = true;
            await GuardAsync(() => ShowHit(active));
        };
        searchTerm.KeyDown += async (_, e) =>
        {
            if (e.Key != Windows.System.VirtualKey.Enter) return;
            e.Handled = true;
            await GuardAsync(Search);
        };
        var browse = CmdIcon(new(), "\uE8B7", "Choose search folder", async () =>
        {
            if (await OpenFolderAsync() is { } path) searchRoot.Text = path;
        });
        browse.VerticalAlignment = VerticalAlignment.Bottom;
        CmdRow(grid, RustyUi.Pair(CmdFlex(searchRoot, browse), searchTerm, 560, 1.3));
        searchStatus.Margin = new Thickness(6, 8, 0, 0);
        CmdRow(grid, RustyUi.Toolbar(searchKind, searchChildren, searchHidden, searchStatus));
        searchEmpty.Child = RustyUi.Empty("\uE721", "Find a file or folder", "Enter part of a name and press Enter. Open a match in either pane.");
        hitBack.IsEnabled = hitForward.IsEnabled = false;
        hitBack.Visibility = hitForward.Visibility = Visibility.Collapsed;
        var results = Card(new Grid { Children = { hits, searchEmpty } });
        results.Padding = new Thickness(8);
        CmdRow(grid, results, true);
        CmdRow(grid, CmdFlex(RustyUi.Toolbar(ActionButton("Show in left pane", () => ShowHit(0)), ActionButton("Show in right pane", () => ShowHit(1))),
            CmdIcon(hitBack, "\uE76B", "Previous results", () => Results(hitPage - 1)),
            CmdIcon(hitForward, "\uE76C", "More results", () => Results(hitPage + 1))));
        AddPage("Find files", "\uE721", CmdViewport(grid, width => width < 560 ? 472 : 340), () =>
        {
            if (searchRoot.Text.Length == 0) searchRoot.Text = Source.Location;
            return Task.CompletedTask;
        }, RustyUi.Toolbar(ActionButton("Search", Search, true), ActionButton("Stop", CancelWork)));
    }

    private async Task Search()
    {
        if (working) throw new InvalidOperationException("An operation is already running.");
        hits.Items.Clear();
        hits.Header = null;
        searchEmpty.Visibility = Visibility.Visible;
        searchEmpty.Child = new ProgressRing { IsActive = true };
        hitBack.IsEnabled = hitForward.IsEnabled = false;
        hitBack.Visibility = hitForward.Visibility = Visibility.Collapsed;
        searchStatus.Text = "Searching…";
        try
        {
            var result = await RunWork(new
            {
                op = "start", action = "Search", root = searchRoot.Text, term = searchTerm.Text,
                kind = searchKind.SelectedItem?.ToString(), recursive = searchChildren.IsChecked == true, hidden = searchHidden.IsChecked == true
            }, "Search", $"{searchTerm.Text} · {searchRoot.Text}");
            RenderResults(result);
        }
        catch
        {
            searchEmpty.Child = RustyUi.Empty("\uE721", "Search stopped", "Review the search folder and name, then try again.");
            throw;
        }
    }

    private async Task Results(int page) => RenderResults(await CallAsync(new { op = "results", page }));

    private void RenderResults(JsonElement result)
    {
        hits.Items.Clear();
        searchStatus.Text = Pager(result, hitBack, hitForward);
        hitPage = result.GetProperty("page").GetInt32();
        foreach (var item in result.GetProperty("rows").EnumerateArray())
        {
            var row = FileRow(item, true);
            row.DoubleTapped += async (_, _) => { hits.SelectedItem = row; await GuardAsync(() => ShowHit(active)); };
            hits.Items.Add(row);
        }
        hits.Header = hits.Items.Count == 0 ? null : FileColumns();
        searchEmpty.Child = hits.Items.Count == 0
            ? RustyUi.Empty("\uE721", "No matches", "Try a shorter name, include subfolders or change the item type.")
            : null;
        searchEmpty.Visibility = ShowIf(hits.Items.Count == 0);
    }

    private async Task ShowHit(int side)
    {
        if (hits.SelectedItem is not ListViewItem { Tag: Entry item }) throw new InvalidOperationException("Choose a result first.");
        var pane = panes[side];
        var parent = Path.GetDirectoryName(item.Path) ?? throw new IOException("Missing result folder.");
        await ReadPane(pane, "browse", parent, 0, null, false, highlights: [item.Path]);
        ActivatePane(pane);
        GoTo(0);
    }

    partial void OnPreviewClosed()
    {
        foreach (var pane in panes) pane.Delay.Stop();
    }
}

using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using System.Text.Json;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;
using Windows.UI.Core;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Entry(string Path, string Name, bool Folder, bool Blocked, long Bytes, int Index);

    private sealed class Pane(int side)
    {
        public int Side { get; } = side;
        public int Position { get; set; } = side;
        public string Title => Position == 0 ? "Left" : "Right";
        public readonly TabView Tabs = new() { Height = 46, CanDragTabs = false, CanReorderTabs = false };
        public TabViewItem? CurrentTab;
        public string Location = "";
        public string? Parent;
        public long Revision;
        public int Page;
        public int OtherCount, OtherFolders, SelectionVersion;
        public int? Anchor;
        public decimal OtherBytes;
        public bool ReplaceSelection;
        public int Cursor = -1;
        public readonly List<string> History = [];
        public bool Loading;
        public readonly TextBlock Header = Heading("");
        public readonly TextBox Address = new() { PlaceholderText = "Absolute folder or file path" };
        public readonly BreadcrumbBar Breadcrumbs = new();
        public readonly Grid AddressPanel = new() { Visibility = Visibility.Collapsed };
        public readonly Grid BreadcrumbPanel = new();
        public string[] Parents = [];
        public readonly TextBox Filter = new() { PlaceholderText = "Filter names" };
        public readonly ComboBox Sort = new() { ItemsSource = new[] { "Name", "Size", "Date", "Type" }, SelectedIndex = 0, MinWidth = 90 };
        public readonly CheckBox Hidden = new() { Content = "Hidden", MinWidth = 0 };
        public readonly ListView List = new() { SelectionMode = ListViewSelectionMode.Extended };
        public readonly Border Empty = new() { Child = RustyUi.Empty("\uE8B7", "Choose a folder", "Browse or drop a folder here.") };
        public readonly TextBlock Status = Caption("");
        public readonly TextBlock Selection = Caption("");
        public readonly ProgressBar Progress = new() { Visibility = Visibility.Collapsed, IsIndeterminate = true };
        public readonly DispatcherTimer Delay = new() { Interval = TimeSpan.FromMilliseconds(250) };
        public readonly Button Back = new(), Forward = new(), Up = new(), Order = new(), Prev = new(), Next = new();
        public bool Descending;
        public Entry[] Selected => List.SelectedItems.Cast<ListViewItem>().Select(item => (Entry)item.Tag).ToArray();
        public int[] PageSelection => Selected.Select(x => x.Index).ToArray();
    }

    private readonly Pane[] panes = [new(0), new(1)];
    private int active;
    private Pane Source => panes[active];
    private Pane Other => panes[1 - active];
    private readonly TextBlock direction = Caption("");
    private readonly TextBlock clipboardSummary = Caption("");
    private readonly Grid views = new() { ColumnSpacing = 12, RowSpacing = 12 };
    private bool stackedPanes;

    private void BuildPages()
    {
        ReceivePathsAsync = async inputs =>
        {
            var pane = Source;
            await BrowseInputs(pane, inputs, true);
            GoTo(0);
            ActivatePane(pane);
        };
        CanClosePreviewAsync = () =>
        {
            if (working) Notify("Wait for the operation to finish or cancel it before closing.", InfoBarSeverity.Warning);
            return Task.FromResult(!working);
        };
        var explorer = new Grid { RowSpacing = 8 };
        foreach (var pane in panes)
        {
            views.ColumnDefinitions.Add(new ColumnDefinition());
            views.RowDefinitions.Add(new RowDefinition());
            var card = BuildPane(pane);
            views.Children.Add(card);
        }
        FitPanes(false);
        var actions = RustyUi.Toolbar(
            ActionButton("Copy  F5", () => Review("Copy"), true),
            ActionButton("Move  F6", () => Review("Move")),
            ActionButton("New folder", () => Review("New folder")),
            ActionButton("Rename", () => Review("Rename")),
            ActionButton("Recycle", () => Review("Recycle")),
            ActionButton("Preview", PreviewSelected),
            ActionButton("Paste", () => Review("Paste")),
            ActionButton("Show in Explorer", () => SendToShell(true)));
        foreach (var button in actions.Children.OfType<Button>()) button.Padding = new Thickness(9, 5, 9, 5);
        CmdRow(explorer, views, true);
        CmdRow(explorer, CmdFlex(direction, clipboardSummary));
        CmdRow(explorer, actions);
        var job = CmdFlex(jobStatus, ActionButton("Cancel operation", CancelWork));
        jobPanel.Children.Add(job);
        jobPanel.Children.Add(jobProgress);
        CmdRow(explorer, jobPanel);
        ActivatePane(Source);
        var workspace = CmdViewport(explorer, width =>
        {
            bool stacked = width < 680;
            if (stacked != stackedPanes) FitPanes(stacked);
            return stacked ? 850 : 426;
        });
        AddPage("Files", "\uE8B7", workspace, OpenPanes, RustyUi.Toolbar(
            ActionButton("Places", ShowPlaces),
            ActionButton("Swap", Swap),
            ActionButton("Find", OpenSearch)));
        BuildSearch();
        AutomationProperties.SetName(activity, "Recent file operations");
        AddPage("Activity", "\uE81C", Card(new Grid { Children = { activity, noActivity } }), null, ActionButton("Clear", () =>
        {
            activity.Items.Clear();
            noActivity.Visibility = Visibility.Visible;
            return Task.CompletedTask;
        }));
        BuildPlaces();
        Root.PreviewKeyDown += HandleFileKey;
    }

    private static ScrollViewer CmdViewport(FrameworkElement content, Func<double, double> minimum)
    {
        content.Height = minimum(900);
        var scroll = new ScrollViewer { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        scroll.SizeChanged += (_, e) => content.Height = Math.Max(e.NewSize.Height, minimum(e.NewSize.Width));
        return scroll;
    }

    private void FitPanes(bool stacked)
    {
        stackedPanes = stacked;
        foreach (var pane in panes)
        {
            var card = (Border)views.Children[pane.Side];
            Grid.SetColumn(card, stacked ? 0 : pane.Position);
            Grid.SetColumnSpan(card, stacked ? 2 : 1);
            Grid.SetRow(card, stacked ? pane.Position : 0);
            Grid.SetRowSpan(card, stacked ? 1 : 2);
        }
    }

    private static StackPanel CmdLine(params UIElement[] items)
    {
        var line = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6, VerticalAlignment = VerticalAlignment.Center };
        foreach (var item in items) line.Children.Add(item);
        return line;
    }

    private static Grid CmdFlex(FrameworkElement first, params FrameworkElement[] rest)
    {
        var grid = new Grid { ColumnSpacing = 6 };
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.Children.Add(first);
        foreach (var item in rest)
        {
            Grid.SetColumn(item, grid.ColumnDefinitions.Count);
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            grid.Children.Add(item);
        }
        return grid;
    }

    private static void CmdRow(Grid grid, FrameworkElement child, bool fill = false)
    {
        Grid.SetRow(child, grid.RowDefinitions.Count);
        grid.RowDefinitions.Add(new RowDefinition { Height = fill ? new GridLength(1, GridUnitType.Star) : GridLength.Auto });
        grid.Children.Add(child);
    }

    private Button CmdIcon(Button button, string glyph, string label, Func<Task> action)
    {
        button.Content = new FontIcon { Glyph = glyph, FontSize = 14 };
        button.Style = StyleFor("SubtleButtonStyle");
        button.Padding = new Thickness(5);
        button.MinWidth = 0;
        button.Width = 30;
        button.Height = 32;
        AutomationProperties.SetName(button, label);
        ToolTipService.SetToolTip(button, label);
        button.Click += async (_, _) => await GuardAsync(action);
        return button;
    }

    private Border BuildPane(Pane pane)
    {
        var body = new Grid { RowSpacing = 5, AllowDrop = true };
        body.GotFocus += (_, _) => ActivatePane(pane);
        body.AddHandler(UIElement.PointerPressedEvent, new PointerEventHandler((_, _) => ActivatePane(pane)), true);
        body.DragOver += (_, e) =>
        {
            if (e.DataView.Contains(StandardDataFormats.StorageItems))
            {
                e.AcceptedOperation = DataPackageOperation.Copy;
                e.DragUIOverride.Caption = $"Browse in {pane.Title.ToLowerInvariant()} pane";
                e.Handled = true;
            }
        };
        body.Drop += async (_, e) =>
        {
            if (!e.DataView.Contains(StandardDataFormats.StorageItems)) return;
            e.Handled = true;
            var deferral = e.GetDeferral();
            try
            {
                await GuardAsync(async () =>
                {
                    var items = await e.DataView.GetStorageItemsAsync();
                    ActivatePane(pane);
                    await BrowseInputs(pane, items.Select(i => i.Path).ToArray());
                });
            }
            finally { deferral.Complete(); }
        };
        ConfigureTabs(pane);
        pane.Header.FontSize = 14;
        pane.Header.Margin = new Thickness(4, 0, 10, 0);
        pane.Tabs.TabStripHeader = pane.Header;
        pane.Tabs.TabStripFooter = CmdIcon(new(), "\uE734", "Pin or unpin folder", () => TogglePlace(pane.Location));
        CmdRow(body, pane.Tabs);
        var navigation = CmdLine(
            CmdIcon(pane.Back, "\uE72B", "Back", () => Jump(pane, -1)),
            CmdIcon(pane.Forward, "\uE72A", "Forward", () => Jump(pane, 1)),
            CmdIcon(pane.Up, "\uE74A", "Parent folder", () => Up(pane)));
        var shortcuts = CmdLine(
            CmdIcon(new(), "\uE70F", "Edit address (Ctrl+L)", () =>
            {
                EditAddress(pane);
                return Task.CompletedTask;
            }),
            CmdIcon(new(), "\uE72C", "Refresh (Ctrl+R)", () => Refresh(pane)),
            CmdIcon(new(), "\uE8B7", "Choose folder", async () =>
            {
                if (await OpenFolderAsync() is { } path) await Navigate(pane, path);
            }));
        navigation.Spacing = shortcuts.Spacing = 0;
        var pathBar = Row(navigation, pane.Breadcrumbs, shortcuts);
        pathBar.ColumnSpacing = 2;
        pane.BreadcrumbPanel.Children.Add(pathBar);
        NamePane(pane);
        pane.Address.KeyDown += async (_, e) =>
        {
            if (e.Key == VirtualKey.Enter)
            {
                e.Handled = true;
                await GuardAsync(() => Navigate(pane, pane.Address.Text.Trim().Trim('"')));
            }
            else if (e.Key == VirtualKey.Escape)
            {
                pane.Address.Text = pane.Location;
                ShowAddress(pane, false);
                pane.List.Focus(FocusState.Keyboard);
                e.Handled = true;
            }
        };
        pane.AddressPanel.Children.Add(CmdFlex(pane.Address, CmdIcon(new(), "\uE72A", "Go to path", () => Navigate(pane, pane.Address.Text.Trim().Trim('"')))));
        pane.Breadcrumbs.ItemClicked += async (_, args) =>
        {
            if ((uint)args.Index < (uint)pane.Parents.Length)
                await GuardAsync(() => Navigate(pane, pane.Parents[args.Index]));
        };
        CmdRow(body, new Grid { Children = { pane.BreadcrumbPanel, pane.AddressPanel } });
        CmdRow(body, CmdFlex(pane.Filter, pane.Sort, CmdIcon(pane.Order, "\uE74A", "Reverse sort", async () =>
        {
            pane.Descending = !pane.Descending;
            ((FontIcon)pane.Order.Content).Glyph = pane.Descending ? "\uE74B" : "\uE74A";
            await Arrange(pane);
        }), pane.Hidden));
        pane.Delay.Tick += async (_, _) =>
        {
            pane.Delay.Stop();
            if (pane.Loading) pane.Delay.Start();
            else await GuardAsync(() => Arrange(pane));
        };
        pane.Filter.TextChanged += (_, _) =>
        {
            if (!pane.Loading)
            {
                pane.Delay.Stop();
                pane.Delay.Start();
            }
        };
        pane.Sort.SelectionChanged += async (_, _) => await GuardAsync(() => Arrange(pane));
        pane.Hidden.Click += async (_, _) => await GuardAsync(() => Arrange(pane));
        pane.List.SelectionChanged += async (_, e) =>
        {
            if (pane.Loading) return;
            pane.SelectionVersion++;
            if (e.AddedItems.Count > 0 && e.AddedItems[^1] is ListViewItem { Tag: Entry end })
            {
                bool shift = Down(VirtualKey.Shift), ctrl = Down(VirtualKey.Control);
                if (shift && pane.Anchor is int start && !pane.List.Items.Cast<ListViewItem>().Any(r => ((Entry)r.Tag).Index == start))
                {
                    await GuardAsync(() => Arrange(pane, pane.Page, range: [start, end.Index], appendRange: ctrl));
                    return;
                }
                if (!shift || pane.Anchor == null) pane.Anchor = end.Index;
                if (!ctrl) ClearOtherMarks(pane);
            }
            SelectionChanged(pane);
        };
        pane.Empty.VerticalAlignment = VerticalAlignment.Center;
        pane.Empty.IsHitTestVisible = false;
        pane.Progress.VerticalAlignment = VerticalAlignment.Top;
        CmdRow(body, new Grid { Children = { pane.List, pane.Empty, pane.Progress } }, true);
        var summary = new StackPanel { Spacing = 2, Children = { pane.Status, pane.Selection } };
        var marks = CmdLine(
            CmdIcon(new(), "\uE8B3", "Select all filtered items across pages (Ctrl+A)", () => Arrange(pane, pane.Page, "all")),
            CmdIcon(new(), "\uE894", "Clear selection across all pages", () => Arrange(pane, pane.Page, "clear")),
            CmdIcon(pane.Prev, "\uE76B", "Previous page", () => Arrange(pane, pane.Page - 1)),
            CmdIcon(pane.Next, "\uE76C", "Next page", () => Arrange(pane, pane.Page + 1)));
        marks.Spacing = 0;
        CmdRow(body, CmdFlex(summary, marks));
        var card = Card(body);
        pane.List.GotFocus += (_, _) => ActivatePane(pane);
        card.Padding = new Thickness(10);
        return card;
    }

    private async Task OpenPanes()
    {
        var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        if (panes[0].Revision == 0) await GuardAsync(() => Navigate(panes[0], home));
        if (panes[1].Revision == 0) await GuardAsync(() => Navigate(panes[1], Path.GetPathRoot(home) ?? home));
    }

    private Task Jump(Pane pane, int delta)
    {
        int index = pane.Cursor + delta;
        return index >= 0 && index < pane.History.Count ? Navigate(pane, pane.History[index], index) : Task.CompletedTask;
    }

    private Task Up(Pane p) => p.Parent == null ? Task.CompletedTask : Navigate(p, p.Parent);
    private Task Refresh(Pane p) => p.Revision == 0 ? Task.CompletedTask : Navigate(p, p.Location, p.Cursor, true);
    private Task Arrange(Pane p, int page = 0, string? marks = null, int[]? range = null,
        bool appendRange = false, object? walk = null) => p.Revision == 0 ? Task.CompletedTask :
        ReadPane(p, "arrange", p.Location, page, p.Cursor, true, marks: marks, range: range, appendRange: appendRange, walk: walk);
    private Task Navigate(Pane p, string path, int? jump = null, bool refresh = false) => ReadPane(p, "browse", path, refresh ? p.Page : 0, jump, refresh);

    private async Task ReadPane(Pane pane, string op, string path, int page, int? jump, bool preserveFilter,
        TabViewItem? nextTab = null, string[]? highlights = null, string? marks = null, int[]? range = null,
        bool appendRange = false, object? walk = null)
    {
        if (pane.Loading) return;
        var restored = nextTab?.Tag as FolderTab;
        bool restoreFocus = walk != null || range != null || pane.List.FocusState != FocusState.Unfocused ||
            FocusManager.GetFocusedElement(Root.XamlRoot) is ListViewItem focused && pane.List.Items.Contains(focused);
        ListViewItem? focus = null;
        pane.Loading = true;
        pane.Tabs.IsEnabled = false;
        pane.Delay.Stop();
        pane.Progress.Visibility = Visibility.Visible;
        pane.List.IsEnabled = pane.Sort.IsEnabled = pane.Hidden.IsEnabled = false;
        pane.Filter.IsReadOnly = true;
        try
        {
            var data = await CallAsync(new
            {
                op, side = pane.Side, revision = pane.Revision, path, page = Math.Max(0, page),
                sort = restored?.Sort ?? pane.Sort.SelectedItem?.ToString(), descending = restored?.Descending ?? pane.Descending,
                hidden = restored?.Hidden ?? pane.Hidden.IsChecked == true,
                filter = restored?.Filter ?? (preserveFilter ? pane.Filter.Text : ""), highlights,
                pageSelection = op == "arrange" ? pane.PageSelection : null, fromPage = pane.Page,
                replaceSelection = pane.ReplaceSelection, marks, range, appendRange, walk,
                anchor = op == "arrange" ? pane.Anchor : null
            });
            pane.Location = data.GetProperty("path").GetString()!;
            pane.Address.Text = pane.Location;
            if (op == "browse") RefreshBreadcrumbs(pane);
            pane.Parent = data.GetProperty("parent").GetString();
            pane.Revision = data.GetProperty("revision").GetInt64();
            pane.Page = data.GetProperty("page").GetInt32();
            pane.OtherCount = data.GetProperty("otherCount").GetInt32();
            pane.OtherFolders = data.GetProperty("otherFolders").GetInt32();
            pane.OtherBytes = decimal.Parse(data.GetProperty("otherBytes").GetString()!, System.Globalization.CultureInfo.InvariantCulture);
            pane.ReplaceSelection = false;
            pane.Anchor = data.GetProperty("anchor").ValueKind == JsonValueKind.Number ? data.GetProperty("anchor").GetInt32() : null;
            int? cursor = data.GetProperty("focus").ValueKind == JsonValueKind.Number ? data.GetProperty("focus").GetInt32() : null;
            pane.SelectionVersion++;
            pane.Hidden.IsChecked = data.GetProperty("hidden").GetBoolean();
            if (restored != null)
            {
                pane.CurrentTab = nextTab;
                pane.History.Clear();
                pane.History.AddRange(restored.History);
                pane.Cursor = restored.Cursor;
                pane.Sort.SelectedItem = restored.Sort;
                pane.Descending = restored.Descending;
                ((FontIcon)pane.Order.Content).Glyph = pane.Descending ? "\uE74B" : "\uE74A";
                pane.Filter.Text = restored.Filter;
            }
            else if (jump.HasValue) pane.Cursor = jump.Value;
            else if (pane.Cursor < 0 || pane.History[pane.Cursor] != pane.Location)
            {
                pane.History.RemoveRange(pane.Cursor + 1, pane.History.Count - pane.Cursor - 1);
                pane.History.Add(pane.Location);
                if (pane.History.Count > 64) pane.History.RemoveAt(0);
                pane.Cursor = pane.History.Count - 1;
            }
            if (restored == null && !preserveFilter) pane.Filter.Text = "";
            SaveTab(pane);
            pane.Back.IsEnabled = pane.Cursor > 0;
            pane.Forward.IsEnabled = pane.Cursor < pane.History.Count - 1;
            pane.Up.IsEnabled = pane.Parent != null;
            pane.List.Items.Clear();
            foreach (var item in data.GetProperty("rows").EnumerateArray())
            {
                var row = FileRow(item);
                row.DoubleTapped += async (_, e) =>
                {
                    e.Handled = true;
                    ActivatePane(pane);
                    pane.List.SelectedItem = row;
                    await GuardAsync(() => OpenEntry(pane, (Entry)row.Tag));
                };
                row.ContextFlyout = FileMenu(pane, row);
                pane.List.Items.Add(row);
                if (item.GetProperty("selected").GetBoolean()) pane.List.SelectedItems.Add(row);
                if (cursor == ((Entry)row.Tag).Index) focus = row;
            }
            focus ??= pane.List.SelectedItem as ListViewItem;
            if (focus != null) pane.List.ScrollIntoView(focus);
            pane.List.Header = pane.List.Items.Count == 0 ? null : FileColumns();
            pane.Empty.Visibility = ShowIf(pane.List.Items.Count == 0);
            if (pane.List.Items.Count == 0)
                pane.Empty.Child = pane.Filter.Text.Length == 0
                    ? RustyUi.Empty("\uE8B7", "No visible items", "Try showing hidden files or create a folder with F7.")
                    : RustyUi.Empty("\uE721", "No matching names", "Clear the name filter to see the rest of this folder.");
            pane.Status.Text = Pager(data, pane.Prev, pane.Next);
            if (data.GetProperty("free").GetString() is { } free) pane.Status.Text += $" · {free} free";
            ToolTipService.SetToolTip(pane.Status, pane.Status.Text);
            SelectionChanged(pane);
            ActivatePane(Source);
        }
        finally
        {
            pane.Tabs.IsEnabled = true;
            pane.Progress.Visibility = Visibility.Collapsed;
            pane.List.IsEnabled = pane.Sort.IsEnabled = pane.Hidden.IsEnabled = true;
            pane.Filter.IsReadOnly = false;
            pane.Loading = false;
            if (restoreFocus && !hostClosing && !hostDialog && hostIndex == 0 && pane == Source)
            {
                pane.List.UpdateLayout();
                if (focus == null || !focus.Focus(FocusState.Keyboard)) pane.List.Focus(FocusState.Keyboard);
            }
        }
    }

    private static string Pager(JsonElement data, Button prev, Button next)
    {
        int page = data.GetProperty("page").GetInt32() + 1;
        int pages = data.GetProperty("pages").GetInt32();
        prev.IsEnabled = page > 1;
        next.IsEnabled = page < pages;
        prev.Visibility = next.Visibility = ShowIf(pages > 1);
        int skipped = data.GetProperty("skipped").GetInt32();
        var status = $"{data.GetProperty("count").GetInt32():N0} items";
        if (pages > 1) status += $" · {page}/{pages}";
        if (skipped > 0) status += $" · {skipped} skipped";
        if (data.GetProperty("limited").GetBoolean()) status += " · Limit reached";
        return status;
    }

    private static Entry ReadEntry(JsonElement data) => new(data.GetProperty("path").GetString()!, data.GetProperty("name").GetString()!,
        data.GetProperty("dir").GetBoolean(), data.GetProperty("blocked").GetBoolean(), data.GetProperty("bytes").GetInt64(),
        data.TryGetProperty("index", out var index) ? index.GetInt32() : -1);

    private static Grid FileColumns(Entry? entry = null, string modified = "", string detail = "", bool fullPath = false)
    {
        bool header = entry == null;
        var name = RustyUi.Cell(entry?.Name ?? "Name", muted: header);
        var secondary = Caption(fullPath ? entry?.Path ?? "" : modified);
        var content = new StackPanel { Margin = new Thickness(26, 0, 0, 0), Children = { name, secondary } };
        var icon = new FontIcon
        {
            Glyph = entry == null ? "" : entry.Blocked ? "\uE72E" : entry.Folder ? "\uE8B7" : "\uE8A5",
            FontSize = 16, HorizontalAlignment = HorizontalAlignment.Left
        };
        var date = RustyUi.Cell(header ? "Modified" : modified, muted: true);
        var size = RustyUi.Cell(header ? "Size / type" : detail, numeric: true, muted: header || entry?.Folder == true);
        var row = RustyUi.Cells((new Grid { Children = { icon, content } }, 2.6), (date, 1.7), (size, 1.1));
        row.Padding = new Thickness(6, 4, 10, 4);
        void Fit(double width)
        {
            bool compact = width < 440;
            date.Visibility = ShowIf(!compact);
            row.ColumnDefinitions[1].Width = compact ? new GridLength(0) : new GridLength(1.7, GridUnitType.Star);
            secondary.Visibility = ShowIf(!header && (compact || fullPath));
        }
        Fit(0);
        row.SizeChanged += (_, e) => Fit(e.NewSize.Width);
        return row;
    }

    private static ListViewItem FileRow(JsonElement data, bool fullPath = false)
    {
        var entry = ReadEntry(data);
        string modified = data.GetProperty("modified").GetString()!;
        string detail = data.GetProperty("detail").GetString()!;
        var item = new ListViewItem
        {
            Tag = entry, Style = StyleFor("ResultItem"), Padding = new Thickness(0),
            Content = FileColumns(entry, modified, detail, fullPath)
        };
        AutomationProperties.SetName(item, $"{(fullPath ? entry.Path : entry.Name)}, {detail}, modified {modified}");
        ToolTipService.SetToolTip(item, $"{entry.Path}\n{data.GetProperty("kind").GetString()} · {detail} · {modified}");
        return item;
    }

    private void ActivatePane(Pane pane)
    {
        active = pane.Position;
        pane.Header.Text = $"●  {pane.Title}";
        Other.Header.Text = Other.Title;
        if (views.Children.Count == 2)
        {
            ((Border)views.Children[pane.Side]).BorderBrush = (Brush)Application.Current.Resources["PreviewAccent"];
            ((Border)views.Children[Other.Side]).ClearValue(Border.BorderBrushProperty);
        }
        direction.Text = $"{Source.Title} → {Other.Title}   ·   Copy or move to {Other.Location}";
        ToolTipService.SetToolTip(direction, $"Destination: {Other.Location}");
    }

    private static void SelectionChanged(Pane pane)
    {
        var rows = pane.Selected;
        int count = rows.Length + pane.OtherCount;
        string other = pane.OtherCount == 0 ? "" : $" · {pane.OtherCount:N0} on other pages";
        pane.Selection.Text = count == 0 ? "Double-click to browse or preview" :
            $"{count:N0} selected{other} · {rows.Count(x => x.Folder) + pane.OtherFolders:N0} folders · {rows.Sum(x => (decimal)x.Bytes) + pane.OtherBytes:N0} bytes in files";
        ToolTipService.SetToolTip(pane.Selection, pane.Selection.Text);
    }

    private static void ClearOtherMarks(Pane pane)
    {
        if (pane.OtherCount == 0) return;
        pane.ReplaceSelection = true;
        pane.OtherCount = pane.OtherFolders = 0;
        pane.OtherBytes = 0;
    }

    private Task Swap()
    {
        if (panes.Any(p => p.Loading || p.Revision == 0)) return Task.CompletedTask;
        var source = Source;
        (panes[0], panes[1]) = (panes[1], panes[0]);
        for (int i = 0; i < panes.Length; i++)
        {
            var pane = panes[i];
            pane.Position = i;
            NamePane(pane);
            AutomationProperties.SetName(pane.Breadcrumbs, $"{pane.Title} folder path");
        }
        FitPanes(stackedPanes);
        ActivatePane(source);
        return Task.CompletedTask;
    }

    private Task OpenEntry(Pane pane, Entry entry) => entry.Folder ? Navigate(pane, entry.Path) : Preview(pane, entry);

    private MenuFlyout FileMenu(Pane pane, ListViewItem row)
    {
        var menu = new MenuFlyout();
        menu.Opening += (_, _) =>
        {
            ActivatePane(pane);
            if (!row.IsSelected)
            {
                ClearOtherMarks(pane);
                pane.List.SelectedItem = row;
            }
        };
        void Add(string label, Func<Task> action)
        {
            var command = new MenuFlyoutItem { Text = label };
            command.Click += async (_, _) => await GuardAsync(action);
            menu.Items.Add(command);
        }
        Add("Preview", PreviewSelected);
        Add("Open in Windows…", () => Review("Open in Windows"));
        Add("Copy to other pane…", () => Review("Copy"));
        Add("Move to other pane…", () => Review("Move"));
        Add("Copy for paste", () => Stash(false));
        Add("Cut for paste", () => Stash(true));
        Add("Copy paths as text", CopyPaths);
        Add("Copy files to Windows clipboard", () => SendToShell(false));
        Add("Show in Explorer", () => SendToShell(true));
        Add("Rename…", () => Review("Rename"));
        Add("Recycle…", () => Review("Recycle"));
        return menu;
    }

    private static bool Down(VirtualKey key) =>
        InputKeyboardSource.GetKeyStateForCurrentThread(key).HasFlag(CoreVirtualKeyStates.Down);

    private async void HandleFileKey(object sender, KeyRoutedEventArgs e)
    {
        if (hostDialog || hostClosing || hostCheckingClose || hostIndex != 0) return;
        var pane = Source;
        bool ctrl = Down(VirtualKey.Control), shift = Down(VirtualKey.Shift), alt = Down(VirtualKey.Menu);
        if (ctrl && e.Key == VirtualKey.L)
        {
            EditAddress(pane);
            e.Handled = true;
            return;
        }
        var focused = FocusManager.GetFocusedElement(Root.XamlRoot);
        if (focused is TextBox or ComboBox || pane.Loading) return;
        bool inList = ReferenceEquals(focused, pane.List) || focused is ListViewItem item && pane.List.Items.Contains(item);
        if (!alt && !ctrl && inList && e.Key is VirtualKey.Up or VirtualKey.Down &&
            focused is ListViewItem { Tag: Entry current } row)
        {
            bool down = e.Key == VirtualKey.Down;
            int index = pane.List.Items.IndexOf(row);
            if (shift || (down ? index == pane.List.Items.Count - 1 && pane.Next.IsEnabled : index == 0 && pane.Prev.IsEnabled))
            {
                e.Handled = true;
                int? anchor = shift ? pane.Anchor ?? current.Index : null;
                if (shift) pane.Anchor = anchor;
                await GuardAsync(() => Arrange(pane, pane.Page, walk: new { cursor = current.Index, anchor, down }));
            }
            return;
        }
        Func<Task>? command = e.Key switch
        {
            VirtualKey.F2 => () => Review("Rename"),
            VirtualKey.F3 => PreviewSelected,
            VirtualKey.F4 when !alt => () => Review("Open in Windows"),
            VirtualKey.F5 => () => Review("Copy"),
            VirtualKey.F6 => () => Review("Move"),
            VirtualKey.F7 => () => Review("New folder"),
            VirtualKey.Delete => () => Review("Recycle"),
            VirtualKey.C when ctrl && shift => CopyPaths,
            VirtualKey.C when ctrl => () => Stash(false),
            VirtualKey.X when ctrl => () => Stash(true),
            VirtualKey.V when ctrl => () => Review("Paste"),
            VirtualKey.N when ctrl && shift => () => Review("New folder"),
            VirtualKey.T when ctrl => () => NewTab(pane),
            VirtualKey.Tab when ctrl => () => CycleTab(pane, shift ? -1 : 1),
            VirtualKey.W when ctrl => () => CloseTab(pane, pane.CurrentTab),
            VirtualKey.H when ctrl => () => { pane.Hidden.IsChecked = pane.Hidden.IsChecked != true; return Arrange(pane); },
            VirtualKey.F when ctrl && shift => OpenSearch,
            VirtualKey.R when ctrl => () => Refresh(pane),
            VirtualKey.Back => () => Up(pane),
            VirtualKey.Up when alt => () => Up(pane),
            VirtualKey.Left when alt => () => Jump(pane, -1),
            VirtualKey.Right when alt => () => Jump(pane, 1),
            VirtualKey.Enter when inList && pane.Selected.Length + pane.OtherCount == 1 => async () => await OpenEntry(pane, (await RequireSelection(pane))[0]),
            VirtualKey.A when ctrl => () => Arrange(pane, pane.Page, "all"),
            VirtualKey.PageUp when ctrl && pane.Prev.IsEnabled => () => Arrange(pane, pane.Page - 1),
            VirtualKey.PageDown when ctrl && pane.Next.IsEnabled => () => Arrange(pane, pane.Page + 1),
            VirtualKey.Escape => ClearSelection,
            _ => null
        };
        if (command != null)
        {
            e.Handled = true;
            await GuardAsync(command);
        }
        else if (ctrl && e.Key == VirtualKey.F)
        {
            pane.Filter.Focus(FocusState.Keyboard);
            pane.Filter.SelectAll();
            e.Handled = true;
        }
        else if (e.Key == VirtualKey.Tab && !shift && !ctrl && inList)
        {
            var other = Other;
            ActivatePane(other);
            other.List.Focus(FocusState.Keyboard);
            e.Handled = true;
        }
    }
}

using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using System.Text.Json;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed class Choice(JsonElement data, bool selected)
    {
        internal readonly JsonElement Data = data;
        internal bool Selected = selected;
        internal string Product => Data.TryGetProperty("app", out var app) ? app.GetString()! : "";
        internal string Key => Data.GetProperty(Product == "" ? "id" : "key").GetString()!;
        internal string Value => Product == "" ? Data.GetProperty("version").GetString() ?? "Unknown version"
            : Data.GetProperty("value").ToString();
    }

    private static TextBlock Note(string text) =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static CheckBox Agreement(string text)
    {
        var box = new CheckBox { Content = new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap } };
        AutomationProperties.SetName(box, text);
        return box;
    }

    private static Grid PlanColumns(FrameworkElement key, string value, string? reference, bool header = false)
    {
        static TextBlock Field(string text, bool muted)
        {
            var field = RustyUi.Cell(text, numeric: true, muted: muted);
            field.TextWrapping = TextWrapping.Wrap;
            field.TextTrimming = TextTrimming.None;
            field.IsTextSelectionEnabled = !muted;
            return field;
        }
        return reference == null
            ? RustyUi.Cells((key, 2.5), (Field(value, header), 1))
            : RustyUi.Cells((key, 2.1), (Field(value, header), 1.18), (Field(reference, header), 1.18));
    }

    private static Border PlanHeader(string key, string value, string? reference, bool selectable = true)
    {
        var header = RustyUi.Inset(PlanColumns(Caption(key), value, reference, true));
        header.Padding = new Thickness(selectable ? 32 : 0, 6, 0, 6);
        return header;
    }

    private static CheckBox PlanChoice(FrameworkElement content, string description)
    {
        var check = new CheckBox
        {
            Content = content, HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch, Padding = new(12, 5, 0, 5)
        };
        AutomationProperties.SetName(check, description);
        return check;
    }

    private FrameworkElement PlanPages(int count, int page, int pageSize, Func<int, Task> change)
    {
        int last = (count - 1) / pageSize;
        var previous = ActionButton("Previous", () => change(page - 1));
        var next = ActionButton("Next", () => change(page + 1));
        previous.IsEnabled = page > 0;
        next.IsEnabled = page < last;
        var range = RustyUi.Cell($"Page {page + 1:N0} of {last + 1:N0}", muted: true);
        range.Margin = new Thickness(4, 8, 4, 0);
        return RustyUi.Toolbar(previous, range, next);
    }

    private void BuildPages()
    {
        List<Choice> apps = [], prefs = [];
        Dictionary<string, string> products = [];
        Dictionary<string, Dictionary<string, string>> comparison = [];
        ulong? pcComparison = null;
        var product = new ComboBox { PlaceholderText = "Application", MinWidth = 175 };
        AutomationProperties.SetName(product, "Profile type");
        var exact = Agreement("Keep known package versions");
        var appVersions = Agreement("Keep known versions");
        var home = new StackPanel { Spacing = 12 };
        var summary = Heading("");
        summary.TextWrapping = TextWrapping.Wrap;
        var outline = new StackPanel { Spacing = 8 };
        var name = new TextBox { Header = "New file name without extension", Text = "Move plan", MaxLength = 96 };
        List<(Grid Bar, TextBlock Detail, ProgressBar Meter, Button Stop)> progress = [];
        var reviewBody = new StackPanel { Spacing = 10 };
        var backupBody = new StackPanel { Spacing = 10 };
        var activity = new StackPanel { Spacing = 8 };
        List<(string Title, string Message)> history = [];
        HashSet<string> failed = new(StringComparer.OrdinalIgnoreCase);
        var profiles = new StackPanel();
        var collectionNotes = Note("");
        var notes = new Expander
        {
            Header = "Profile notes", Visibility = Visibility.Collapsed,
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Content = new ScrollViewer { Content = collectionNotes, MaxHeight = 145 }
        };
        Dictionary<string, CheckBox> profileChoices = [];
        TextBox? currentFilter = null;
        Func<Task>? openJson = null;
        Func<bool, Task>? inventory = null;
        Action? chooseProfiles = null, showFailed = null, resetPreferences = null;
        string? savedPath = null;
        var sourceAgreement = Agreement("Accept WinGet source agreements for the next export");
        bool busy = false, dirty = false;
        int revision = 0, attempted = 0, problems = 0;
        string appStatus = "WinGet may refresh its community catalog online. Only recognized packages appear.";
        string prefStatus = "Only approved values enter the plan. Reading a profile does not modify it.";
        CanClosePreviewAsync = async () =>
        {
            if (busy) { Notify("Wait for this operation or choose Stop after current. A running installer or file replacement must finish."); return false; }
            return !dirty || await ConfirmAsync("Discard your changes?", "The current selection has not been saved as a transfer.", "Discard");
        };

        void Changed()
        {
            dirty = true;
            revision++;
            outline.Children.Clear();
            reviewBody.Children.Clear();
        }

        void SetVersions(bool keep) => exact.IsChecked = appVersions.IsChecked = keep;

        async Task<JsonElement> Request(object request)
        {
            if (busy) throw new InvalidOperationException("Please finish the current operation first.");
            busy = true;
            foreach (var (bar, detail, meter, stop) in progress)
            {
                bar.Visibility = Visibility.Visible;
                detail.Text = "Working…";
                meter.Visibility = Visibility.Collapsed;
                stop.Visibility = Visibility.Collapsed;
            }
            try
            {
                var data = await CallAsync(request);
                while (data.ValueKind == JsonValueKind.Object && data.TryGetProperty("pending", out var pending) && pending.GetBoolean())
                {
                    bool stopping = data.TryGetProperty("stopping", out var state) && state.GetBoolean();
                    int total = data.TryGetProperty("total", out var size) ? size.GetInt32() : 0;
                    int done = total > 0 ? data.GetProperty("done").GetInt32() : 0;
                    string status = stopping ? "Stopping after the current operation…" : total > 0
                        ? $"{Math.Min(done + 1, total)} of {total}  ·  {data.GetProperty("label")}" : "Waiting for the current operation…";
                    foreach (var (_, detail, meter, stop) in progress)
                    {
                        detail.Text = status;
                        meter.Visibility = ShowIf(total > 0);
                        if (total > 0) meter.Value = 100.0 * done / total;
                        stop.Visibility = ShowIf(!stopping);
                    }
                    await Task.Delay(180);
                    data = await CallAsync(new { op = "poll" });
                }
                return data;
            }
            catch (Exception error)
            {
                history.Insert(0, ($"Stopped  ·  {DateTime.Now:G}", error.Message));
                throw;
            }
            finally
            {
                busy = false;
                foreach (var (bar, _, _, _) in progress) bar.Visibility = Visibility.Collapsed;
            }
        }

        Grid Activity()
        {
            var detail = RustyUi.Cell("", muted: true);
            var meter = new ProgressBar();
            AutomationProperties.SetName(meter, "Migration progress");
            var stop = ActionButton("Stop after current", async () => await CallAsync(new { op = "cancel" }));
            var bar = Row(new ProgressRing { IsActive = true, Width = 22, Height = 22 },
                new StackPanel { Spacing = 4, Children = { detail, meter } }, stop);
            bar.Visibility = Visibility.Collapsed;
            bar.Margin = new(0, 0, 10, 10);
            progress.Add((bar, detail, meter, stop));
            return bar;
        }

        Grid WithProgress(FrameworkElement body)
        {
            var grid = new Grid();
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new RowDefinition());
            Grid.SetRow(body, 1);
            grid.Children.Add(Activity());
            grid.Children.Add(body);
            return grid;
        }

        Grid Page(StackPanel body) => WithProgress(new ScrollViewer { Content = body, Padding = new(0, 0, 10, 4) });

        async Task Profiles()
        {
            if (products.Count > 0) return;
            var data = await Request(new { op = "products" });
            products = data.EnumerateArray().ToDictionary(p => p.GetProperty("id").GetString()!, p => p.GetProperty("name").GetString()!);
            product.ItemsSource = products.Values.ToArray();
            product.SelectedIndex = 0;
            foreach (var value in data.EnumerateArray())
            {
                string id = value.GetProperty("id").GetString()!;
                var box = Agreement(products[id]);
                ToolTipService.SetToolTip(box, value.GetProperty("path").GetString() ?? products[id]);
                profileChoices[id] = box;
            }
            profiles.Children.Add(RustyUi.Tiles(profileChoices.Values, 172, 4));
        }

        string ReferenceValue(Choice item)
        {
            if (!comparison.TryGetValue(item.Product, out var reference)) return "Not compared";
            if (item.Product == "" && pcComparison.HasValue)
                return reference.TryGetValue(item.Key, out var version) ? version : "Not detected";
            if (!reference.TryGetValue(item.Key, out var current))
                return item.Product == "" ? "Not in reference" : "Currently unset";
            return current == item.Value && current != "Unknown version" ? "Matches reference" : current;
        }

        void SetReference(string group, IEnumerable<Choice> entries, IEnumerable<string> incompatible)
        {
            var values = entries.ToDictionary(i => i.Key, i => i.Value, StringComparer.OrdinalIgnoreCase);
            foreach (var key in incompatible) values[key] = "Unsupported value (hidden)";
            comparison[group] = values;
        }

        void AddChoices(bool fields)
        {
            var options = fields ? prefs : apps;
            var info = Hint("");
            info.IsTextSelectionEnabled = true;
            var count = Hint("");
            count.VerticalAlignment = VerticalAlignment.Center;
            AutomationProperties.SetLiveSetting(count, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
            var filter = new TextBox { PlaceholderText = fields ? "Filter by application or setting" : "Filter package IDs" };
            AutomationProperties.SetName(filter, filter.PlaceholderText);
            var subset = new ComboBox { ItemsSource = new[] { "All", "Selected", "Unselected",
                fields ? "Only unset" : "Not detected", fields ? "Already set" : "Detected" }, SelectedIndex = 0 };
            AutomationProperties.SetName(subset, "Show entries");
            var list = new StackPanel { Spacing = 8 };
            var scroll = new ScrollViewer { Content = list, Padding = new(0, 0, 10, 0) };
            int page = 0;

            Choice[] Matches() => options.Where(item =>
                (item.Key.Contains(filter.Text.Trim(), StringComparison.OrdinalIgnoreCase) ||
                 (fields && products.GetValueOrDefault(item.Product, item.Product).Contains(filter.Text.Trim(), StringComparison.OrdinalIgnoreCase))) &&
                subset.SelectedIndex switch
                {
                    1 => item.Selected,
                    2 => !item.Selected,
                    3 => comparison.TryGetValue(item.Product, out var values) && !values.ContainsKey(item.Key),
                    4 => comparison.TryGetValue(item.Product, out var values) && values.ContainsKey(item.Key),
                    _ => true
                }).ToArray();

            void UpdateCount(int matches) => count.Text =
                $"{options.Count(c => c.Selected):N0} of {options.Count:N0} selected  ·  {matches:N0} matches";

            void Render(bool reset = false)
            {
                info.Text = fields ? prefStatus : appStatus;
                var matches = Matches();
                UpdateCount(matches.Length);
                page = reset ? 0 : Math.Min(page, Math.Max(0, (matches.Length - 1) / 48));
                if (reset) scroll.ChangeView(null, 0, null, true);
                list.Children.Clear();
                if (matches.Length == 0)
                {
                    list.Children.Add(options.Count == 0
                        ? RustyUi.Empty(fields ? "\uE713" : "\uE71D", fields ? "Choose a profile source" : "Choose an application source",
                            fields ? "Open a local settings file or choose the default profiles to read. Nothing is applied to this PC."
                                : "Open a Migration transfer, drop a WinGet export or read this PC with WinGet. Opening a file never installs software.")
                        : RustyUi.Empty("\uE721", "No matching entries", subset.SelectedIndex >= 3
                            ? "Compare with a reference or change the filters to show more entries."
                            : "Try another search or switch the selection filter to All."));
                    if (options.Count > 0) list.Children.Add(ActionButton("Reset filters", () =>
                    {
                        filter.Text = "";
                        subset.SelectedIndex = 0;
                        return Task.CompletedTask;
                    }));
                    return;
                }
                Task ChangePage(int target)
                {
                    page = target;
                    Render();
                    scroll.ChangeView(null, 0, null, true);
                    return Task.CompletedTask;
                }
                bool compared = options.Any(item => comparison.ContainsKey(item.Product));
                string? reference = !compared ? null : !fields && pcComparison.HasValue ? "Detected on this PC" : "Reference";
                var table = new StackPanel { Spacing = 2 };
                table.Children.Add(PlanHeader(fields ? "Application and setting" : "Package ID", fields ? "Proposed" : "Recorded version", reference));
                if (matches.Length > 48) list.Children.Add(PlanPages(matches.Length, page, 48, ChangePage));
                foreach (var item in matches.Skip(page * 48).Take(48))
                {
                    string app = products.GetValueOrDefault(item.Product, item.Product);
                    var key = new StackPanel { Spacing = 2, Children = {
                        new TextBlock { Text = item.Key, TextWrapping = TextWrapping.Wrap }
                    }};
                    if (fields) key.Children.Add(Hint(app));
                    string? current = compared ? ReferenceValue(item) : null;
                    string description = fields ? $"{app}, {item.Key}, proposed {item.Value}" : $"{item.Key}, recorded version {item.Value}";
                    if (compared) description += $", {reference}: {current}";
                    var check = PlanChoice(PlanColumns(key, item.Value, current), description);
                    check.IsChecked = item.Selected;
                    check.Click += (_, _) =>
                    {
                        if (busy) { check.IsChecked = item.Selected; return; }
                        item.Selected = check.IsChecked == true;
                        Changed();
                        if (subset.SelectedIndex is 1 or 2) Render();
                        else UpdateCount(matches.Length);
                    };
                    table.Children.Add(check);
                }
                var listing = Card(table);
                listing.Padding = new Thickness(12, 8, 12, 8);
                list.Children.Add(listing);
                if (matches.Length > 48) list.Children.Add(PlanPages(matches.Length, page, 48, ChangePage));
            }

            async Task Open(bool reference, string? supplied = null)
            {
                if (busy) throw new InvalidOperationException("Wait for the current operation before opening a file.");
                if (fields && product.SelectedIndex < 0) throw new InvalidOperationException("Choose a profile type.");
                string group = fields ? products.Keys.ElementAt(product.SelectedIndex) : "";
                string? path = supplied ?? (fields ? await OpenFileAsync(".json", ".jsonc", ".sublime-settings") : await OpenFileAsync(".json"));
                if (path == null) return;
                if (!reference && (fields ? prefs.Any(p => p.Product == group) : apps.Count + prefs.Count > 0)
                    && !await ConfirmAsync("Replace current choices?",
                        fields ? $"Only {products[group]} entries will be replaced." :
                        "This replaces the package list. A Migration transfer also replaces the preferences.", "Open")) return;

                int version = revision;
                var result = fields ? await Request(new { op = "profile", path, app = group, reference })
                    : await Request(new { op = "open", paths = new[] { path } });
                reviewBody.Children.Clear();
                if (version != revision) throw new InvalidOperationException("The selection changed. Reopen the file if you still want to replace it.");
                bool transfer = !fields && result.GetProperty("transfer").GetBoolean();
                var items = result.GetProperty(fields ? "preferences" : "packages").EnumerateArray().Select(v => new Choice(v, transfer)).ToArray();
                string[] unsupported = fields ? result.GetProperty("unsupported").EnumerateArray().Select(v => v.GetString()!).ToArray() : [];
                string note = fields ? $"{products[group]}  ·  {items.Length} supported  ·  {unsupported.Length} incompatible"
                    : $"{items.Length:N0} packages  ·  {result.GetProperty("skipped")} skipped";
                if (reference) SetReference(group, items, unsupported);
                else
                {
                    if (items.Length == 0 && !transfer) throw new InvalidOperationException($"No supported entries found. {note}");
                    comparison.Remove(group);
                    options.RemoveAll(item => item.Product == group);
                    options.AddRange(items);
                    if (transfer)
                    {
                        prefs.Clear();
                        prefs.AddRange(result.GetProperty("preferences").EnumerateArray().Select(p => new Choice(p, true)));
                        prefStatus = $"Opened {prefs.Count} saved preferences from {Path.GetFileName(path)}.";
                        comparison.Clear();
                        resetPreferences?.Invoke();
                    }
                    if (!fields) SetVersions(transfer && items.Any(v => v.Data.GetProperty("version").ValueKind == JsonValueKind.String));
                    Changed();
                    if (transfer || (!fields && prefs.Count == 0)) dirty = false;
                }
                if (!fields) pcComparison = null;
                string label = $"{(reference ? "Reference" : "Source")}: {Path.GetFileName(path)}  ·  {note}";
                if (fields) prefStatus = label; else appStatus = label;
                filter.Text = "";
                subset.SelectedIndex = 0;
                Render(true);
                if (!fields && !reference)
                {
                    GoTo(transfer ? 3 : 1);
                    Notify(transfer ? "Transfer opened for review. Nothing was installed or changed." : "Choose the packages to include.");
                }
            }

            async Task Inventory(bool compare)
            {
                bool agree = sourceAgreement.IsChecked == true;
                sourceAgreement.IsChecked = false;
                string purpose = compare ? "Compare the plan with recognized packages on this PC." :
                    "A successful export will replace the application list and selections.";
                if (!await ConfirmAsync(compare ? "Compare this PC?" : "Read applications with WinGet?",
                    $"{purpose}\n\nWinGet may update its community catalog online. Unrecognized or Store packages may be absent.\nAccept source agreements: {(agree ? "Yes" : "No")}.", "Run export")) return;
                int version = revision;
                var data = await Request(new { op = "inventory", agree, confirmed = true });
                var found = data.GetProperty("packages").EnumerateArray().Select(p => new Choice(p, false)).ToList();
                comparison.Remove("");
                pcComparison = null;
                reviewBody.Children.Clear();
                if (version != revision) throw new InvalidOperationException("Selection changed. Run the export again.");
                if (compare)
                {
                    SetReference("", found, []);
                    pcComparison = data.GetProperty("comparison").GetUInt64();
                }
                else
                {
                    if (found.Count == 0) throw new InvalidOperationException("No supported packages detected. Your list was kept.");
                    apps.Clear();
                    apps.AddRange(found);
                    SetVersions(false);
                    Changed();
                }
                appStatus = $"{(compare ? "PC comparison" : "WinGet export")}  ·  {found.Count:N0} recognized  ·  {data.GetProperty("skipped")} skipped  ·  {data.GetProperty("unknown")} without a known version";
                history.Insert(0, ($"WinGet  ·  {DateTime.Now:G}", appStatus));
                subset.SelectedIndex = 0;
                filter.Text = "";
                Render(true);
            }

            async Task Capture()
            {
                string[] requested = profileChoices.Where(pair => pair.Value.IsChecked == true).Select(pair => pair.Key).ToArray();
                if (requested.Length == 0) throw new InvalidOperationException("Choose supported profiles first.");
                if (!await ConfirmAsync("Read selected profiles?", $"{string.Join(", ", requested.Select(p => products[p]))}\n\nRead only approved values from the default local settings files. A successful collection replaces your current preference list.", "Read preferences")) return;
                int version = revision;
                var response = await Request(new { op = "capture", apps = requested });
                var items = response.GetProperty("preferences").EnumerateArray().Select(p => new Choice(p, false)).ToArray();
                string notices = string.Join(Environment.NewLine, response.GetProperty("notices").EnumerateArray().Select(n => n.GetString()));
                history.Insert(0, ($"Profile collection  ·  {DateTime.Now:G}", notices));
                collectionNotes.Text = notices;
                notes.Visibility = Visibility.Visible;
                notes.IsExpanded = items.Length == 0;
                if (version != revision || items.Length == 0) throw new InvalidOperationException("No replacement made. Check the selection and profile notes.");
                prefs.Clear();
                prefs.AddRange(items);
                foreach (string key in products.Keys) comparison.Remove(key);
                Changed();
                prefStatus = $"{items.Length} approved values collected. Review profile notes before selecting.";
                filter.Text = "";
                subset.SelectedIndex = 0;
                Render(true);
            }

            Task SelectMatches(bool selected, bool all = false)
            {
                if (busy) return Task.CompletedTask;
                var affected = all ? options.ToArray() : Matches();
                if (affected.All(item => item.Selected == selected)) return Task.CompletedTask;
                foreach (var entry in affected) entry.Selected = selected;
                Changed();
                Render();
                return Task.CompletedTask;
            }

            var tools = new StackPanel { Spacing = 8 };
            if (fields)
            {
                var choose = RustyUi.Toolbar(product, ActionButton("Open profile", () => Open(false), true),
                    ActionButton("Compare profile", () => Open(true)));
                var expander = new Expander
                {
                    Header = "Read default profiles on this PC", HorizontalAlignment = HorizontalAlignment.Stretch,
                    HorizontalContentAlignment = HorizontalAlignment.Stretch
                };
                expander.Content = new StackPanel { Spacing = 6, Children = {
                    new ScrollViewer { Content = profiles, MaxHeight = 154 },
                    RustyUi.Toolbar(ActionButton("All supported", () => { foreach (var box in profileChoices.Values) box.IsChecked = true; return Task.CompletedTask; }),
                        ActionButton("None", () => { foreach (var box in profileChoices.Values) box.IsChecked = false; return Task.CompletedTask; }),
                        ActionButton("Read preferences", async () => { await Capture(); expander.IsExpanded = false; }, true))
                }};
                tools.Children.Add(RustyUi.Pair(choose, expander, 860, 1.2));
                tools.Children.Add(notes);
                chooseProfiles = () => { GoTo(2); expander.IsExpanded = true; };
                resetPreferences = () =>
                {
                    filter.Text = "";
                    subset.SelectedIndex = 0;
                    page = 0;
                    notes.Visibility = Visibility.Collapsed;
                    expander.IsExpanded = false;
                };
            }
            else
            {
                var read = RustyUi.Toolbar(ActionButton("Read WinGet…", () => Inventory(false)),
                    ActionButton("Compare PC…", () => Inventory(true)), appVersions);
                tools.Children.Add(RustyUi.Pair(read, sourceAgreement, 842, 1.12));
                openJson = () => Open(false);
                inventory = Inventory;
                showFailed = () => { filter.Text = ""; subset.SelectedIndex = 1; GoTo(1); };
                ReceivePathsAsync = async inputs =>
                {
                    if (inputs.Length != 1) throw new InvalidOperationException("Choose one Migration transfer or WinGet JSON export.");
                    await Open(false, inputs[0]);
                };
            }
            tools.Children.Add(info);
            var bulk = RustyUi.Toolbar(ActionButton("Select matches", () => SelectMatches(true)),
                ActionButton("Clear matches", () => SelectMatches(false)), ActionButton("Clear all", () => SelectMatches(false, true)));
            bulk.HorizontalAlignment = HorizontalAlignment.Right;
            var filters = new StackPanel { Spacing = 6, Margin = new(0, 0, 10, 0), Children = {
                Row(subset, filter, ActionButton("Review plan", () => { GoTo(3); return Task.CompletedTask; })),
                RustyUi.Pair(count, bulk, 650, .7)
            }};
            var grid = new Grid { RowSpacing = 8 };
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new RowDefinition());
            Grid.SetRow(filters, 1);
            Grid.SetRow(scroll, 2);
            var toolbar = new ScrollViewer { Content = tools, Padding = new(0, 0, 10, 0) };
            grid.SizeChanged += (_, args) => toolbar.MaxHeight = Math.Clamp(args.NewSize.Height * .42, 88, 320);
            grid.Children.Add(toolbar);
            grid.Children.Add(filters);
            grid.Children.Add(scroll);
            filter.TextChanged += (_, _) => Render(true);
            subset.SelectionChanged += (_, _) => Render(true);
            AddPage(fields ? "Preferences" : "Applications", fields ? "\uE713" : "\uE71D", WithProgress(grid), async () =>
            {
                currentFilter = filter;
                if (fields) await Profiles();
                Render();
            }, fields ? null : RustyUi.Toolbar(ActionButton("Compare export", () => Open(true)), ActionButton("Open JSON", () => Open(false), true)));
        }

        object Selection() => new
        {
            packages = apps.Where(p => p.Selected).Select(p => p.Data).ToArray(),
            preferences = prefs.Where(p => p.Selected).Select(p => p.Data).ToArray(),
            exact = exact.IsChecked == true
        };

        async Task OpenTransfer()
        {
            if (!busy && openJson != null) await openJson();
        }

        async Task ReadInventory(bool compare)
        {
            if (inventory == null || busy) return;
            GoTo(1);
            await inventory(compare);
        }

        Button ExportPackages() => ActionButton("WinGet JSON", () => Save("winget"));

        StackPanel ExportOptions(TextBox fileName, Button? packages)
        {
            var actions = RustyUi.Toolbar(ActionButton("Save transfer", () => Save("transfer"), true),
                ActionButton("Save checklist", () => Save("checklist")));
            if (packages != null) actions.Children.Add(packages);
            return new StackPanel { Spacing = 8, Children = {
                fileName, actions, Hint("Files are unencrypted. Choose a new name and keep transfers and reports private.")
            }};
        }

        Task Transfer()
        {
            home.Children.Clear();
            var collect = Card(new StackPanel { Spacing = 10, Children = {
                Heading("Collect on the old PC"),
                Note("Read recognized packages or choose local application profiles. Select the entries to include before saving a transfer."),
                RustyUi.Toolbar(ActionButton("Read WinGet…", () => ReadInventory(false), true),
                    ActionButton("Choose profiles", () => { chooseProfiles?.Invoke(); return Task.CompletedTask; }))
            }});
            var destination = Card(new StackPanel { Spacing = 10, Children = {
                Heading("Review on the new PC"),
                Note("Open or drop one transfer or WinGet export. Compare installed apps and preview settings separately. Opening a file never applies it."),
                RustyUi.Toolbar(ActionButton("Open JSON", OpenTransfer, true),
                    ActionButton("Compare PC…", () => ReadInventory(true)),
                    ActionButton("Review plan", () => { GoTo(3); return Task.CompletedTask; }))
            }});
            int packages = apps.Count(p => p.Selected), values = prefs.Count(p => p.Selected);
            if (apps.Count + prefs.Count > 0)
            {
                var details = new StackPanel { Spacing = 8, Children = {
                    Heading("Current selection"),
                    RustyUi.Cells((Hint("Applications"), 2), (RustyUi.Cell($"{packages:N0} of {apps.Count:N0}", true), 1)),
                    RustyUi.Cells((Hint("Preferences"), 2), (RustyUi.Cell($"{values:N0} of {prefs.Count:N0}", true), 1)),
                    RustyUi.Toolbar(ActionButton("Applications", () => { GoTo(1); return Task.CompletedTask; }),
                        ActionButton("Preferences", () => { GoTo(2); return Task.CompletedTask; }))
                }};
                if (packages > 0)
                    details.Children.Add(Hint(appVersions.IsChecked == true ? "Keep recorded versions where available." : "Request the latest available versions."));
                if (packages + values > 0)
                {
                    var stem = new TextBox { Header = name.Header, Text = name.Text, MaxLength = name.MaxLength };
                    stem.TextChanged += (_, _) => name.Text = stem.Text;
                    home.Children.Add(Card(RustyUi.Pair(details, ExportOptions(stem, packages > 0 ? ExportPackages() : null), 730, .83)));
                }
                else home.Children.Add(Card(details));
            }
            if (savedPath is string path)
                home.Children.Add(RustyUi.Inset(new StackPanel { Spacing = 6, Children = {
                    Note($"Last saved: {path}"),
                    RustyUi.Toolbar(ActionButton("Show file in Explorer", async () =>
                    {
                        var latest = await Request(new { op = "reveal" });
                        if (latest.GetProperty("path").GetString() != path) throw new InvalidOperationException("Choose the latest saved file.");
                        var folder = await StorageFolder.GetFolderFromPathAsync(Path.GetDirectoryName(path)!);
                        var options = new FolderLauncherOptions();
                        options.ItemsToSelect.Add(await folder.GetFileAsync(Path.GetFileName(path)));
                        if (!await Launcher.LaunchFolderAsync(folder, options)) throw new InvalidOperationException("The saved file could not be shown.");
                    }), ActionButton("Dismiss", () => { savedPath = null; return Transfer(); }))
                }}));
            home.Children.Add(RustyUi.Pair(collect, destination, 746));
            home.Children.Add(Hint("Transfers are unencrypted. Sign in again on the destination. Accounts and documents aren’t transferred."));
            return Task.CompletedTask;
        }

        var reviewImports = ActionButton("Review WinGet imports", PrepareInstall);
        var previewPreferences = ActionButton("Preview on this PC", () => Preview(new { op = "preview", selection = Selection() }));
        var savePackages = ExportPackages();
        var exportPlan = new ContentControl
        {
            Content = ExportOptions(name, savePackages), HorizontalContentAlignment = HorizontalAlignment.Stretch
        };

        async Task Review()
        {
            int version = revision;
            int packages = apps.Count(p => p.Selected), values = prefs.Count(p => p.Selected);
            summary.Text = $"{packages:N0} applications  ·  {values:N0} preferences";
            outline.Children.Clear();
            exact.IsEnabled = packages > 0;
            exportPlan.IsEnabled = packages + values > 0;
            savePackages.IsEnabled = packages > 0;
            reviewImports.IsEnabled = previewPreferences.IsEnabled = false;
            if (packages + values == 0)
            {
                outline.Children.Add(RustyUi.Empty("\uE9D5", "No entries selected",
                    "Choose applications or preferences to prepare a checklist, review changes or save a transfer."));
                return;
            }
            var result = await Request(new { op = "review", selection = Selection() });
            if (revision != version) return;
            previewPreferences.IsEnabled = values > 0;
            if (packages > 0)
            {
                var detected = pcComparison.HasValue ? comparison.GetValueOrDefault("") : null;
                var queue = apps.Where(p => p.Selected && detected?.ContainsKey(p.Key) != true).ToArray();
                int fixedVersions = exact.IsChecked == true
                    ? queue.Count(p => p.Data.GetProperty("version").ValueKind == JsonValueKind.String) : 0;
                reviewImports.IsEnabled = queue.Length > 0;
                outline.Children.Add(RustyUi.Tiles(new FrameworkElement[] {
                    RustyUi.Metric("WinGet imports", $"{queue.Length:N0}"),
                    RustyUi.Metric("Recorded versions", $"{fixedVersions:N0}"),
                    RustyUi.Metric("Latest available", $"{queue.Length - fixedVersions:N0}")
                }, 170, 3));
                outline.Children.Add(Hint(detected == null
                    ? "Use Compare PC to skip detected packages. Comparing a file does not skip any imports."
                    : $"{packages - queue.Length:N0} already present and skipped for imports only."));
            }
            if (values > 0) outline.Children.Add(Hint("Open each target app once and close it before previewing the exact file and preference changes."));
            string[] lines = result.GetProperty("checklist").GetString()!.Split("\r\n");
            outline.Children.Add(RustyUi.Inset(new ScrollViewer {
                Content = Note(string.Join(Environment.NewLine, lines.Take(140))), MaxHeight = 290
            }));
            if (lines.Length > 140) outline.Children.Add(Hint("Checklist shortened. Choose Selected on each page to review all entries."));
        }

        async Task Save(string format)
        {
            if (busy) throw new InvalidOperationException("Wait for the current operation before saving.");
            if (!apps.Any(p => p.Selected) && (format == "winget" || !prefs.Any(p => p.Selected)))
                throw new InvalidOperationException("Choose entries for this export first.");
            if (await OpenFolderAsync() is not string folder) return;
            string stem = name.Text.Trim();
            string filename = Path.Combine(folder, $"{stem}.{(format == "checklist" ? "txt" : "json")}");
            string scope = format == "winget" ? "Selected packages only" : "Selected packages and preferences";
            if (!await ConfirmAsync("Save an unencrypted file?", $"{scope} will be written to:\n{filename}\n\nKeep the file private. Existing files are never replaced.", "Save new file")) return;
            int version = revision;
            var data = await Request(new { op = "save", selection = Selection(), format, folder, name = stem });
            if (revision == version && format == "transfer") dirty = false;
            savedPath = data.GetProperty("path").GetString();
            GoTo(0);
            Notify($"Saved {savedPath}", InfoBarSeverity.Success);
        }

        async Task Execute(object request, bool packages)
        {
            reviewBody.Children.Clear();
            if (packages)
            {
                comparison.Remove("");
                pcComparison = null;
                appStatus = "Compare this PC again to check which packages were installed.";
            }
            else backupBody.Children.Clear();
            var result = await Request(request);
            var rows = result.GetProperty("records").EnumerateArray().ToArray();
            var time = DateTime.Now.ToString("G");
            foreach (var row in rows.Reverse())
            {
                bool ok = row.GetProperty("ok").GetBoolean();
                string subject = row.GetProperty("name").GetString()!;
                if (packages)
                {
                    if (ok) failed.Remove(subject);
                    else failed.Add(subject);
                }
                history.Insert(0, ($"{(ok ? "Completed" : "Failed")}  ·  {subject}  ·  {time}", row.GetProperty("detail").GetString()!));
            }
            if (history.Count > 10000) history.RemoveRange(10000, history.Count - 10000);
            int completed = rows.Count(r => r.GetProperty("ok").GetBoolean());
            attempted += rows.Length;
            problems += rows.Length - completed;
            GoTo(5);
            bool stopped = result.GetProperty("stopped").GetBoolean();
            Notify($"{completed} completed of {rows.Length} attempted.{(stopped ? " Stopped after the current operation." : "")} Check each result before retrying.",
                completed == rows.Length && !stopped ? InfoBarSeverity.Success : InfoBarSeverity.Warning);
        }

        async Task PrepareInstall()
        {
            int version = revision;
            var data = await Request(new { op = "prepare_install", selection = Selection(), comparison = pcComparison });
            if (version != revision) return;
            string[] packages = data.GetProperty("packages").EnumerateArray()
                .Select(p => $"{p.GetProperty("id")}  ·  {p.GetProperty("version").GetString() ?? "Latest available"}").ToArray();
            var list = new ListView { ItemsSource = packages, MaxHeight = 320, ItemContainerStyle = StyleFor("ResultItem") };
            var full = Note("Select an entry to see its full ID and version.");
            list.SelectionChanged += (_, _) => full.Text = list.SelectedItem as string ?? "";
            AutomationProperties.SetName(list, "Reviewed WinGet imports");
            var trust = Agreement("I reviewed and trust these package IDs and versions.");
            var agreements = Agreement("Accept source and package agreements for this run.");
            reviewBody.Children.Clear();
            var queue = new StackPanel { Spacing = 8, Children = {
                Heading($"{packages.Length:N0} WinGet imports"),
                Hint(pcComparison.HasValue ? $"{data.GetProperty("skipped")} selected packages were detected on this PC and will be skipped."
                    : "No PC comparison. The review includes every selected package."),
                list, full
            }};
            var approvals = new StackPanel { Spacing = 10, Children = {
                Heading("Installation permissions"),
                Note("Only the standard community source is used. WinGet imports one package at a time without upgrades. Third-party installers can use the network, download dependencies or request permission."),
                agreements, trust
            }};
            approvals.Children.Add(ActionButton("Start imports…", async () =>
            {
                if (trust.IsChecked != true || version != revision)
                    throw new InvalidOperationException("Review and acknowledge the current package list.");
                bool agree = agreements.IsChecked == true;
                if (!await ConfirmAsync("Install with WinGet?", $"Import {packages.Length:N0} reviewed community packages, without requesting upgrades?\n\nAccept source and package agreements: {(agree ? "Yes" : "No")}.\nStarting imports can change this PC.", "Start imports")) return;
                await Execute(new { op = "install", ticket = data.GetProperty("ticket").GetUInt64(), agree, reviewed = true, confirmed = true }, true);
            }));
            reviewBody.Children.Add(RustyUi.Pair(Card(queue), Card(approvals), 810, 1.18));
            GoTo(6);
        }

        async Task Preview(object request)
        {
            int version = revision;
            var data = await Request(request);
            if (version != revision) return;
            bool undo = data.GetProperty("undo").GetBoolean();
            var edits = new List<(JsonElement Row, CheckBox Choice)>();
            var final = new StackPanel { Spacing = 8 };
            var fields = new StackPanel { Spacing = 4 };
            var count = Hint("");
            count.VerticalAlignment = VerticalAlignment.Center;
            AutomationProperties.SetLiveSetting(count, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
            static string Delta(JsonElement row) =>
                $"{row.GetProperty("key")}: {row.GetProperty("before")}  →  {row.GetProperty("after")}";
            static Grid ChangeFields(JsonElement row)
            {
                var key = new StackPanel { Spacing = 2, Children = {
                    new TextBlock { Text = row.GetProperty("key").GetString(), TextWrapping = TextWrapping.Wrap }
                }};
                if (!row.GetProperty("changed").GetBoolean()) key.Children.Add(Hint("Unchanged"));
                return PlanColumns(key, row.GetProperty("before").ToString(), row.GetProperty("after").ToString());
            }
            void Update()
            {
                final.Children.Clear();
                int ready = edits.Count(e => e.Choice.IsEnabled);
                int blocked = edits.Count(e => e.Row.GetProperty("problem").ValueKind != JsonValueKind.Null);
                count.Text = $"{edits.Count(e => e.Choice.IsChecked == true)} chosen  ·  {ready} available  ·  {edits.Count - ready - blocked} unchanged  ·  {blocked} blocked";
            }
            Task Select(bool all, bool onlyUnset = false)
            {
                foreach (var (row, choice) in edits)
                    choice.IsChecked = all && choice.IsEnabled && (!onlyUnset || row.GetProperty("unset").GetBoolean());
                Update();
                return Task.CompletedTask;
            }
            string? previous = null;
            foreach (var row in data.GetProperty("rows").EnumerateArray())
            {
                string app = row.GetProperty("app").GetString()!;
                if (previous != app)
                {
                    previous = app;
                    fields.Children.Add(Heading(app));
                    fields.Children.Add(Note($"{row.GetProperty("target")}{(row.GetProperty("creates").GetBoolean() ? "  ·  New file" : "")}"));
                    fields.Children.Add(PlanHeader("Setting", "Current", undo ? "Restore" : "Proposed"));
                }
                bool changed = row.GetProperty("changed").GetBoolean();
                string? problem = row.GetProperty("problem").GetString();
                string title = problem != null
                    ? $"{row.GetProperty("key")}  ·  {problem}" : Delta(row) + (changed ? "" : "  ·  Unchanged");
                var toggle = PlanChoice(problem == null ? ChangeFields(row) :
                    new TextBlock { Text = title, TextWrapping = TextWrapping.Wrap }, $"{app}: {title}");
                toggle.IsEnabled = changed;
                toggle.Click += (_, _) => Update();
                edits.Add((row, toggle));
                fields.Children.Add(toggle);
            }
            Update();

            Task FinalReview()
            {
                var chosen = edits.Where(e => e.Choice.IsChecked == true).Select(e => e.Row).ToArray();
                if (chosen.Length == 0) throw new InvalidOperationException("Choose at least one available change.");
                final.Children.Clear();
                final.Children.Add(Heading($"{chosen.Length} changes to write"));
                var lines = new StackPanel { Spacing = 6 };
                foreach (var group in chosen.GroupBy(r => r.GetProperty("target").GetString()))
                {
                    lines.Children.Add(Note($"{group.Key}{(group.First().GetProperty("creates").GetBoolean() ? "  ·  Create file" : "")}"));
                    lines.Children.Add(PlanHeader("Setting", "Current", undo ? "Restore" : "Proposed", selectable: false));
                    foreach (var row in group) lines.Children.Add(ChangeFields(row));
                }
                final.Children.Add(Card(new ScrollViewer { Content = lines, MaxHeight = 225 }));
                var acknowledged = Agreement("I reviewed these changes and closed the target applications.");
                final.Children.Add(acknowledged);
                final.Children.Add(ActionButton(undo ? "Back up and restore…" : "Back up and apply…", async () =>
                {
                    if (revision != version || acknowledged.IsChecked != true) throw new InvalidOperationException("Review all changes first.");
                    if (!await ConfirmAsync(undo ? "Restore these preferences?" : "Apply these preferences?",
                        $"Write {chosen.Length} reviewed changes? Local undo values will be saved and verified before each file is replaced. A later failure will not roll back earlier successful files.", "Back up and write")) return;
                    await Execute(new { op = "apply", ticket = data.GetProperty("ticket").GetUInt64(),
                        indices = chosen.Select(r => r.GetProperty("index").GetInt32()).ToArray(), reviewed = true, confirmed = true }, false);
                }));
                return Task.CompletedTask;
            }
            reviewBody.Children.Clear();
            reviewBody.Children.Add(Heading(undo ? "Preview undo" : "Preview on this PC"));
            reviewBody.Children.Add(Note("Choose individual changes. Unsupported current values are left untouched. Restoring “Not set” removes that key but leaves the file in place."));
            reviewBody.Children.Add(RustyUi.Toolbar(ActionButton("Only unset", () => Select(true, true)),
                ActionButton("All changes", () => Select(true)), ActionButton("Clear", () => Select(false))));
            reviewBody.Children.Add(Card(new ScrollViewer { Content = fields, MaxHeight = 368, Padding = new(0, 0, 10, 0) }));
            reviewBody.Children.Add(Row(new Grid(), count, ActionButton("Review changes", FinalReview, true)));
            reviewBody.Children.Add(final);
            GoTo(6);
        }

        void ShowBackups(JsonElement data, int page)
        {
            backupBody.Children.Clear();
            var items = data.GetProperty("rows").EnumerateArray().ToArray();
            backupBody.Children.Add(Hint($"{items.Length:N0} local undo records  ·  {data.GetProperty("skipped")} skipped. Records contain approved prior values, not entire profiles."));
            if (items.Length == 0)
            {
                backupBody.Children.Add(RustyUi.Empty("\uE81C", "No undo records available",
                    "Restore individual settings here after applying a reviewed change on this PC."));
                return;
            }
            FrameworkElement Pager() => PlanPages(items.Length, page, 20, p => { ShowBackups(data, p); return Task.CompletedTask; });
            if (items.Length > 20) backupBody.Children.Add(Pager());
            var backups = new List<FrameworkElement>();
            foreach (var record in items.Skip(page * 20).Take(20))
            {
                long when = record.GetProperty("when").GetInt64();
                string date = when is >= 0 and <= 253402300799999 ? DateTimeOffset.FromUnixTimeMilliseconds(when).ToLocalTime().ToString("G") : "Date unavailable";
                var undo = ActionButton("Preview undo", () => Preview(new { op = "undo",
                    generation = data.GetProperty("generation").GetUInt64(), index = record.GetProperty("index").GetInt32() }));
                AutomationProperties.SetName(undo, $"Preview undo for {record.GetProperty("app")} from {date}");
                var app = Heading(record.GetProperty("app").GetString()!);
                app.TextWrapping = TextWrapping.Wrap;
                backups.Add(Card(new StackPanel { Spacing = 8, Children = {
                    Row(new FontIcon { Glyph = "\uE81C", FontSize = 17 },
                        new StackPanel { Spacing = 2, Children = { app, Hint(date) } }, undo),
                    Note(string.Join("\n", record.GetProperty("values").EnumerateArray().Select(v => v.GetString())))
                }}));
            }
            backupBody.Children.Add(RustyUi.Tiles(backups, 380, 2));
            if (items.Length > 20) backupBody.Children.Add(Pager());
        }

        Task ShowActivity(int page)
        {
            activity.Children.Clear();
            if (attempted != 0) activity.Children.Add(Heading($"{attempted:N0} attempted  ·  {problems:N0} reported a problem"));
            activity.Children.Add(Hint("Results stay in this session. Compare the PC again after imports. Check Backups for per-application recovery."));
            activity.Children.Add(RustyUi.Toolbar(ActionButton("Compare PC…", () => ReadInventory(true)),
                ActionButton("Backups", () => { GoTo(4); return Task.CompletedTask; }),
                ActionButton("Run plan", () => { GoTo(3); return Task.CompletedTask; })));
            if (history.Count == 0)
            {
                activity.Children.Add(RustyUi.Empty("\uE9D9", "No operations recorded yet",
                    "WinGet exports, profile collections and results of reviewed changes will appear here."));
                return Task.CompletedTask;
            }
            int retry = apps.Count(app => failed.Contains(app.Key));
            if (retry > 0) activity.Children.Add(ActionButton($"Select {retry} failed packages for review", async () =>
            {
                if (!await ConfirmAsync("Replace the application selection?", "Only failed IDs still present in this plan will be selected. This does not start another import.", "Select failed")) return;
                foreach (var app in apps) app.Selected = failed.Contains(app.Key);
                Changed();
                showFailed?.Invoke();
            }));
            if (history.Count > 30) activity.Children.Add(PlanPages(history.Count, page, 30, ShowActivity));
            var log = new StackPanel { Spacing = 14 };
            foreach (var (title, detail) in history.Skip(page * 30).Take(30))
            {
                var copy = IconButton("\uE8C8", $"Copy result: {title}");
                copy.Click += async (_, _) => await GuardAsync(() =>
                {
                    var package = new DataPackage();
                    package.SetText($"{title}\n{detail}");
                    Clipboard.SetContent(package);
                    Notify("Result copied.");
                    return Task.CompletedTask;
                });
                var stamp = Hint(title);
                stamp.IsTextSelectionEnabled = true;
                log.Children.Add(Row(new FontIcon { Glyph = "\uE9D9", FontSize = 15 },
                    new StackPanel { Spacing = 3, Children = { stamp, Note(detail) } }, copy));
            }
            activity.Children.Add(Card(log));
            if (history.Count > 30) activity.Children.Add(PlanPages(history.Count, page, 30, ShowActivity));
            return Task.CompletedTask;
        }

        async Task Reset()
        {
            if (busy || !await ConfirmAsync("Clear this plan?", "All application and preference choices will be discarded. Saved files, installations and backups will not change.", "Clear plan")) return;
            apps.Clear();
            prefs.Clear();
            resetPreferences?.Invoke();
            comparison.Clear();
            pcComparison = null;
            SetVersions(false);
            sourceAgreement.IsChecked = false;
            foreach (var box in profileChoices.Values) box.IsChecked = false;
            appStatus = "Open JSON or choose Read WinGet to start.";
            prefStatus = "Choose a local settings file or read supported profiles.";
            Changed();
            dirty = false;
            GoTo(0);
        }

        AddPage("Transfer", "\uE8AB", Page(home), Transfer, ActionButton("Start over", Reset));
        AddChoices(false);
        AddChoices(true);
        PageSurface.AllowDrop = true;
        PageSurface.DragOver += (_, e) => e.AcceptedOperation = !busy && e.DataView.Contains(StandardDataFormats.StorageItems)
            ? DataPackageOperation.Copy : DataPackageOperation.None;
        PageSurface.Drop += async (_, e) =>
        {
            if (busy || !e.DataView.Contains(StandardDataFormats.StorageItems)) return;
            e.Handled = true;
            var deferral = e.GetDeferral();
            string? path = null;
            try
            {
                await GuardAsync(async () =>
                {
                    var items = await e.DataView.GetStorageItemsAsync();
                    if (items.Count != 1 || items[0] is not StorageFile file || !file.FileType.Equals(".json", StringComparison.OrdinalIgnoreCase))
                        throw new InvalidOperationException("Drop one Migration transfer or WinGet JSON export to review.");
                    path = file.Path;
                });
            }
            finally { deferral.Complete(); }
            if (path != null) await GuardAsync(async () => await ReviewInputsAsync([path]));
        };
        appVersions.Click += (_, _) =>
        {
            if (busy) { appVersions.IsChecked = exact.IsChecked; return; }
            SetVersions(appVersions.IsChecked == true);
            Changed();
        };
        exact.Click += async (_, _) =>
        {
            if (busy) { exact.IsChecked = appVersions.IsChecked; return; }
            SetVersions(exact.IsChecked == true);
            Changed();
            await GuardAsync(Review);
        };
        var review = new StackPanel { Spacing = 12 };
        var choices = Card(new StackPanel { Spacing = 8, Children = {
            summary, exact, RustyUi.Toolbar(ActionButton("Edit apps", () => { GoTo(1); return Task.CompletedTask; }),
                ActionButton("Compare PC…", () => ReadInventory(true)),
                ActionButton("Edit preferences", () => { GoTo(2); return Task.CompletedTask; }))
        }});
        review.Children.Add(RustyUi.Pair(choices, Card(exportPlan), 784));
        review.Children.Add(Hint("Review imports and preference changes separately. Opening a transfer never installs software or writes settings."));
        review.Children.Add(RustyUi.Toolbar(reviewImports, previewPreferences));
        review.Children.Add(outline);
        AddPage("Run plan", "\uE9D5", Page(review), Review, ActionButton("Clear plan", Reset));
        AddPage("Backups", "\uE81C", Page(backupBody), () =>
            {
                if (backupBody.Children.Count == 0) backupBody.Children.Add(RustyUi.Empty("\uE81C", "Read local undo records",
                    "Read backups to see approved prior values, not entire profiles. Preview and confirm any restore separately."));
                return Task.CompletedTask;
            },
            commands: ActionButton("Read backups", async () =>
            {
                var data = await Request(new { op = "backups" });
                reviewBody.Children.Clear();
                ShowBackups(data, 0);
            }, true));
        AddPage("Activity", "\uE9D9", Page(activity), () => ShowActivity(0));
        AddPage("Review", "\uE7C3", Page(reviewBody), () =>
            {
                if (reviewBody.Children.Count == 0) reviewBody.Children.Add(RustyUi.Empty("\uE7C3", "No current review",
                    "Start a review from Run plan or Backups. Changing the selection invalidates a previous review."));
                return Task.CompletedTask;
            },
            commands: ActionButton("Run plan", () => { GoTo(3); return Task.CompletedTask; }));
        for (int i = 0; i < 6; i++)
        {
            int index = i;
            AddAccelerator(VirtualKey.Number1 + i, VirtualKeyModifiers.Menu, () => GoTo(index));
        }
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control, async () => await GuardAsync(OpenTransfer));
        AddAccelerator(VirtualKey.S, VirtualKeyModifiers.Control, async () =>
        {
            if (!busy) await GuardAsync(() => Save("transfer"));
        });
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (hostIndex is not (1 or 2)) GoTo(1);
            currentFilter?.Focus(FocusState.Programmatic);
            currentFilter?.SelectAll();
        });
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
        {
            if (busy) await GuardAsync(async () => await CallAsync(new { op = "cancel" }));
        });
    }
}

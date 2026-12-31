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

    private static StackPanel Commands(params UIElement[] children)
    {
        var panel = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var child in children) panel.Children.Add(child);
        return panel;
    }

    private static TextBlock Note(string text) =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };

    private void BuildPages()
    {
        List<Choice> apps = [], prefs = [];
        Dictionary<string, string> products = [];
        Dictionary<string, Dictionary<string, string>> comparison = [];
        ulong? pcComparison = null;
        var product = new ComboBox { PlaceholderText = "Application", MinWidth = 175 };
        AutomationProperties.SetName(product, "Profile type");
        var exact = new CheckBox { Content = "Keep known package versions" };
        var appVersions = new CheckBox { Content = "Keep known versions" };
        var home = new StackPanel { Spacing = 10 };
        var summary = Heading("");
        var outline = new StackPanel { Spacing = 8 };
        var name = new TextBox { Header = "New file name without extension", Text = "Move plan", MaxLength = 96 };
        List<(Grid Bar, TextBlock Detail, ProgressBar Meter, Button Stop)> progress = [];
        var reviewBody = new StackPanel { Spacing = 10 };
        var backupBody = new StackPanel { Spacing = 10 };
        var activity = new StackPanel { Spacing = 8 };
        List<(string Title, string Message)> history = [];
        HashSet<string> failed = new(StringComparer.OrdinalIgnoreCase);
        var profiles = new StackPanel { Spacing = 7 };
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
        var sourceAgreement = new CheckBox { Content = "Accept WinGet source agreements for the next export" };
        bool busy = false, dirty = false;
        int revision = 0, attempted = 0, problems = 0;
        string appStatus = "Open a Migration transfer or WinGet export, or explicitly read this PC. No installs run on opening.";
        string prefStatus = "Choose an application, then select a local profile. Only approved values enter the plan.";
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
            var detail = Caption("");
            var meter = new ProgressBar();
            AutomationProperties.SetName(meter, "Migration progress");
            var stop = ActionButton("Stop after current", async () => await CallAsync(new { op = "cancel" }));
            var bar = Row(new ProgressRing { IsActive = true, Width = 22, Height = 22 },
                new StackPanel { Spacing = 4, Children = { detail, meter } }, stop);
            bar.Visibility = Visibility.Collapsed;
            progress.Add((bar, detail, meter, stop));
            return bar;
        }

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
                var box = new CheckBox { Content = products[id] };
                ToolTipService.SetToolTip(box, value.GetProperty("path").GetString() ?? products[id]);
                profileChoices[id] = box;
                profiles.Children.Add(box);
            }
        }

        string Describe(Choice item)
        {
            string origin = item.Product.Length == 0 ? item.Value : $"{products.GetValueOrDefault(item.Product, item.Product)}  ·  Proposed: {item.Value}";
            if (!comparison.TryGetValue(item.Product, out var reference)) return origin;
            if (item.Product == "" && pcComparison.HasValue)
                return reference.TryGetValue(item.Key, out var version)
                    ? $"{origin}  ·  Detected on this PC: {version}" : $"{origin}  ·  Not detected on this PC";
            if (!reference.TryGetValue(item.Key, out var current))
                return origin + (item.Product == "" ? "  ·  Not in reference" : "  ·  Currently unset");
            if (current == item.Value && current != "Unknown version") return origin + "  ·  Matches reference";
            return origin + $"  ·  Reference: {current}";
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
            var info = Note("");
            var count = Label("");
            var filter = new TextBox { PlaceholderText = fields ? "Filter by application or setting" : "Filter package IDs" };
            AutomationProperties.SetName(filter, filter.PlaceholderText);
            var subset = new ComboBox { ItemsSource = new[] { "All", "Selected", "Unselected",
                fields ? "Only unset" : "Not detected", fields ? "Already set" : "Detected" }, SelectedIndex = 0 };
            AutomationProperties.SetName(subset, "Show entries");
            var list = new StackPanel { Spacing = 6 };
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
                    list.Children.Add(Card(Note(subset.SelectedIndex >= 3
                        ? "Compare this PC or a reference file to see available differences, or change the filter."
                        : options.Count == 0 ? "No entries yet. Choose a source file above." : "No entries match your filters.")));
                foreach (var item in matches.Skip(page * 48).Take(48))
                {
                    var check = new CheckBox { IsChecked = item.Selected, HorizontalAlignment = HorizontalAlignment.Stretch };
                    var description = new StackPanel { Spacing = 3, Children = { Label(item.Key), Note(Describe(item)) } };
                    check.Content = description;
                    AutomationProperties.SetName(check, $"{item.Key}, {Describe(item)}");
                    check.Click += (_, _) =>
                    {
                        if (busy) { check.IsChecked = item.Selected; return; }
                        item.Selected = check.IsChecked == true;
                        Changed();
                        if (subset.SelectedIndex is 1 or 2) Render();
                        else UpdateCount(matches.Length);
                    };
                    list.Children.Add(Card(check));
                }
                if (matches.Length > 48)
                {
                    var nav = Commands();
                    if (page > 0) nav.Children.Add(ActionButton("Previous", () => { page--; Render(); scroll.ChangeView(null, 0, null, true); return Task.CompletedTask; }));
                    nav.Children.Add(Label($"{page + 1} / {(matches.Length + 47) / 48}"));
                    if ((page + 1) * 48 < matches.Length)
                        nav.Children.Add(ActionButton("Next", () => { page++; Render(); scroll.ChangeView(null, 0, null, true); return Task.CompletedTask; }));
                    list.Children.Add(nav);
                }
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
            tools.Children.Add(Activity());
            if (fields)
            {
                tools.Children.Add(Commands(product, ActionButton("Open profile", () => Open(false)), ActionButton("Compare profile", () => Open(true))));
                var expander = new Expander
                {
                    Header = "Read default profiles on this PC", HorizontalAlignment = HorizontalAlignment.Stretch,
                    HorizontalContentAlignment = HorizontalAlignment.Stretch
                };
                expander.Content = new StackPanel { Spacing = 6, Children = {
                    new ScrollViewer { Content = profiles, MaxHeight = 118 },
                    Commands(ActionButton("All supported", () => { foreach (var box in profileChoices.Values) box.IsChecked = true; return Task.CompletedTask; }),
                        ActionButton("None", () => { foreach (var box in profileChoices.Values) box.IsChecked = false; return Task.CompletedTask; }),
                        ActionButton("Read preferences", async () => { await Capture(); expander.IsExpanded = false; }, true))
                }};
                tools.Children.Add(expander);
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
                tools.Children.Add(Commands(ActionButton("Read WinGet", () => Inventory(false)), ActionButton("Compare PC", () => Inventory(true)), appVersions));
                tools.Children.Add(sourceAgreement);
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
            tools.Children.Add(Row(subset, filter, ActionButton("Review plan", () => { GoTo(3); return Task.CompletedTask; })));
            tools.Children.Add(Row(ActionButton("Select matches", () => SelectMatches(true)), count,
                Commands(ActionButton("Clear matches", () => SelectMatches(false)), ActionButton("Clear all", () => SelectMatches(false, true)))));
            var grid = new Grid { RowSpacing = 10 };
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            grid.RowDefinitions.Add(new RowDefinition());
            Grid.SetRow(scroll, 1);
            var toolbar = new ScrollViewer { Content = tools, Padding = new(0, 0, 10, 0) };
            grid.SizeChanged += (_, args) => toolbar.MaxHeight = Math.Max(170, args.NewSize.Height - 135);
            grid.Children.Add(toolbar);
            grid.Children.Add(scroll);
            filter.TextChanged += (_, _) => Render(true);
            subset.SelectionChanged += (_, _) => Render(true);
            AddPage(fields ? "Preferences" : "Applications", fields ? "\uE713" : "\uE71D", grid, async () =>
            {
                currentFilter = filter;
                if (fields) await Profiles();
                Render();
            }, fields ? null : Commands(ActionButton("Compare export", () => Open(true)), ActionButton("Open JSON", () => Open(false), true)));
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

        Task Transfer()
        {
            home.Children.Clear();
            home.Children.Add(Card(new StackPanel { Spacing = 8, Children = {
                Heading("Collect on the old PC"),
                Note("Choose applications and supported preferences. Review the list and save only the entries you want to move."),
                Commands(ActionButton("Read WinGet…", () => ReadInventory(false), true),
                    ActionButton("Choose profiles", () => { chooseProfiles?.Invoke(); return Task.CompletedTask; }))
            }}));
            home.Children.Add(Card(new StackPanel { Spacing = 8, Children = {
                Heading("Review on the new PC"),
                Note("Open or drop one Migration transfer or WinGet export. Compare installed apps, review missing packages and preview settings separately. Opening a file never applies it."),
                Commands(ActionButton("Open JSON", OpenTransfer, true),
                    ActionButton("Compare PC…", () => ReadInventory(true)),
                    ActionButton("Review plan", () => { GoTo(3); return Task.CompletedTask; }))
            }}));
            int packages = apps.Count(p => p.Selected), values = prefs.Count(p => p.Selected);
            if (apps.Count + prefs.Count > 0)
            {
                var stem = new TextBox { Header = name.Header, Text = name.Text, MaxLength = name.MaxLength };
                stem.TextChanged += (_, _) => name.Text = stem.Text;
                var details = new StackPanel { Spacing = 8, Children = {
                    Heading($"{packages:N0} applications  ·  {values:N0} preferences chosen"),
                    Note(appVersions.IsChecked == true ? "Keep recorded versions where available." : "Request the latest available package versions."),
                    Commands(ActionButton("Applications", () => { GoTo(1); return Task.CompletedTask; }),
                        ActionButton("Preferences", () => { GoTo(2); return Task.CompletedTask; }))
                }};
                if (packages + values > 0)
                {
                    details.Children.Add(stem);
                    var save = Commands(ActionButton("Save transfer", () => Save("transfer"), true),
                        ActionButton("Save checklist", () => Save("checklist")));
                    if (packages > 0) save.Children.Add(ActionButton("WinGet JSON", () => Save("winget")));
                    details.Children.Add(save);
                }
                home.Children.Add(Card(details));
            }
            if (savedPath is string path)
                home.Children.Add(Card(new StackPanel { Spacing = 6, Children = {
                    Note($"Last saved: {path}"),
                    Commands(ActionButton("Show file in Explorer", async () =>
                    {
                        var latest = await Request(new { op = "reveal" });
                        if (latest.GetProperty("path").GetString() != path) throw new InvalidOperationException("Choose the latest saved file.");
                        var folder = await StorageFolder.GetFolderFromPathAsync(Path.GetDirectoryName(path)!);
                        var options = new FolderLauncherOptions();
                        options.ItemsToSelect.Add(await folder.GetFileAsync(Path.GetFileName(path)));
                        if (!await Launcher.LaunchFolderAsync(folder, options)) throw new InvalidOperationException("The saved file could not be shown.");
                    }), ActionButton("Dismiss", () => { savedPath = null; return Transfer(); }))
                }}));
            home.Children.Add(Note("Transfers and reports are unencrypted. Keep them private. Sign in again on the destination; accounts and documents aren't transferred."));
            return Task.CompletedTask;
        }

        var reviewImports = ActionButton("Review WinGet imports", PrepareInstall);
        var previewPreferences = ActionButton("Preview on this PC", () => Preview(new { op = "preview", selection = Selection() }));

        async Task Review()
        {
            int version = revision;
            int packages = apps.Count(p => p.Selected), values = prefs.Count(p => p.Selected);
            summary.Text = $"{packages:N0} applications  ·  {values:N0} preferences";
            outline.Children.Clear();
            exact.IsEnabled = packages > 0;
            reviewImports.IsEnabled = previewPreferences.IsEnabled = false;
            if (packages + values == 0)
            {
                outline.Children.Add(Note("Choose packages or preferences before saving a plan."));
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
                outline.Children.Add(Heading($"{queue.Length:N0} imports  ·  {fixedVersions:N0} recorded versions  ·  {queue.Length - fixedVersions:N0} latest"));
                outline.Children.Add(Note(detected == null
                    ? "Use Compare PC to skip detected packages. Comparing a file does not skip any imports."
                    : $"{packages - queue.Length:N0} already present and skipped for imports only."));
            }
            if (values > 0) outline.Children.Add(Note("Open each target app once and close it before previewing the exact file and preference changes."));
            string[] lines = result.GetProperty("checklist").GetString()!.Split("\r\n");
            outline.Children.Add(Note(string.Join(Environment.NewLine, lines.Take(140))));
            if (lines.Length > 140) outline.Children.Add(Caption("Preview shortened. Choose Selected on each page to review all entries."));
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
            var list = new ListView { ItemsSource = packages, MaxHeight = 285 };
            var full = Note("Select an entry to see its full ID and version.");
            list.SelectionChanged += (_, _) => full.Text = list.SelectedItem as string ?? "";
            AutomationProperties.SetName(list, "Reviewed WinGet imports");
            var trust = new CheckBox { Content = "I reviewed and trust these package IDs and versions." };
            var agreements = new CheckBox { Content = "Accept source and package agreements for this run." };
            reviewBody.Children.Clear();
            reviewBody.Children.Add(Heading($"{packages.Length:N0} WinGet imports"));
            reviewBody.Children.Add(Note(pcComparison.HasValue
                ? $"{data.GetProperty("skipped")} selected packages were detected on this PC and will be skipped."
                : "No PC comparison. The review includes every selected package."));
            reviewBody.Children.Add(Note("Only the standard community source is used. WinGet imports one package at a time without upgrades. Third-party installers can use the network, download dependencies or request permission."));
            reviewBody.Children.Add(Card(list));
            reviewBody.Children.Add(full);
            reviewBody.Children.Add(agreements);
            reviewBody.Children.Add(trust);
            reviewBody.Children.Add(ActionButton("Start imports…", async () =>
            {
                if (trust.IsChecked != true || version != revision)
                    throw new InvalidOperationException("Review and acknowledge the current package list.");
                bool agree = agreements.IsChecked == true;
                if (!await ConfirmAsync("Install with WinGet?", $"Import {packages.Length:N0} reviewed community packages, without requesting upgrades?\n\nAccept source and package agreements: {(agree ? "Yes" : "No")}.\nStarting imports can change this PC.", "Start imports")) return;
                await Execute(new { op = "install", ticket = data.GetProperty("ticket").GetUInt64(), agree, reviewed = true, confirmed = true }, true);
            }));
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
            var fields = new StackPanel { Spacing = 6 };
            var count = Label("");
            static string Delta(JsonElement row) =>
                $"{row.GetProperty("key")}: {row.GetProperty("before")}  →  {row.GetProperty("after")}";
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
                }
                bool changed = row.GetProperty("changed").GetBoolean();
                string title = row.GetProperty("problem").GetString() is string reason
                    ? $"{row.GetProperty("key")}  ·  {reason}" : Delta(row) + (changed ? "" : "  ·  Unchanged");
                var toggle = new CheckBox { Content = new TextBlock { Text = title, TextWrapping = TextWrapping.Wrap },
                    IsEnabled = changed, HorizontalAlignment = HorizontalAlignment.Stretch };
                AutomationProperties.SetName(toggle, $"{app}: {title}");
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
                    foreach (var row in group) lines.Children.Add(Note(Delta(row)));
                }
                final.Children.Add(Card(new ScrollViewer { Content = lines, MaxHeight = 225 }));
                var acknowledged = new CheckBox { Content = "I reviewed these changes and closed the target applications." };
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
            reviewBody.Children.Add(Commands(ActionButton("Only unset", () => Select(true, true)),
                ActionButton("All changes", () => Select(true)), ActionButton("Clear", () => Select(false))));
            reviewBody.Children.Add(Card(new ScrollViewer { Content = fields, MaxHeight = 290 }));
            reviewBody.Children.Add(Row(ActionButton("Review changes", FinalReview, true), count, new Grid()));
            reviewBody.Children.Add(final);
            GoTo(6);
        }

        void ShowBackups(JsonElement data, int page)
        {
            backupBody.Children.Clear();
            var items = data.GetProperty("rows").EnumerateArray().ToArray();
            backupBody.Children.Add(Label($"{items.Length} local undo records  ·  {data.GetProperty("skipped")} skipped"));
            foreach (var record in items.Skip(page * 20).Take(20))
            {
                long when = record.GetProperty("when").GetInt64();
                string date = when is >= 0 and <= 253402300799999 ? DateTimeOffset.FromUnixTimeMilliseconds(when).ToLocalTime().ToString("G") : "Date unavailable";
                backupBody.Children.Add(Card(new StackPanel { Spacing = 7, Children = {
                    Label($"{record.GetProperty("app")}  ·  {date}"),
                    Note(string.Join("\n", record.GetProperty("values").EnumerateArray().Select(v => v.GetString()))),
                    ActionButton("Preview undo", () => Preview(new { op = "undo", generation = data.GetProperty("generation").GetUInt64(), index = record.GetProperty("index").GetInt32() }))
                }}));
            }
            var buttons = Commands();
            if (page > 0) buttons.Children.Add(ActionButton("Previous", () => { ShowBackups(data, page - 1); return Task.CompletedTask; }));
            if ((page + 1) * 20 < items.Length) buttons.Children.Add(ActionButton("Next", () => { ShowBackups(data, page + 1); return Task.CompletedTask; }));
            backupBody.Children.Add(buttons);
        }

        Task ShowActivity(int page)
        {
            activity.Children.Clear();
            if (attempted != 0) activity.Children.Add(Heading($"{attempted:N0} operations attempted  ·  {problems:N0} reported a problem"));
            activity.Children.Add(Note("Results stay in this session. Compare the PC again after imports. Check Backups for per-application recovery."));
            activity.Children.Add(Commands(ActionButton("Compare PC…", () => ReadInventory(true)),
                ActionButton("Backups", () => { GoTo(4); return Task.CompletedTask; }),
                ActionButton("Run plan", () => { GoTo(3); return Task.CompletedTask; })));
            if (history.Count == 0) activity.Children.Add(Heading("No operations recorded yet."));
            int retry = apps.Count(app => failed.Contains(app.Key));
            if (retry > 0) activity.Children.Add(ActionButton($"Select {retry} failed packages for review", async () =>
            {
                if (!await ConfirmAsync("Replace the application selection?", "Only failed IDs still present in this plan will be selected. This does not start another import.", "Select failed")) return;
                foreach (var app in apps) app.Selected = failed.Contains(app.Key);
                Changed();
                showFailed?.Invoke();
            }));
            foreach (var (title, detail) in history.Skip(page * 30).Take(30))
                activity.Children.Add(Card(new StackPanel { Spacing = 5, Children = {
                    Label(title), Note(detail), ActionButton("Copy result", () =>
                    {
                        var package = new DataPackage();
                        package.SetText($"{title}\n{detail}");
                        Clipboard.SetContent(package);
                        Notify("Result copied.");
                        return Task.CompletedTask;
                    })
                }}));
            var buttons = Commands();
            if (page > 0) buttons.Children.Add(ActionButton("Previous", () => ShowActivity(page - 1)));
            if ((page + 1) * 30 < history.Count) buttons.Children.Add(ActionButton("Next", () => ShowActivity(page + 1)));
            activity.Children.Add(buttons);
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

        AddPage("Transfer", "\uE8AB", Page(home, "Move to a new PC"), Transfer, ActionButton("Start over", Reset));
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
        review.Children.Add(Activity());
        review.Children.Add(Card(new StackPanel { Spacing = 10, Children = {
            summary, exact,
            Note("Review imports and preference changes separately. Opening a transfer never installs software or writes settings."),
            Commands(ActionButton("Edit apps", () => { GoTo(1); return Task.CompletedTask; }),
                ActionButton("Compare PC…", () => ReadInventory(true)),
                ActionButton("Edit preferences", () => { GoTo(2); return Task.CompletedTask; })),
            Commands(reviewImports, previewPreferences),
            name, Commands(ActionButton("Save transfer", () => Save("transfer"), true),
                ActionButton("WinGet JSON", () => Save("winget")), ActionButton("Save checklist", () => Save("checklist")))
        }}));
        review.Children.Add(Card(outline));
        AddPage("Run plan", "\uE9D5", new ScrollViewer { Content = review, Padding = new(0, 0, 10, 0) }, Review,
            ActionButton("Clear plan", Reset));
        ScrollViewer Page(StackPanel content, string explanation) => new()
        {
            Content = new StackPanel { Spacing = 10, Children = { Activity(), Note(explanation), content } }, Padding = new(0, 0, 10, 0)
        };
        AddPage("Backups", "\uE81C", Page(backupBody, "Read undo records from this preview’s local data folder. Only approved previous values are stored, not entire profiles."),
            commands: ActionButton("Read backups", async () =>
            {
                var data = await Request(new { op = "backups" });
                reviewBody.Children.Clear();
                ShowBackups(data, 0);
            }, true));
        AddPage("Activity", "\uE9D9", Page(activity, "Session activity"), () => ShowActivity(0));
        AddPage("Review", "\uE7C3", Page(reviewBody, "Start a review from Run plan or Backups. Changing a selection invalidates the review."),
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

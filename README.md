<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Migration: Recreate your selected apps and settings on a new PC"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Migration</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Migration/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Migration/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Migration/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Migration/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#collect-on-the-old-pc">Collect on the old PC</a> &middot; <a href="#shortcuts">Shortcuts</a> &middot; <a href="#privacy-and-limitations">Privacy</a> &middot; <a href="#build">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Migration/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Migration creates a portable Windows setup plan from the applications and preferences you choose. Move the plan to another PC, review differences and run each stage separately. Opening a file never installs software or changes a setting.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Migration/releases/latest/download/Migration-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Migration/releases/latest/download/Migration-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Migration/releases/latest/download/Migration-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Migration/releases/latest/download/Migration-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Migration** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Migration.exe`. Keep `rusty-migration-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Migration.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Migration-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Migration/releases/latest/download/SHA256SUMS.txt) from the same release.

## Collect on the old PC

1. Choose **Read WinGet** to export package IDs and versions from the built-in `winget` community source. This needs Microsoft's App Installer with the `winget.exe` app execution alias enabled. WinGet may update sources online. You can also open an existing WinGet JSON export.
2. In **Applications**, search by package ID and select individual entries or the filtered list. Enable **Keep known versions** if you want the recorded versions instead of the latest available releases. Unusable or unknown versions fall back to latest.
3. Choose **Read preferences** and explicitly select profiles. Check the profile notes and select the settings to take. A successful new collection replaces the corresponding in-memory list, not the original files.
4. Under **Run plan**, **Save transfer** writes selected apps and preferences to a new JSON file. **WinGet JSON** exports just the selected packages in WinGet's import format. **Save checklist** creates a readable text plan, not a script. Use a new filename each time.

## Review and install on the new PC

Open or drop one JSON file. A Migration transfer preselects the saved choices; a WinGet export fills the application list for manual selection. Use **Compare PC** to check which IDs the local WinGet export already detects. Review the application list and version policy before starting imports.

Migration regenerates the package list for the standard source and starts WinGet directly, one reviewed `import` at a time, with `--no-upgrade` and `--disable-interactivity`. It doesn't run commands supplied in a file. Agreement acceptance is optional and explicit for each operation. Only accept agreements you understand. Third-party installers can download dependencies or request Windows permission. **Activity** shows each result; compare again to verify, select failed packages for retry or uncheck version matching if a release is no longer available.

## Preview settings and undo changes

Install and open each target app once, then close it. Under **Run plan**, choose **Preview on this PC**. Compare current and proposed values, use **Only unset** to avoid overriding existing options, or choose individual changes. The final review shows the exact destination files, including any that will be created. No write takes place until you confirm.

Migration validates and stages each product's settings separately. It saves and verifies a local undo record first, rechecks that the reviewed file hasn't changed, replaces it and verifies the result. Other settings and comments are retained. If an app fails, inspect **Activity**; other apps may already have succeeded. **Backups → Read backups** lists prior values. Preview and confirm an undo just like a normal change. Restoring “Not set” removes the corresponding key; a newly created settings file can remain empty.

## Privacy and limitations

Local profile reading, transfer files, preview and undo work offline. WinGet export, comparison and installation can use the network. Transfer files and checklists are **unencrypted**. They contain package IDs, optional versions and selected preferences. Protect them accordingly. `%LOCALAPPDATA%\Rusty\Migration.WinUI` holds appearance data, transient WinGet requests and local undo records. Activity is session-only. Undo records contain only approved prior values, not full profiles. The application does not migrate documents, browser data, secrets, keys, licenses, sign-ins, scripts or arbitrary strings.

Supported files are the default user settings of VS Code, VS Code Insiders, VSCodium, Windows Terminal (stable, Preview and unpackaged), Sublime Text (current and 3) and Zed. Only explicitly set, approved display, editing and layout values are offered. Custom themes, nested profiles, extensions, paths, machine policy, portable layouts and unsupported values are not transferred. Use local UTF-8 JSON or JSON with comments, up to 2 MiB per profile. Transfers are limited to 8 MiB, 5,000 applications and 250 preferences. Redirected network locations, junctions and placeholders are unsupported.

WinGet cannot identify every installed program. Store-only, custom-source, unrecognized and unsupported package IDs stay outside the plan. This is not a disk clone, account transfer or software uninstaller. Verify package publishers and sign in separately. Keep independent backups.

## Shortcuts

**Ctrl+O** open JSON · **Ctrl+S** save transfer · **Ctrl+F** focus list search · **Alt+1–6** navigate · **Ctrl+B** toggle sidebar · **Esc** dismiss a dialog or request a stop after the current operation.

## Troubleshooting

- If WinGet can't start, update Microsoft App Installer and verify the `winget.exe` execution alias. If imports fail, check connectivity, source agreements, architecture, requested version and WinGet logs. Migration waits for an active installer or file transaction to finish when stopping or closing.
- If a profile isn't found, open the application once under the destination Windows account. Close it and refresh the preview. Resolve malformed JSON, duplicate top-level keys or changed files in the original app first.
- If an undo record cannot be saved, no preference is changed for that product. Check available space and write access. Read **Activity** for individual errors and **Backups** for recovery.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

From Hub or a shortcut, `Migration.exe --handoff "C:\Example\Transfer.json"` uses the same import flow as a drop. Review one transfer plan or WinGet JSON export. No installation or setting change is started.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Migration.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyMigration.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Migration.exe` in the build output. Keep `rusty-migration-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust MSVC, Visual Studio C++ build tools and the Windows SDK. Run `cargo test --locked` and `.\release.ps1 -Architecture x64` or `.\release.ps1 -Architecture arm64` from this directory. Cross-building needs the matching Rust target and MSVC libraries. Native artifacts are written to `dist`.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.

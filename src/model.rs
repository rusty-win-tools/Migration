use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Product {
    Code,
    Insiders,
    Codium,
    Terminal,
    TerminalPreview,
    TerminalUnpackaged,
    Sublime,
    Sublime3,
    Zed,
}

#[derive(Clone)]
pub struct Locations {
    pub roaming: PathBuf,
    pub local: PathBuf,
    pub data: PathBuf,
}

impl Locations {
    pub fn settings(&self, app: Product) -> PathBuf {
        use Product::*;
        match app {
            Code => self.roaming.join(r"Code\User\settings.json"),
            Insiders => self.roaming.join(r"Code - Insiders\User\settings.json"),
            Codium => self.roaming.join(r"VSCodium\User\settings.json"),
            Terminal => self
                .local
                .join(r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json"),
            TerminalPreview => self.local.join(
                r"Packages\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json",
            ),
            TerminalUnpackaged => self.local.join(r"Microsoft\Windows Terminal\settings.json"),
            Sublime => self
                .roaming
                .join(r"Sublime Text\Packages\User\Preferences.sublime-settings"),
            Sublime3 => self
                .roaming
                .join(r"Sublime Text 3\Packages\User\Preferences.sublime-settings"),
            Zed => self.roaming.join(r"Zed\settings.json"),
        }
    }
}

enum Rule {
    Toggle,
    Number(i64, i64),
    Choice(&'static [&'static str]),
}

use Rule::*;
type Fields = &'static [(&'static str, Rule)];

const CODE: Fields = &[
    ("editor.fontSize", Number(6, 72)),
    ("editor.lineHeight", Number(0, 120)),
    ("editor.tabSize", Number(1, 16)),
    ("editor.insertSpaces", Toggle),
    ("editor.detectIndentation", Toggle),
    ("editor.minimap.enabled", Toggle),
    ("editor.stickyScroll.enabled", Toggle),
    ("editor.smoothScrolling", Toggle),
    ("editor.mouseWheelZoom", Toggle),
    ("editor.fontLigatures", Toggle),
    ("editor.bracketPairColorization.enabled", Toggle),
    (
        "editor.lineNumbers",
        Choice(&["off", "on", "relative", "interval"]),
    ),
    (
        "editor.wordWrap",
        Choice(&["off", "on", "wordWrapColumn", "bounded"]),
    ),
    ("editor.wordWrapColumn", Number(20, 500)),
    (
        "editor.renderWhitespace",
        Choice(&["none", "boundary", "selection", "trailing", "all"]),
    ),
    (
        "editor.cursorStyle",
        Choice(&[
            "line",
            "block",
            "underline",
            "line-thin",
            "block-outline",
            "underline-thin",
        ]),
    ),
    ("window.zoomLevel", Number(-4, 6)),
    ("workbench.sideBar.location", Choice(&["left", "right"])),
    (
        "workbench.colorTheme",
        Choice(&[
            "Dark Modern",
            "Light Modern",
            "Default Dark Modern",
            "Default Light Modern",
            "Default Dark+",
            "Default Light+",
            "Default High Contrast",
            "Default High Contrast Light",
            "Monokai",
            "Solarized Dark",
            "Solarized Light",
        ]),
    ),
    (
        "workbench.activityBar.location",
        Choice(&["default", "top", "bottom", "hidden"]),
    ),
    ("explorer.compactFolders", Toggle),
    ("breadcrumbs.enabled", Toggle),
    ("terminal.integrated.fontSize", Number(6, 72)),
    ("terminal.integrated.cursorBlinking", Toggle),
];
const TERMINAL: Fields = &[
    ("alwaysShowTabs", Toggle),
    ("showTabsInTitlebar", Toggle),
    ("showTerminalTitleInTitlebar", Toggle),
    ("useAcrylicInTabRow", Toggle),
    ("confirmCloseAllTabs", Toggle),
    ("disableAnimations", Toggle),
    ("centerOnLaunch", Toggle),
    ("snapToGridOnResize", Toggle),
    ("focusFollowMouse", Toggle),
    ("theme", Choice(&["system", "dark", "light"])),
    ("tabWidthMode", Choice(&["equal", "titleLength", "compact"])),
    ("tabSwitcherMode", Choice(&["mru", "inOrder", "disabled"])),
    ("initialCols", Number(20, 400)),
    ("initialRows", Number(5, 200)),
];
const SUBLIME: Fields = &[
    ("font_size", Number(6, 72)),
    ("tab_size", Number(1, 16)),
    ("translate_tabs_to_spaces", Toggle),
    ("detect_indentation", Toggle),
    ("line_numbers", Toggle),
    ("relative_line_numbers", Toggle),
    ("highlight_line", Toggle),
    ("word_wrap", Toggle),
    ("wrap_width", Number(0, 500)),
    ("gutter", Toggle),
    ("draw_indent_guides", Toggle),
    ("draw_white_space", Choice(&["none", "selection", "all"])),
    ("scroll_past_end", Toggle),
    ("smooth_scrolling", Toggle),
    ("show_tab_close_buttons", Toggle),
    ("show_encoding", Toggle),
    ("show_line_endings", Toggle),
    (
        "caret_style",
        Choice(&["smooth", "phase", "blink", "wide", "solid"]),
    ),
];
const ZED: Fields = &[
    ("ui_font_size", Number(6, 72)),
    ("buffer_font_size", Number(6, 72)),
    ("tab_size", Number(1, 16)),
    ("hard_tabs", Toggle),
    ("relative_line_numbers", Toggle),
    ("cursor_blink", Toggle),
    (
        "show_whitespaces",
        Choice(&["all", "selection", "none", "boundary", "trailing"]),
    ),
    (
        "soft_wrap",
        Choice(&["none", "editor_width", "preferred_line_length", "bounded"]),
    ),
    ("preferred_line_length", Number(20, 500)),
    ("vertical_scroll_margin", Number(0, 40)),
    (
        "scroll_beyond_last_line",
        Choice(&["off", "one_page", "vertical_scroll_margin"]),
    ),
];

impl Product {
    pub const ALL: [Self; 9] = [
        Self::Code,
        Self::Insiders,
        Self::Codium,
        Self::Terminal,
        Self::TerminalPreview,
        Self::TerminalUnpackaged,
        Self::Sublime,
        Self::Sublime3,
        Self::Zed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Code => "VS Code",
            Self::Insiders => "VS Code Insiders",
            Self::Codium => "VSCodium",
            Self::Terminal => "Windows Terminal",
            Self::TerminalPreview => "Terminal Preview",
            Self::TerminalUnpackaged => "Terminal (unpackaged)",
            Self::Sublime => "Sublime Text",
            Self::Sublime3 => "Sublime Text 3",
            Self::Zed => "Zed",
        }
    }

    fn rules(self) -> Fields {
        match self {
            Self::Code | Self::Insiders | Self::Codium => CODE,
            Self::Terminal | Self::TerminalPreview | Self::TerminalUnpackaged => TERMINAL,
            Self::Sublime | Self::Sublime3 => SUBLIME,
            Self::Zed => ZED,
        }
    }
    pub fn keys(self) -> impl Iterator<Item = &'static str> {
        self.rules().iter().map(|(key, _)| *key)
    }
    pub fn accepts(self, key: &str, value: Option<&Value>) -> bool {
        let Some((_, rule)) = self.rules().iter().find(|(name, _)| *name == key) else {
            return false;
        };
        let Some(value) = value else { return true };
        match rule {
            Toggle => value.is_boolean(),
            Number(min, max) => value.as_i64().is_some_and(|n| (*min..=*max).contains(&n)),
            Choice(options) => value.as_str().is_some_and(|s| options.contains(&s)),
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Preference {
    pub app: Product,
    pub key: String,
    pub value: Option<Value>,
}

pub fn display(value: &Option<Value>) -> String {
    value
        .as_ref()
        .map_or_else(|| "Not set".into(), Value::to_string)
}

pub fn validate_preferences(settings: &[Preference], backup: bool) -> Result<()> {
    let mut unique = BTreeSet::new();
    ensure!(settings.len() <= 250, "Too many settings");
    for p in settings {
        ensure!(
            (backup || p.value.is_some()) && p.app.accepts(&p.key, p.value.as_ref()),
            "Unsupported or unsafe preference. Only approved keys and values can be transferred"
        );
        ensure!(unique.insert((p.app, &p.key)), "Duplicate setting in plan");
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub id: String,
    pub version: Option<String>,
}

pub fn valid_id(id: &str) -> bool {
    (3..=128).contains(&id.len())
        && id.contains('.')
        && id.split('.').all(|p| {
            !p.is_empty()
                && p.as_bytes()[0].is_ascii_alphanumeric()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-+".contains(&b))
        })
}

pub fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 80
        && v.as_bytes()[0].is_ascii_alphanumeric()
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+_-".contains(&b))
        && !matches!(v.to_ascii_lowercase().as_str(), "unknown" | "latest")
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Transfer {
    pub format: String,
    pub packages: Vec<Package>,
    pub preferences: Vec<Preference>,
}

impl Transfer {
    pub const FORMAT: &str = "rusty-migration-1";
    pub fn validate(&self) -> Result<()> {
        ensure!(self.format == Self::FORMAT, "Unsupported transfer format");
        ensure!(
            !self.packages.is_empty() || !self.preferences.is_empty(),
            "Choose at least one application or preference"
        );
        ensure!(self.packages.len() <= 5000, "Too many packages");
        let mut seen = BTreeSet::new();
        for pkg in &self.packages {
            ensure!(
                valid_id(&pkg.id) && pkg.version.as_deref().is_none_or(valid_version),
                "Unsupported WinGet ID or version"
            );
            ensure!(
                seen.insert(pkg.id.to_ascii_lowercase()),
                "Duplicate application"
            );
        }
        validate_preferences(&self.preferences, false)
    }

    pub fn checklist(&self) -> Result<String> {
        self.validate()?;
        let mut lines = vec![
            "Rusty Migration   |   Move checklist".to_owned(),
            "1. On the destination, install or update Microsoft App Installer. Keep the transfer JSON private.".into(),
            "2. Open that JSON in Migration. Compare this PC. Review the following WinGet packages; existing installations are not upgraded.".into(),
        ];
        for pkg in &self.packages {
            lines.push(format!(
                "[ ] {}   {}",
                pkg.id,
                pkg.version.as_deref().unwrap_or("Latest available")
            ));
        }
        lines.push("3. Open each target app once, close it, preview these preferences and review any conflicts before applying.".into());
        for p in &self.preferences {
            lines.push(format!(
                "[ ] {}   |   {}   =   {}",
                p.app.name(),
                p.key,
                display(&p.value)
            ));
        }
        lines.push("4. Reopen and verify. Use Backups in Migration to undo supported setting changes. Sign in separately; no credentials or licenses are carried.".into());
        Ok(lines.join("\r\n"))
    }
}

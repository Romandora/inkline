//! Reader themes (docs/02 §2.3): the CSS variables and overrides injected into every chapter.
//!
//! The theme only touches the presentation layer of the sanitized document. It never edits the
//! book: it is a single `<style>` element appended to `<head>`.

use serde::{Deserialize, Serialize};

use crate::error::InklineError;

/// One of the three restrained themes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Darkline-inspired dark (the default).
    #[default]
    Dark,
    /// Warm paper.
    Sepia,
    /// Pure white.
    Light,
}

/// Font stack offered to the reader.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontPreset {
    /// Serif, with CJK fallbacks.
    #[default]
    Serif,
    /// Sans-serif, with CJK fallbacks.
    Sans,
    /// Monospace.
    Mono,
}

struct Palette {
    background: &'static str,
    text: &'static str,
    text_secondary: &'static str,
    link: &'static str,
}

impl ThemeMode {
    fn palette(self) -> Palette {
        match self {
            Self::Dark => Palette {
                background: "#16171A",
                text: "#E4E6EB",
                text_secondary: "#8E939E",
                link: "#5B8DEF",
            },
            Self::Sepia => Palette {
                background: "#F6F1E5",
                text: "#362E24",
                text_secondary: "#7A6E5D",
                link: "#9E6B3B",
            },
            Self::Light => Palette {
                background: "#FFFFFF",
                text: "#1C1E21",
                text_secondary: "#606770",
                link: "#2563EB",
            },
        }
    }
}

impl FontPreset {
    fn stack(self) -> &'static str {
        match self {
            Self::Serif => {
                "\"Source Han Serif SC\", \"Noto Serif CJK SC\", \"Songti SC\", SimSun, serif"
            }
            Self::Sans => {
                "\"Source Han Sans SC\", \"Noto Sans CJK SC\", \"PingFang SC\", \"Microsoft YaHei\", sans-serif"
            }
            Self::Mono => "\"Cascadia Mono\", Consolas, \"Courier New\", monospace",
        }
    }
}

/// Resolved colors and typography of one reading theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReaderTheme {
    /// Which preset this theme is based on.
    pub mode: ThemeMode,
    /// Page background (`#rrggbb`).
    pub background: String,
    /// Body text color.
    pub text: String,
    /// Muted text color.
    pub text_secondary: String,
    /// Link color.
    pub link: String,
    /// Font stack.
    pub font: FontPreset,
    /// Body font size in CSS pixels.
    pub font_size_px: u16,
    /// Body line height (unitless).
    pub line_height: f32,
    /// Maximum line length of the text column, in `ch`.
    pub max_width_ch: u16,
    /// Horizontal page margin in CSS pixels.
    pub margin_px: u32,
}

impl Default for ReaderTheme {
    fn default() -> Self {
        Self {
            mode: ThemeMode::Dark,
            background: "#16171A".to_owned(),
            text: "#E4E6EB".to_owned(),
            text_secondary: "#8E939E".to_owned(),
            link: "#5B8DEF".to_owned(),
            font: FontPreset::Serif,
            font_size_px: 18,
            line_height: 1.75,
            max_width_ch: 68,
            margin_px: 24,
        }
    }
}

impl ReaderTheme {
    /// Builds a theme from a preset with the given typography. Out-of-range values are rejected
    /// rather than clamped, so a corrupt stored setting surfaces as an error.
    pub fn new(
        mode: ThemeMode,
        font: FontPreset,
        font_size_px: u16,
        line_height: f32,
        max_width_ch: u16,
    ) -> Result<Self, InklineError> {
        let palette = mode.palette();
        let theme = Self {
            mode,
            background: palette.background.to_owned(),
            text: palette.text.to_owned(),
            text_secondary: palette.text_secondary.to_owned(),
            link: palette.link.to_owned(),
            font,
            font_size_px,
            line_height,
            max_width_ch,
            margin_px: 24,
        };
        theme.validate()?;
        Ok(theme)
    }

    /// The stylesheet for this theme, ready to be injected as the `#inkline-theme` style element.
    pub fn to_css(&self) -> Result<String, InklineError> {
        self.validate()?;
        let font = self.font.stack();
        Ok(format!(
            ":root{{--inkline-bg:{bg};--inkline-fg:{fg};--inkline-fg-muted:{muted};--inkline-link:{link}}}\
             html{{background:{bg}!important}}\
             body{{background-color:{bg}!important;color:{fg}!important;font-family:{font}!important;\
             font-size:{size}px!important;line-height:{lh}!important;max-width:{width}ch;\
             margin:0 auto;padding:{margin}px}}\
             a{{color:{link}}}\
             img,svg,video{{max-width:100%!important;height:auto}}",
            bg = self.background,
            fg = self.text,
            muted = self.text_secondary,
            link = self.link,
            font = font,
            size = self.font_size_px,
            lh = self.line_height,
            width = self.max_width_ch,
            margin = self.margin_px,
        ))
    }

    fn validate(&self) -> Result<(), InklineError> {
        for (what, color) in [
            ("background", &self.background),
            ("text", &self.text),
            ("text_secondary", &self.text_secondary),
            ("link", &self.link),
        ] {
            let bytes = color.as_bytes();
            let is_hex_color = bytes.len() == 7
                && bytes[0] == b'#'
                && bytes[1..].iter().all(|b| b.is_ascii_hexdigit());
            if !is_hex_color {
                return Err(InklineError::InvalidArgument(format!(
                    "theme {what} color must be #rrggbb, got {color:?}"
                )));
            }
        }
        if !(8..=96).contains(&self.font_size_px) {
            return Err(InklineError::InvalidArgument(
                "font size must be between 8 and 96 px".to_owned(),
            ));
        }
        if !(0.8..=4.0).contains(&self.line_height) {
            return Err(InklineError::InvalidArgument(
                "line height must be between 0.8 and 4.0".to_owned(),
            ));
        }
        if !(20..=200).contains(&self.max_width_ch) {
            return Err(InklineError::InvalidArgument(
                "line width must be between 20 and 200 ch".to_owned(),
            ));
        }
        Ok(())
    }
}

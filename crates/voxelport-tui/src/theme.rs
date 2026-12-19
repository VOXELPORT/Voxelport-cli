//! Colours and symbols. One place, so the whole app keeps one look: VoxelPort green on the terminal's own background.
//! With `NO_COLOR` set (https://no-color.org) every style is plain, and the app still reads well, because nothing is
//! said by colour alone: each status also has a word and a symbol.

use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;

/// VoxelPort's green (#5FAE3B, as on voxelport.in).
const GREEN: Color = Color::Rgb(95, 174, 59);
const GREEN_DIM: Color = Color::Rgb(46, 92, 30);
const AMBER: Color = Color::Rgb(232, 176, 58);
const RED: Color = Color::Rgb(226, 85, 85);
const BLUE: Color = Color::Rgb(120, 160, 240);
const CYAN: Color = Color::Rgb(90, 200, 210);
const GREY: Color = Color::Rgb(128, 128, 128);
const LIGHT: Color = Color::Rgb(220, 220, 220);

fn colour() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()))
}

fn fg(c: Color) -> Style {
    if colour() { Style::new().fg(c) } else { Style::new() }
}

/// Rounded corners everywhere.
pub const BORDER: border::Set = border::ROUNDED;

pub fn accent() -> Style {
    fg(GREEN)
}
pub fn accent_bold() -> Style {
    accent().add_modifier(Modifier::BOLD)
}
pub fn dim() -> Style {
    fg(GREY)
}
pub fn text() -> Style {
    fg(LIGHT)
}
pub fn warn() -> Style {
    fg(AMBER)
}
pub fn bad() -> Style {
    fg(RED)
}
pub fn info() -> Style {
    fg(CYAN)
}
pub fn sleepy() -> Style {
    fg(BLUE)
}
pub fn border() -> Style {
    fg(GREY)
}
/// The border of whatever has the keys right now.
pub fn border_focus() -> Style {
    fg(GREEN)
}
pub fn title() -> Style {
    accent_bold()
}

/// The highlighted row of a list: green bar, or reversed text without colour.
pub fn selected() -> Style {
    if colour() { Style::new().bg(GREEN_DIM).fg(Color::White).add_modifier(Modifier::BOLD) } else { Style::new().add_modifier(Modifier::REVERSED) }
}

/// A key in the key hints, drawn like a little keycap.
pub fn keycap() -> Style {
    if colour() { Style::new().bg(GREEN_DIM).fg(Color::White).add_modifier(Modifier::BOLD) } else { Style::new().add_modifier(Modifier::BOLD) }
}

/// What a server is doing, as a symbol, a word and a colour.
pub struct Badge {
    pub symbol: &'static str,
    pub word: &'static str,
    pub style: Style,
}

pub fn badge(status: &str, asleep: bool) -> Badge {
    if asleep {
        return Badge { symbol: "☾", word: "ASLEEP", style: sleepy().add_modifier(Modifier::BOLD) };
    }
    match status {
        "online" => Badge { symbol: "●", word: "ONLINE", style: accent_bold() },
        "starting" | "preparing" | "restarting" => Badge { symbol: "◐", word: "STARTING", style: warn().add_modifier(Modifier::BOLD) },
        "stopping" => Badge { symbol: "◑", word: "STOPPING", style: warn().add_modifier(Modifier::BOLD) },
        "crashed" => Badge { symbol: "✕", word: "CRASHED", style: bad().add_modifier(Modifier::BOLD) },
        _ => Badge { symbol: "○", word: "STOPPED", style: dim() },
    }
}

/// How a console line is coloured. Only a guess from the text, so it never hides anything: it only tints it.
pub fn console_line(line: &str) -> Style {
    let has = |s: &str| line.contains(s);
    if line.starts_with("[VoxelPort]") {
        info()
    } else if has("ERROR") || has("FATAL") || has("SEVERE") || has("Exception") || has("Caused by:") {
        bad()
    } else if has("WARN") {
        warn()
    } else if has("joined the game") || has(" Done (") {
        accent()
    } else if has("left the game") || has("lost connection") {
        dim()
    } else {
        text()
    }
}

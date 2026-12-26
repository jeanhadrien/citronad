//! Lucide icon font codepoints (`assets/fonts/lucide.ttf`).
//!
//! Every glyph renders as a regular Bevy `Text` node with the `lucide` font,
//! batching into the text atlas and tinting with `TextColor`.

/// Semantic UI icons backed by `assets/fonts/lucide.ttf`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Play,
    Server,
    Trophy,
    User,
    Settings,
    Power,
    Zap,
    Swords,
    Shield,
    CircleDot,
    RefreshCw,
    Search,
    Plus,
    Save,
    Trash,
    X,
    Check,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    VolumeOn,
    VolumeOff,
    Keyboard,
    Palette,
    Sliders,
    Shuffle,
    Radio,
    Wifi,
    AlertTriangle,
    Lock,
    Globe,
    Terminal,
    FileCode,
    Copy,
    RotateCcw,
    BookOpen,
    Gamepad,
    Square,
    Eye,
    EyeOff,
    FolderOpen,
    Download,
}

impl Icon {
    /// Unicode glyph string in `assets/fonts/lucide.ttf`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Play => "\u{e13c}",
            Self::Server => "\u{e153}",
            Self::Trophy => "\u{e373}",
            Self::User => "\u{e19f}",
            Self::Settings => "\u{e154}",
            Self::Power => "\u{e140}",
            Self::Zap => "\u{e1b4}",
            Self::Swords => "\u{e2b4}",
            Self::Shield => "\u{e158}",
            Self::CircleDot => "\u{e345}",
            Self::RefreshCw => "\u{e145}",
            Self::Search => "\u{e151}",
            Self::Plus => "\u{e13d}",
            Self::Save => "\u{e14d}",
            Self::Trash => "\u{e18e}",
            Self::X => "\u{e1b2}",
            Self::Check => "\u{e06c}",
            Self::ChevronLeft => "\u{e06e}",
            Self::ChevronRight => "\u{e06f}",
            Self::ChevronDown => "\u{e06d}",
            Self::VolumeOn => "\u{e1ab}",
            Self::VolumeOff => "\u{e1ac}",
            Self::Keyboard => "\u{e284}",
            Self::Palette => "\u{e1dd}",
            Self::Sliders => "\u{e29a}",
            Self::Shuffle => "\u{e15e}",
            Self::Radio => "\u{e142}",
            Self::Wifi => "\u{e1ae}",
            Self::AlertTriangle => "\u{e193}",
            Self::Lock => "\u{e10b}",
            Self::Globe => "\u{e0e8}",
            Self::Terminal => "\u{e181}",
            Self::FileCode => "\u{e0c3}",
            Self::Copy => "\u{e09e}",
            Self::RotateCcw => "\u{e148}",
            Self::BookOpen => "\u{e05f}",
            Self::Gamepad => "\u{e0df}",
            Self::Square => "\u{e167}",
            Self::Eye => "\u{e0ba}",
            Self::EyeOff => "\u{e0bb}",
            Self::FolderOpen => "\u{e247}",
            Self::Download => "\u{e0b2}",
        }
    }

    /// Unicode codepoint in `assets/fonts/lucide.ttf`.
    pub fn codepoint(self) -> char {
        self.as_str().chars().next().unwrap_or('\u{fffd}')
    }
}

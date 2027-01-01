use ratatui::style::{Color, Modifier, Style};

const ACCENT: Color = Color::Rgb(122, 162, 247);
const ACCENT_BRIGHT: Color = Color::Rgb(184, 204, 255);
const TEXT: Color = Color::Rgb(214, 222, 240);
const MUTED: Color = Color::Rgb(122, 132, 160);
const FAINT: Color = Color::Rgb(72, 82, 110);
const CODE: Color = Color::Rgb(125, 207, 255);
const SUCCESS: Color = Color::Rgb(158, 206, 106);
const WARNING: Color = Color::Rgb(224, 175, 104);
const ERROR: Color = Color::Rgb(247, 118, 142);
const TOOL: Color = Color::Rgb(187, 154, 247);
const DIFF_ADD_BG: Color = Color::Rgb(24, 46, 34);
const DIFF_DEL_BG: Color = Color::Rgb(58, 30, 38);
const PANEL_BG: Color = Color::Rgb(20, 24, 38);

#[derive(Clone, Copy)]
pub(crate) struct Theme {
    pub color: bool,
}

impl Theme {
    pub fn new(color: bool) -> Self {
        Self { color }
    }

    fn colored(&self, color: Color) -> Style {
        if self.color {
            Style::default().fg(color)
        } else {
            Style::default()
        }
    }

    pub fn accent(&self) -> Style {
        if self.color {
            self.colored(ACCENT)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn accent_bold(&self) -> Style {
        self.accent().add_modifier(Modifier::BOLD)
    }

    pub fn heading(&self) -> Style {
        if self.color {
            self.colored(ACCENT_BRIGHT).add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        }
    }

    pub fn bold(&self) -> Style {
        Style::default().add_modifier(Modifier::BOLD)
    }

    pub fn dim(&self) -> Style {
        if self.color {
            self.colored(MUTED)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    }

    pub fn faint(&self) -> Style {
        if self.color {
            self.colored(FAINT)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    }

    pub fn code(&self) -> Style {
        if self.color {
            self.colored(CODE)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    }

    pub fn success(&self) -> Style {
        if self.color {
            self.colored(SUCCESS)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn warning(&self) -> Style {
        if self.color {
            self.colored(WARNING)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn error(&self) -> Style {
        if self.color {
            self.colored(ERROR)
        } else {
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        }
    }

    pub fn diff_added(&self) -> Style {
        if self.color {
            Style::default().fg(SUCCESS).bg(DIFF_ADD_BG)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn diff_removed(&self) -> Style {
        if self.color {
            Style::default().fg(ERROR).bg(DIFF_DEL_BG)
        } else {
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        }
    }

    pub fn panel_bg(&self) -> Style {
        if self.color {
            Style::default().bg(PANEL_BG)
        } else {
            Style::default()
        }
    }

    pub fn tool(&self) -> Style {
        if self.color {
            self.colored(TOOL)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn bullet(&self) -> Style {
        self.accent_bold()
    }

    pub fn user(&self) -> Style {
        if self.color {
            self.colored(TEXT).add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn pending(&self) -> Style {
        self.warning()
    }

    pub fn border(&self, focused: bool) -> Style {
        if focused { self.accent() } else { self.faint() }
    }

    pub fn cursor(&self) -> Style {
        self.accent_bold()
    }
}

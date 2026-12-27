use ratatui::style::{Color, Modifier, Style};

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
            self.colored(Color::Cyan)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn accent_bold(&self) -> Style {
        self.accent().add_modifier(Modifier::BOLD)
    }

    pub fn heading(&self) -> Style {
        if self.color {
            self.accent_bold()
        } else {
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        }
    }

    pub fn bold(&self) -> Style {
        Style::default().add_modifier(Modifier::BOLD)
    }

    pub fn dim(&self) -> Style {
        if self.color {
            self.colored(Color::DarkGray)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    }

    pub fn code(&self) -> Style {
        if self.color {
            self.colored(Color::Cyan)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    }

    pub fn success(&self) -> Style {
        if self.color {
            self.colored(Color::Green)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn warning(&self) -> Style {
        if self.color {
            self.colored(Color::Yellow)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }

    pub fn error(&self) -> Style {
        if self.color {
            self.colored(Color::Red)
        } else {
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        }
    }

    pub fn bullet(&self) -> Style {
        self.accent_bold()
    }

    pub fn user(&self) -> Style {
        Style::default().add_modifier(Modifier::BOLD)
    }

    pub fn pending(&self) -> Style {
        self.warning()
    }

    pub fn border(&self, focused: bool) -> Style {
        if focused { self.accent() } else { self.dim() }
    }

    pub fn brand(&self) -> Style {
        self.accent_bold()
    }

    pub fn cursor(&self) -> Style {
        self.accent_bold()
    }
}

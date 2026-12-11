//! TUI runtime: terminal setup/teardown, event loop, shared widgets.

pub mod analyzer;
pub mod cleaner;
pub mod components;
pub mod fan;
pub mod menu;
pub mod monitor;
pub mod navigation;
pub mod theme;
pub mod uninstaller;

use std::io::{self, Stdout};
use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::{Frame, Terminal};

use crate::app::{App, Screen};
use crate::cli::Launch;
use crate::core::Result;

/// Run the interactive application until the user quits.
pub fn run_app(launch: Launch) -> Result<()> {
    install_panic_hook();
    let mut app = App::new();
    match launch {
        Launch::Menu => {}
        Launch::Cleaner => {
            let state = cleaner::create(&mut app.ctx);
            app.push(Screen::Cleaner(Box::new(state)));
        }
        Launch::Uninstaller => {
            let state = uninstaller::create(&mut app.ctx);
            app.push(Screen::Uninstaller(Box::new(state)));
        }
        Launch::Analyzer(path) => {
            let state = analyzer::create(&mut app.ctx, path);
            app.push(Screen::Analyzer(Box::new(state)));
        }
        Launch::Fan => {
            let state = fan::create(&mut app.ctx);
            app.push(Screen::Fan(Box::new(state)));
        }
        Launch::Monitor => {
            let state = monitor::create(&mut app.ctx);
            app.push(Screen::Monitor(Box::new(state)));
        }
    }

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = event_loop(&mut terminal, &mut app);

    // Always restore the terminal state.
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn install_panic_hook() {
    let original = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        original(info);
    }));
}

fn event_loop(terminal: &mut Terminal<CrosstermBackend<Stdout>>, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|frame| draw(frame, app))?;
        if event::poll(Duration::from_millis(120))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    app.handle_key(key);
                }
            }
        }
        app.ctx.tick = app.ctx.tick.wrapping_add(1);
        app.drain_events();
        app.on_tick();
        if app.ctx.should_quit {
            break;
        }
    }
    Ok(())
}

fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let tick = app.ctx.tick;
    match app.stack.last() {
        Some(Screen::Menu) => menu::draw(frame, area, &app.ctx),
        Some(Screen::Cleaner(state)) => cleaner::draw(frame, area, state, tick),
        Some(Screen::Uninstaller(state)) => uninstaller::draw(frame, area, state, tick),
        Some(Screen::Analyzer(state)) => analyzer::draw(frame, area, state, tick),
        Some(Screen::Fan(state)) => fan::draw(frame, area, state, tick),
        Some(Screen::Monitor(state)) => monitor::draw(frame, area, state, tick),
        None => {}
    }
    if app.ctx.show_help {
        components::draw_modal(
            frame,
            area,
            "Keyboard Shortcuts",
            components::help_lines(),
            theme::Theme::PRIMARY,
        );
    }
}

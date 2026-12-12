//! Application shell: screen stack, background-event routing, shared state.
//!
//! `Ctx` is the mutable application context handed to screens (event
//! channel, flags, navigation requests). It is deliberately disjoint from
//! the screen stack so screens can mutate their own state and request
//! navigation without borrowing conflicts.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

use crate::core::{analyzer, cleaner, fan, monitor, uninstaller, Result};
use crate::tui::{
    analyzer as analyzer_ui, cleaner as cleaner_ui, fan as fan_ui, menu, monitor as monitor_ui,
    uninstaller as uninstaller_ui,
};

pub enum Screen {
    Menu,
    Cleaner(Box<cleaner_ui::CleanerState>),
    Uninstaller(Box<uninstaller_ui::UninstallerState>),
    Analyzer(Box<analyzer_ui::AnalyzerState>),
    Fan(Box<fan_ui::FanState>),
    Monitor(Box<monitor_ui::MonitorState>),
}

/// A screen requested by the menu (resolved after key handling).
#[derive(Debug, Clone)]
pub enum ScreenKind {
    Cleaner,
    Uninstaller,
    Analyzer(Option<PathBuf>),
    Fan,
    Monitor,
}

/// Events produced by background worker threads.
pub enum BgEvent {
    CleanScanned {
        gen: u64,
        result: Box<Result<cleaner::ScanOutcome>>,
    },
    CleanExecuted {
        gen: u64,
        result: Box<Result<cleaner::CleanupReport>>,
    },
    UninstallListed {
        gen: u64,
        apps: Box<Vec<uninstaller::AppInfo>>,
    },
    UninstallPlanned {
        gen: u64,
        result: Box<Result<(uninstaller::AppInfo, uninstaller::RemovalPlan)>>,
    },
    UninstallExecuted {
        gen: u64,
        result: Box<Result<uninstaller::UninstallReport>>,
    },
    AnalyzeScanned {
        gen: u64,
        root: PathBuf,
        result: Box<Result<analyzer::ScanResult>>,
    },
    FanSampled {
        gen: u64,
        result: Box<Result<fan::FanStatus>>,
    },
    MonitorSampled {
        gen: u64,
        sample: Box<monitor::Sample>,
    },
}

/// Mutable application context passed to screen handlers.
pub struct Ctx {
    pub events_tx: Sender<BgEvent>,
    pub tick: usize,
    pub should_quit: bool,
    pub show_help: bool,
    pub menu_selected: usize,
    requested: Option<ScreenKind>,
    pop_requested: bool,
    next_gen: u64,
}

impl Ctx {
    fn new(events_tx: Sender<BgEvent>) -> Self {
        Self {
            events_tx,
            tick: 0,
            should_quit: false,
            show_help: false,
            menu_selected: 0,
            requested: None,
            pop_requested: false,
            next_gen: 0,
        }
    }

    /// Generation token used to discard events from a screen instance that
    /// has since been closed or replaced.
    pub fn new_gen(&mut self) -> u64 {
        self.next_gen += 1;
        self.next_gen
    }

    /// Request returning to the previous screen (applied after key handling).
    pub fn pop(&mut self) {
        self.pop_requested = true;
    }

    /// Request opening a screen from the menu.
    pub fn request(&mut self, kind: ScreenKind) {
        self.requested = Some(kind);
    }
}

pub struct App {
    pub ctx: Ctx,
    pub stack: Vec<Screen>,
    events_rx: Receiver<BgEvent>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        let (events_tx, events_rx) = channel();
        Self {
            ctx: Ctx::new(events_tx),
            stack: vec![Screen::Menu],
            events_rx,
        }
    }

    pub fn push(&mut self, screen: Screen) {
        self.stack.push(screen);
    }

    /// Pop the current screen, cancelling any of its background operations.
    fn pop(&mut self) {
        match self.stack.pop() {
            Some(Screen::Cleaner(mut state)) => {
                if let Some(cancel) = state.cancel.take() {
                    cancel.cancel();
                }
            }
            Some(Screen::Analyzer(mut state)) => {
                if let Some(cancel) = state.cancel.take() {
                    cancel.cancel();
                }
            }
            _ => {}
        }
        if self.stack.is_empty() {
            self.ctx.should_quit = true;
        }
    }

    pub fn handle_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};
        // Ctrl+C always quits gracefully.
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.ctx.should_quit = true;
            return;
        }
        if self.ctx.show_help {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('?')) {
                self.ctx.show_help = false;
            }
            return;
        }
        match self.stack.last_mut() {
            Some(Screen::Menu) => menu::on_key(&mut self.ctx, key),
            Some(Screen::Cleaner(state)) => cleaner_ui::on_key(&mut self.ctx, state, key),
            Some(Screen::Uninstaller(state)) => uninstaller_ui::on_key(&mut self.ctx, state, key),
            Some(Screen::Analyzer(state)) => analyzer_ui::on_key(&mut self.ctx, state, key),
            Some(Screen::Fan(state)) => fan_ui::on_key(&mut self.ctx, state, key),
            Some(Screen::Monitor(state)) => monitor_ui::on_key(&mut self.ctx, state, key),
            None => self.ctx.should_quit = true,
        }
        self.resolve_requests();
    }

    fn resolve_requests(&mut self) {
        if self.ctx.pop_requested {
            self.ctx.pop_requested = false;
            self.pop();
        }
        if let Some(kind) = self.ctx.requested.take() {
            match kind {
                ScreenKind::Cleaner => {
                    let state = cleaner_ui::create(&mut self.ctx);
                    self.push(Screen::Cleaner(Box::new(state)));
                }
                ScreenKind::Uninstaller => {
                    let state = uninstaller_ui::create(&mut self.ctx);
                    self.push(Screen::Uninstaller(Box::new(state)));
                }
                ScreenKind::Analyzer(path) => {
                    let state = analyzer_ui::create(&mut self.ctx, path);
                    self.push(Screen::Analyzer(Box::new(state)));
                }
                ScreenKind::Fan => {
                    let state = fan_ui::create(&mut self.ctx);
                    self.push(Screen::Fan(Box::new(state)));
                }
                ScreenKind::Monitor => {
                    let state = monitor_ui::create(&mut self.ctx);
                    self.push(Screen::Monitor(Box::new(state)));
                }
            }
        }
    }

    /// Drain background events, routing them to the screen that owns them.
    pub fn drain_events(&mut self) {
        while let Ok(event) = self.events_rx.try_recv() {
            match event {
                BgEvent::CleanScanned { gen, result } => {
                    if let Some(Screen::Cleaner(state)) = self.stack.last_mut() {
                        if state.gen == gen {
                            cleaner_ui::on_scan_result(state, *result);
                        }
                    }
                }
                BgEvent::CleanExecuted { gen, result } => {
                    if let Some(Screen::Cleaner(state)) = self.stack.last_mut() {
                        if state.gen == gen {
                            cleaner_ui::on_execute_result(state, *result);
                        }
                    }
                }
                BgEvent::UninstallListed { gen, apps } => {
                    if let Some(Screen::Uninstaller(state)) = self.stack.last_mut() {
                        if state.gen == gen {
                            uninstaller_ui::on_apps_listed(state, *apps);
                        }
                    }
                }
                BgEvent::UninstallPlanned { gen, result } => {
                    if let Some(Screen::Uninstaller(state)) = self.stack.last_mut() {
                        if state.gen == gen {
                            uninstaller_ui::on_plan_ready(state, *result);
                        }
                    }
                }
                BgEvent::UninstallExecuted { gen, result } => {
                    if let Some(Screen::Uninstaller(state)) = self.stack.last_mut() {
                        if state.gen == gen {
                            uninstaller_ui::on_uninstall_done(state, *result);
                        }
                    }
                }
                BgEvent::AnalyzeScanned { gen, root, result } => {
                    if let Some(Screen::Analyzer(state)) = self.stack.last_mut() {
                        if state.gen == gen && state.root == root {
                            analyzer_ui::on_scan_result(state, *result);
                        }
                    }
                }
                BgEvent::FanSampled { gen, result } => {
                    if let Some(Screen::Fan(state)) = self.stack.last_mut() {
                        if state.gen == gen {
                            fan_ui::on_sample(state, *result);
                        }
                    }
                }
                BgEvent::MonitorSampled { gen, sample } => {
                    if let Some(Screen::Monitor(state)) = self.stack.last_mut() {
                        if state.gen == gen {
                            monitor_ui::on_sample(state, *sample);
                        }
                    }
                }
            }
        }
    }

    /// Periodic refresh for screens that poll (fan, monitor) while active.
    pub fn on_tick(&mut self) {
        self.ctx.tick = self.ctx.tick.wrapping_add(1);
        match self.stack.last_mut() {
            Some(Screen::Fan(state)) => fan_ui::on_tick(&mut self.ctx, state),
            Some(Screen::Monitor(state)) => monitor_ui::on_tick(&mut self.ctx, state),
            _ => {}
        }
    }
}

/// Platform-appropriate cleanup roots for interactive use.
pub fn default_roots() -> cleaner::CleanupRoots {
    #[cfg(target_os = "macos")]
    {
        crate::macos::filesystem::cleanup_roots()
    }
    #[cfg(not(target_os = "macos"))]
    {
        cleaner::CleanupRoots::for_home(&crate::core::home_dir())
    }
}

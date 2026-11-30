//! nattop — a modern, readable process and system monitor.

mod action;
mod app;
mod columns;
mod config;
mod core;
mod fmt;
mod history;
mod sys;
mod ui;
mod view;

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use crossterm::event::EventStream;
use futures::StreamExt;

use crate::app::App;
use crate::config::{Config, APP, DEFAULT_TOML};

#[derive(Parser, Debug)]
#[command(name = "nattop", version, about = "A modern, readable process and system monitor")]
struct Cli {
    /// Show fake data (nothing is read from or sent to real processes)
    #[arg(long)]
    demo: bool,
    /// Config file (default: ~/.config/nattop/config.toml)
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Seconds between refreshes, overriding the config
    #[arg(short = 'd', long)]
    delay: Option<f64>,
    /// Print the default config and exit
    #[arg(long)]
    print_default_config: bool,
    /// Verbose logging to the log file
    #[arg(short, long)]
    verbose: bool,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();
    if cli.print_default_config {
        print!("{DEFAULT_TOML}");
        return Ok(());
    }
    let _log = core::logging::init(APP, cli.verbose);
    let mut loaded = core::config::load::<Config>(APP, cli.config.as_deref(), DEFAULT_TOML);
    for w in &loaded.warnings {
        tracing::warn!("{w}");
    }
    if let Some(d) = cli.delay {
        loaded.value.general.interval = d;
    }

    let interval = Duration::from_secs_f64(loaded.value.general.interval.clamp(0.1, 60.0));
    let mut sampler = if cli.demo { sys::demo::spawn(interval) } else { sys::spawn(interval, sys::Wants::default()) };
    let mut app = App::new(loaded.value, loaded.path, sampler.tx.clone(), cli.demo, loaded.warnings);

    let mut term = core::term::init(app.cfg.general.mouse)?;
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));

    let result: color_eyre::Result<()> = async {
        let mut dirty = true;
        let mut animated = false;
        loop {
            if dirty {
                term.draw(|f| view::render(&mut app, f))?;
                animated = ui::widgets::take_animated();
                dirty = false;
            }
            tokio::select! {
                e = events.next() => match e {
                    Some(Ok(e)) => {
                        dirty |= ui::widgets::event_redraws(&e);
                        app.on_event(e);
                    }
                    Some(Err(e)) => return Err(e.into()),
                    None => break,
                },
                Some(snap) = sampler.rx.recv() => {
                    dirty = true;
                    app.on_snapshot(snap);
                }
                _ = tick.tick() => {
                    dirty |= app.on_tick() | animated;
                }
            }
            if app.quit {
                break;
            }
        }
        Ok(())
    }
    .await;

    core::term::restore();
    result
}

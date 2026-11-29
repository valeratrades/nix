#!/home/v/nix/home/scripts/nix-run-cached
---cargo

[package]
edition = "2024"

[dependencies]
clap = { version = "4.5.49", features = ["derive"] }
libc = "0.2"
crossterm = "0.28"
zbus = "5"
---

#[path = "shared/keys.rs"]
mod keys;
#[path = "shared/mpris.rs"]
mod mpris;

use clap::Parser;
use keys::{Key, Keys};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread::sleep,
    time::Duration,
};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn control_file() -> PathBuf {
    PathBuf::from("/tmp/timer_control")
}

// Stolen from ~/s/v_utils/v_utils/src/trades/timeframe.rs
// mod timeframe {{{1
mod timeframe {
    use std::str::FromStr;

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub enum TimeframeDesignator {
        Milliseconds,
        Seconds,
        #[default]
        Minutes,
        Hours,
        Days,
        Weeks,
        Months,
        Quarters,
        Years,
    }
    impl TimeframeDesignator {
        pub const fn as_millis(&self) -> u64 {
            match self {
                TimeframeDesignator::Milliseconds => 1,
                TimeframeDesignator::Seconds => 1_000,
                TimeframeDesignator::Minutes => 60_000,
                TimeframeDesignator::Hours => 3_600_000,
                TimeframeDesignator::Days => 86_400_000,
                TimeframeDesignator::Weeks => 604_800_000,
                TimeframeDesignator::Months => 2_592_000_000,
                TimeframeDesignator::Quarters => 7_776_000_000,
                TimeframeDesignator::Years => 31_536_000_000,
            }
        }
    }

    impl FromStr for TimeframeDesignator {
        type Err = String;

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            match s {
                "ms" => Ok(TimeframeDesignator::Milliseconds),
                "s" => Ok(TimeframeDesignator::Seconds),
                "m" => Ok(TimeframeDesignator::Minutes),
                "min" => Ok(TimeframeDesignator::Minutes),
                "h" | "H" => Ok(TimeframeDesignator::Hours),
                "d" | "D" => Ok(TimeframeDesignator::Days),
                "w" | "W" | "wk" => Ok(TimeframeDesignator::Weeks),
                "M" | "mo" => Ok(TimeframeDesignator::Months),
                "q" | "Q" => Ok(TimeframeDesignator::Quarters),
                "y" | "Y" => Ok(TimeframeDesignator::Years),
                _ => Err(format!("Invalid timeframe designator: {}", s)),
            }
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Timeframe(pub u64);

    impl FromStr for Timeframe {
        type Err = String;

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            if s.is_empty() {
                return Err("Timeframe string is empty".to_string());
            }

            let split_point = s.chars().position(|c| c.is_ascii_alphabetic());

            let (n_str, designator_str) = match split_point {
                Some(pos) => s.split_at(pos),
                None => (s, "m"),
            };

            let designator = TimeframeDesignator::from_str(designator_str)?;

            let n = if n_str.is_empty() {
                1
            } else {
                n_str
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid number in timeframe: '{n_str}'"))?
            };

            Ok(Timeframe(n * designator.as_millis()))
        }
    }

    impl Timeframe {
        pub fn as_secs(&self) -> u64 {
            self.0 / 1_000
        }
    }
}
//,}}}1

/// Countdown timer with visual feedback and notifications
#[derive(Parser, Debug)]
#[command(name = "timer")]
#[command(about = "Countdown timer with visual feedback and notifications")]
struct Args {
    /// Time: seconds (90), mm:ss (1:30), hh:mm:ss (1:30:00), or timeframe (5m, 1h, 30s). Omit to count up from 0:00.
    #[arg(conflicts_with = "cont")]
    time: Option<Countdown>,

    /// Continue the previous countdown: from where `--pause` froze it, else if its deadline is still ahead
    #[arg(short = 'c', long = "continue")]
    cont: bool,

    /// Stop the running timer, freezing what's left for `--continue` (as does quitting while paused; otherwise it keeps running out while stopped)
    #[arg(short, long)]
    pause: bool,

    /// Halt (pause) the running timer
    #[arg(long, short = 'H')]
    halt: bool,

    /// Resume the paused timer
    #[arg(short, long)]
    resume: bool,

    /// Quiet mode (shows persistent notification instead of beeping)
    #[arg(short, long)]
    quiet: bool,

    /// Label shown left of the time, as `name: 1:23:00`
    #[arg(short, long, value_parser = parse_name)]
    name: Option<String>,
}

fn parse_name(s: &str) -> Result<String, String> {
    const MAX: usize = 16;
    match s.chars().count() {
        n if n > MAX => Err(format!("{n} chars, at most {MAX}")),
        _ => Ok(s.to_string()),
    }
}

/// seconds to count down from
#[derive(Clone, Copy, Debug)]
pub struct Countdown(i32);

impl std::str::FromStr for Countdown {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let secs = if input.contains(':') {
            let parts = input
                .split(':')
                .map(|p| p.parse::<i32>().map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            match parts[..] {
                [mins, secs] => mins * 60 + secs,
                [hours, mins, secs] => hours * 3600 + mins * 60 + secs,
                _ => return Err("Time format must be mm:ss or hh:mm:ss".to_string()),
            }
        } else if input.chars().any(|c| c.is_ascii_alphabetic()) {
            timeframe::Timeframe::from_str(input)?.as_secs() as i32
        } else {
            input.parse::<i32>().map_err(|e| e.to_string())?
        };
        Ok(Self(secs))
    }
}

impl Countdown {
    /// What's left of the last countdown, per the `left`/`deadline` record it wrote on exit.
    pub fn previous() -> Result<Self, String> {
        let record = match fs::read_to_string(last_file()) {
            Ok(s) => s,
            Err(e) if e.kind() == ErrorKind::NotFound => return Err("No previous timer to continue".to_string()),
            Err(e) => return Err(e.to_string()),
        };
        let corrupt = || format!("corrupt {}: {record:?}", last_file().display());
        let (kind, n) = record.trim().split_once(' ').ok_or_else(corrupt)?;
        let n: u64 = n.parse().map_err(|_| corrupt())?;
        let left = match kind {
            "left" => n,
            "deadline" => n.saturating_sub(unix_now()),
            _ => return Err(corrupt()),
        };
        match left {
            0 => Err("Previous timer has already run out".to_string()),
            left => Ok(Self(left as i32)),
        }
    }
}

fn last_file() -> PathBuf {
    PathBuf::from("/tmp/timer_last")
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock is past 1970")
        .as_secs()
}

fn read_control() -> Option<String> {
    match fs::read_to_string(control_file()) {
        Ok(s) => Some(s.trim().to_string()),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => panic!("reading {}: {e}", control_file().display()),
    }
}

fn write_control(state: &str) -> Result<(), String> {
    fs::write(control_file(), state).map_err(|e| e.to_string())
}

fn clear_control() {
    let _ = fs::remove_file(control_file());
}

fn format_time(left: i32) -> String {
    let abs = left.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    let secs = abs % 60;
    let sign = if left < 0 { "-" } else { "" };
    if hours > 0 {
        format!("{sign}{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{sign}{mins}:{secs:02}")
    }
}

fn draw_line(prefix: &str, left: i32, paused: bool) {
    let tag = if paused { " [paused]" } else { "" };
    print!("\r\x1b[K{prefix}{}{tag}", format_time(left));
    let _ = std::io::stdout().flush();
}

extern "C" fn handle_signal(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

fn cleanup() {
    clear_control();
    let _ = Command::new("eww")
        .args(["update", "timer="])
        .status();
}

/// `true` on Space; Ctrl-C is routed to INTERRUPTED like the signals.
fn space_pressed_within(keys: &Keys, dur: Duration) -> Result<bool, String> {
    match keys.next_within(dur).map_err(|e| e.to_string())? {
        Some(Key::TogglePause) => Ok(true),
        Some(Key::Quit) => {
            INTERRUPTED.store(true, Ordering::Relaxed);
            Ok(false)
        }
        None => Ok(false),
    }
}

fn set_paused(paused: bool) -> Result<(), String> {
    match (read_control().as_deref(), paused) {
        (Some("running"), true) => write_control("paused"),
        (Some("paused"), false) => write_control("running"),
        _ => Ok(()),
    }
}

/// Blocks until Ctrl-C, SIGINT/SIGTERM, or external cancellation; owns the terminal (raw mode) and the process' SIGINT/SIGTERM handlers meanwhile.
/// `on_pause` sees every pause and resume, from Space, MPRIS or `--halt`/`--resume`, and a final resume on exit if paused.
pub fn run(countdown: Option<Countdown>, name: Option<&str>, quiet: bool, mut on_pause: impl FnMut(bool)) -> Result<(), String> {
    let prefix = name.map(|n| format!("{n}: ")).unwrap_or_default(); // no name, no label
    let notify = countdown.is_some();
    let mut left = countdown.map_or(0, |c| c.0); // count-up starts at 0:00
    let mut notified = false;

    unsafe {
        let handler = handle_signal as *const () as libc::sighandler_t;
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
    }

    let keys = Keys::grab().map_err(|e| e.to_string())?;

    // Mark as running
    write_control("running")?;
    let mpris = mpris::serve("timer", || read_control().as_deref() == Some("paused"), set_paused).map_err(|e| e.to_string())?;

    loop {
        if INTERRUPTED.load(Ordering::Relaxed) {
            break;
        }
        if read_control().as_deref() == Some("paused") {
            on_pause(true);
            while read_control().as_deref() == Some("paused") {
                match &keys {
                    Some(keys) => {
                        draw_line(&prefix, left, true);
                        if space_pressed_within(keys, Duration::from_millis(100))? {
                            set_paused(false)?;
                        }
                    }
                    None => sleep(Duration::from_millis(100)),
                }
                if INTERRUPTED.load(Ordering::Relaxed) {
                    break;
                }
            }
            on_pause(false);
        }
        // Timer was cancelled or `--pause`d externally
        if matches!(read_control().as_deref(), None | Some("frozen")) || INTERRUPTED.load(Ordering::Relaxed) {
            break;
        }

        let display = format!("{prefix}{}", format_time(left));
        Command::new("eww")
            .args(["update", &format!("timer={display}")])
            .status()
            .map_err(|e| e.to_string())?;
        if let Some(keys) = &keys {
            draw_line(&prefix, left, false);
            // consume the 1s tick while staying responsive to Space
            let end = std::time::Instant::now() + Duration::from_secs(1);
            loop {
                let now = std::time::Instant::now();
                if now >= end || INTERRUPTED.load(Ordering::Relaxed) {
                    break;
                }
                if space_pressed_within(keys, end - now)? {
                    set_paused(true)?;
                    break;
                }
            }
        } else {
            sleep(Duration::from_secs(1));
        }
        left -= 1;

        if left < 0 && notify && !notified {
            notified = true;
            if quiet {
                Command::new("notify-send")
                    .args(["timer finished", "-t", "2147483647"])
                    .status()
                    .map_err(|e| e.to_string())?;
            } else {
                Command::new("fish")
                    .args(["-c", "beep --long 600 time"])
                    .status()
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    let frozen = matches!(read_control().as_deref(), Some("frozen" | "paused"));
    drop(mpris);
    drop(keys);
    cleanup();
    if notify && left > 0 {
        let record = match frozen {
            true => format!("left {left}"),
            false => format!("deadline {}", unix_now() + left as u64),
        };
        fs::write(last_file(), record).map_err(|e| e.to_string())?;
    } else {
        match fs::remove_file(last_file()) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}

pub fn main() {
    let args = Args::parse();

    if args.halt {
        match read_control().as_deref() {
            Some("running") => {
                if let Err(e) = write_control("paused") {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
            Some("paused") => eprintln!("Timer already paused"),
            _ => eprintln!("No timer running"),
        }
        return;
    }

    if args.pause {
        match read_control().as_deref() {
            Some("running" | "paused") => {
                if let Err(e) = write_control("frozen") {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
            _ => eprintln!("No timer running"),
        }
        return;
    }

    if args.resume {
        match read_control().as_deref() {
            Some("paused") => {
                if let Err(e) = write_control("running") {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
            Some("running") => eprintln!("Timer already running"),
            _ => eprintln!("No timer to resume"),
        }
        return;
    }

    let countdown = match args.cont {
        true => match Countdown::previous() {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        false => args.time,
    };
    if let Err(e) = run(countdown, args.name.as_deref(), args.quiet, |_| {}) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

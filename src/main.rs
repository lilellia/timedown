use std::{
    io::{self, Write},
    process::{Command, exit},
    thread::sleep,
    time::{Duration, Instant},
};
use terminal_size;

const QUARTER_SECOND: Duration = Duration::new(0, 250_000_000);

/// Provide the quotient and remainder together.
fn divmod(x: f64, y: f64) -> (i64, f64) {
    let q = f64::trunc(x / y) as i64;
    let r = x % y;

    return (q, r);
}

fn reverse_map<'a, T, R, F>(items: &'a [T], f: F) -> impl DoubleEndedIterator<Item = R> + 'a
where
    F: FnMut(&'a T) -> R + 'a,
{
    let rev = Iterator::rev(items.iter());
    return Iterator::map(rev, f);
}

mod ansi {
    pub const ESC: &str = "\u{001b}";
    pub const CLEAR_LINE: &str = "\u{001b}[2K";
    pub const BELL: &str = "\x07";

    #[allow(dead_code)]
    #[repr(u8)]
    pub enum Color {
        BLACK = 30,
        RED = 31,
        GREEN = 32,
        YELLOW = 33,
        BLUE = 34,
        MAGENTA = 35,
        CYAN = 36,
        WHITE = 37,
    }

    pub fn color_text(text: &str, color: Color) -> String {
        let pre = format!("{}[{}m", ESC, color as u8);
        let post = format!("{}[0m", ESC);
        return format!("{}{}{}", pre, text, post);
    }
}

mod cli {
    use std::time::Duration;

    use crate::{clock::parse_duration, log};

    pub struct Args {
        pub duration: Duration,
        pub message: String,
        pub quiet: bool,
        pub toast: bool,
    }

    pub fn print_usage() -> () {
        let usage = "
Usage: timedown [-m/--message <MESSAGE>][-q/--quiet][-t/--toast] <DURATION>

Arguments:
    <DURATION>                : the length of the timer, e.g., '90', '1:30', '1m30s'

Options:
    -h, --help                : display this help message
    -m, --message <MESSAGE>   : the message to be displayed at the end of the timer (default = \"Time's up!\")
    -q, --quiet               : suppress the terminal bell alarm at the end of the timer
    -t, --toast               : post a toast notification at the end of the timer
";
        eprintln!("{}", usage);
    }

    fn argument_error(message: &str) {
        log::error(message);
        print_usage();
        std::process::exit(2);
    }

    pub fn parse_argv() -> Args {
        // initialise state machine
        let mut duration: Option<Duration> = None;
        let mut message: Option<String> = None;
        let mut quiet = false;
        let mut toast = false;

        let mut positional_only = false;

        let default_message = String::from("Time's up!");

        // actually loop through argv to parse
        let mut argv = IntoIterator::into_iter(std::env::args());
        while let Some(arg) = Iterator::next(&mut argv) {
            match arg.as_str() {
                "-h" | "--help" if !positional_only => {
                    print_usage();
                    std::process::exit(0);
                }

                "-m" | "--message" if !positional_only => {
                    if message.is_some() {
                        argument_error("Error: duplicate -m/--message specifiers");
                    }

                    // pull value
                    match Iterator::next(&mut argv) {
                        Some(m) => {
                            message = Some(m);
                        }
                        None => {
                            argument_error("Missing value for -m/--message");
                        }
                    }
                }

                "-q" | "--quiet" if !positional_only => {
                    quiet = true;
                }

                "-t" | "--toast" if !positional_only => {
                    toast = true;
                }

                "--" if !positional_only => {
                    positional_only = true;
                }

                s => {
                    if duration.is_some() {
                        // duration has already been set
                        let e = format!("Unknown positional argument: {}", s);
                        argument_error(&e);
                    }

                    // otherwise, we try to set duration
                    match parse_duration(s) {
                        Ok(dur) => {
                            duration = Some(dur);
                        }
                        Err(e) => {
                            argument_error(&e);
                        }
                    }
                }
            }
        }

        // validate
        if duration.is_none() {
            argument_error("duration argument is required, but not provided");
        }

        // return
        return Args {
            duration: duration.unwrap(),
            message: message.unwrap_or(default_message),
            quiet: quiet,
            toast: toast,
        };
    }
}

mod log {
    use crate::ansi;

    pub fn format_as_warn(message: &str) -> String {
        return ansi::color_text(message, ansi::Color::YELLOW);
    }

    pub fn warn(message: &str) -> () {
        eprintln!("{}", format_as_warn(message));
    }

    pub fn format_as_error(message: &str) -> String {
        return ansi::color_text(message, ansi::Color::RED);
    }

    pub fn error(message: &str) -> () {
        eprintln!("{}", format_as_error(message));
    }
}

mod clock {
    use regex::{Captures, Regex};

    use crate::{divmod, reverse_map};
    use std::{num::ParseFloatError, sync::LazyLock, time::Duration};

    enum _ParseFloatSecondsError {
        Unparseable,
        IsNonfinite,
        Invalid(String),
    }

    fn parse_duration_float_seconds(s: &str) -> Result<Duration, _ParseFloatSecondsError> {
        match s.parse::<f64>() {
            Ok(seconds) => {
                if seconds.is_nan() || seconds.is_infinite() {
                    return Err(_ParseFloatSecondsError::IsNonfinite);
                }

                if seconds <= 0.0 {
                    let e = format!("Duration must be positive: '{}' -> {} seconds", s, seconds);
                    return Err(_ParseFloatSecondsError::Invalid(e));
                }

                return Ok(Duration::from_secs_f64(seconds));
            }

            Err(_) => {
                return Err(_ParseFloatSecondsError::Unparseable);
            }
        };
    }

    fn parse_colon_sep_duration(s: &str) -> Result<Duration, String> {
        let parts: Vec<&str> = s.split(":").collect();

        if parts.len() < 2 || parts.len() > 3 {
            let e = format!("Invalid [HH:]MM:SS format: '{}'", s);
            return Err(e);
        }

        let it = reverse_map(&parts, |x| (**x).parse::<f64>());

        type _R = Result<Vec<f64>, ParseFloatError>;
        match Iterator::collect::<_R>(it) {
            Ok(values) => {
                fn _accumulate(acc: f64, value: (usize, &f64)) -> f64 {
                    let (n, val) = value;
                    return acc + f64::powf(60.0, n as f64) * val;
                }

                let pairs = Iterator::enumerate(values.iter());
                let seconds = Iterator::fold(pairs, 0.0, _accumulate);

                if seconds <= 0.0 {
                    let e = format!("Duration must be positive: '{}' -> {} seconds", s, seconds);
                    return Err(e);
                }

                return Ok(Duration::from_secs_f64(seconds));
            }

            Err(e) => {
                let e = format!("Invalid [HH:]MM:SS format '{}' ({})", s, e);
                return Err(e);
            }
        }
    }

    static HMS_REGEX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^((?P<hours>\d+)h)?\s*((?P<minutes>\d+)m)?\s*((?P<seconds>\d+(\.\d+)?)s)?$")
            .unwrap()
    });

    pub fn parse_duration_hms(s: &str) -> Result<Duration, String> {
        match (*HMS_REGEX).captures(s) {
            Some(caps) => {
                fn _get_group(caps: &Captures, group: &str) -> f64 {
                    match caps.name(group) {
                        Some(s) => {
                            return s.as_str().parse::<f64>().unwrap();
                        }

                        None => {
                            return 0.0;
                        }
                    };
                }

                let hours = _get_group(&caps, "hours");
                let minutes = _get_group(&caps, "minutes");
                let seconds = _get_group(&caps, "seconds");

                let total_seconds = (hours * 3600.0) + (minutes * 60.0) + seconds;

                if total_seconds <= 0.0 {
                    let e = format!(
                        "Duration must be positive: '{}' -> {} seconds",
                        s, total_seconds
                    );
                    return Err(e);
                }

                return Ok(Duration::from_secs_f64(total_seconds));
            }

            None => {
                let e = format!("Invalid HMS format: '{}'", s);
                return Err(e);
            }
        }
    }

    pub fn parse_duration(s: &str) -> Result<Duration, String> {
        if s.contains(":") {
            return parse_colon_sep_duration(s);
        }

        if s.contains("h") || s.contains("m") || s.contains("s") {
            return parse_duration_hms(s);
        }

        match parse_duration_float_seconds(s) {
            Ok(dur) => {
                return Ok(dur);
            }

            Err(_ParseFloatSecondsError::Unparseable) => {
                let e = format!("Invalid/Unknown duration format: {}", s);
                return Err(e);
            }

            Err(_ParseFloatSecondsError::Invalid(e)) => {
                return Err(e);
            }

            Err(_ParseFloatSecondsError::IsNonfinite) => {
                let e = format!("Duration cannot be nonfinite: {}", s);
                return Err(e);
            }
        };
    }

    pub fn format_duration(dur: &Duration) -> String {
        let total_seconds = f64::ceil(dur.as_secs_f64());

        let (m, seconds) = divmod(total_seconds, 60.0);
        let (hours, minutes) = divmod(m as f64, 60.0);

        if hours > 0 {
            return format!("{}:{:>02}:{:>02.0}", hours, minutes, seconds);
        }

        return format!("{:>02}:{:>02.0}", minutes, seconds);
    }
}

/// Determine whether the system can make a toast notification.
fn can_toast() -> bool {
    match Command::new("notify-send").arg("-v").status() {
        Ok(status) => {
            return status.success();
        }

        Err(_) => {
            return false;
        }
    };
}

/// Post a toast notification. Warns if the notification cannot be made.
fn make_toast(message: &str) -> () {
    let proc = Command::new("notify-send")
        .arg("-a")
        .arg("timedown")
        .arg(message)
        .spawn();

    if proc.is_err() {
        log::warn("Toast notification could not be made.")
    }
}

/// Get the number of columns in the current terminal, or the default.
fn get_terminal_cols(default: u16) -> u16 {
    if let Some((terminal_size::Width(cols), terminal_size::Height(_))) =
        terminal_size::terminal_size()
    {
        return cols;
    }

    return default;
}

fn draw_bar(p: f64, message: &str) -> () {
    let cols = get_terminal_cols(80);

    // [#####........] MESSAGE_
    // ^             ^^       ^ <- these four characters are not accounted for

    let bar_width = usize::saturating_sub(cols as usize, Iterator::count(message.chars()) + 4);

    let len_filled = f64::floor(p * bar_width as f64) as usize;
    let filled = "#".repeat(len_filled);

    let len_unfilled = usize::saturating_sub(bar_width, len_filled);
    let unfilled = ".".repeat(len_unfilled);

    eprint!(
        "\r{}[{}{}] {} ",
        ansi::CLEAR_LINE,
        filled,
        unfilled,
        message
    );

    Write::flush(&mut io::stderr()).unwrap();
}

fn cleanup() {
    eprintln!("\nTimer cancelled.");
    exit(0);
}

fn main() {
    // trap SIGINT/SIGTERM/SIGHUP
    ctrlc::set_handler(cleanup).expect(&log::format_as_error("Could not set Ctrl-C handler"));

    let start = Instant::now();

    let args = cli::parse_argv();

    if args.toast && !can_toast() {
        log::warn("Warning: toast notification was requested but cannot be made.");
    }

    loop {
        let elapsed = start.elapsed();
        let remaining = Duration::saturating_sub(args.duration, elapsed);

        if remaining == Duration::ZERO {
            break;
        }

        let p = elapsed.as_secs_f64() / args.duration.as_secs_f64();
        draw_bar(p, &clock::format_duration(&remaining));

        sleep(QUARTER_SECOND);
    }

    draw_bar(1.0, &clock::format_duration(&Duration::ZERO));
    eprintln!("\n{}", args.message);

    if !args.quiet {
        eprint!("{}", ansi::BELL);
        Write::flush(&mut io::stderr()).unwrap();
    }

    if args.toast {
        make_toast(&args.message);
    }
}

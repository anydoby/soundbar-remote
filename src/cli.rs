// SPDX-License-Identifier: AGPL-3.0-or-later
//! Command line access to the sound bar, for scripts and testing.
//!
//!   soundbar-remote status
//!   soundbar-remote volume 15
//!   soundbar-remote mute_on
//!   soundbar-remote raw 03 05
//!   soundbar-remote watch

use std::fmt::Display;
use std::time::{Duration, Instant};

use crate::link::{Event, Link};
use crate::protocol::{self, State};

fn usage() -> String {
    format!(
        "Usage: soundbar-remote [-v] ACTION [VALUE]\n\n\
         Without an action, the window opens.\n\n\
         Actions:\n  status       show the state of the sound bar\n  \
         watch        show each change until Ctrl+C\n  \
         volume N     set the volume (0-{})\n  \
         raw HEX      send a payload, for example: raw 03 05\n  \
         COMMAND      one of: {}\n",
        protocol::VOLUME_MAX,
        protocol::COMMAND_NAMES.join(", ")
    )
}

fn opt<T: Display>(v: &Option<T>) -> String {
    v.as_ref().map_or("?".into(), |v| v.to_string())
}

pub fn describe(s: &State) -> String {
    format!(
        "model={} firmware={} power={} input={} mute={} volume={} subwoofer={} bass={} \
         treble={} program={} 3d={} bass_ext={} clear_voice={} led={}",
        opt(&s.model), opt(&s.firmware), opt(&s.power), opt(&s.input), opt(&s.mute),
        opt(&s.volume), opt(&s.subwoofer), opt(&s.bass), opt(&s.treble), opt(&s.program),
        opt(&s.surround_3d), opt(&s.bass_ext), opt(&s.clear_voice), opt(&s.led)
    )
}

fn parse_hex(parts: &[String]) -> Result<Vec<u8>, String> {
    let text: String = parts.concat().chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() || text.len() % 2 != 0 {
        return Err(format!("not a hex payload: {text:?}"));
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| format!("not hex: {text:?}")))
        .collect()
}

enum Action {
    Status,
    Watch,
    Send(Vec<u8>),
}

fn parse(args: &[String]) -> Result<Action, String> {
    let (action, rest) = args.split_first().ok_or_else(usage)?;
    let action = match action.as_str() {
        "-h" | "--help" | "help" => return Err(usage()),
        "status" => Action::Status,
        "watch" => Action::Watch,
        "volume" => {
            let n = rest.first().and_then(|v| v.parse::<i32>().ok());
            let n = n.ok_or("volume needs a number")?;
            return Ok(Action::Send(protocol::set_volume(n)));
        }
        "raw" => return parse_hex(rest).map(Action::Send),
        name => match protocol::command(name) {
            Some(p) => Action::Send(p.to_vec()),
            None => return Err(format!("unknown action {name}\n\n{}", usage())),
        },
    };
    if !rest.is_empty() {
        return Err(format!("unexpected argument {}", rest[0]));
    }
    Ok(action)
}

pub fn main(args: &[String]) -> i32 {
    let verbose = args.first().is_some_and(|a| a == "-v" || a == "--verbose");
    let args = if verbose { &args[1..] } else { args };
    if matches!(args.first().map(String::as_str), Some("-h" | "--help" | "help")) {
        print!("{}", usage());
        return 0;
    }
    let action = match parse(args) {
        Ok(a) => a,
        Err(text) => {
            eprintln!("{text}");
            return 2;
        }
    };
    let watch = matches!(action, Action::Watch);

    let (tx, rx) = async_channel::unbounded();
    let mut link = Link::start(tx);
    let mut state = State::default();
    let mut reports = 0;
    let mut need = 1;
    let mut payload = match action {
        Action::Send(p) => Some(p),
        _ => None,
    };
    let mut errors: Vec<String> = Vec::new();
    let mut deadline = Instant::now() + Duration::from_secs(60);

    let code = loop {
        let event = match rx.try_recv() {
            Ok(e) => e,
            Err(async_channel::TryRecvError::Empty) => {
                if !watch && Instant::now() > deadline {
                    if payload.is_none() && reports > 0 {
                        break 0; // the command went out; show what we have
                    }
                    let why = if errors.is_empty() { "timeout".into() } else { errors.join("; ") };
                    eprintln!("No status from the sound bar: {why}");
                    break 1;
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(async_channel::TryRecvError::Closed) => break 1,
        };
        match event {
            Event::Status(kind, text) => {
                if watch || verbose {
                    println!("[{kind}] {text}");
                }
                if kind == "disconnected" {
                    errors.push(text);
                }
            }
            Event::State(s) => {
                state = *s;
                if watch {
                    println!("{}", describe(&state));
                }
                if state.last_kind == Some(0x05) {
                    reports += 1;
                }
                if !watch && reports >= need {
                    match payload.take() {
                        Some(p) => {
                            // The next report can be one that was asked for
                            // before the command, so wait for the second one.
                            link.send(p);
                            reports = 0;
                            need = 2;
                            deadline = Instant::now() + Duration::from_secs(5);
                        }
                        None => break 0,
                    }
                }
            }
        }
    };
    if code == 0 {
        println!("{}", describe(&state));
    }
    link.stop();
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_actions() {
        assert!(matches!(parse(&args(&["status"])), Ok(Action::Status)));
        assert!(matches!(parse(&args(&["watch"])), Ok(Action::Watch)));
        assert!(matches!(parse(&args(&["volume", "15"])), Ok(Action::Send(p)) if p == [0x41, 15]));
        assert!(matches!(parse(&args(&["raw", "03", "05"])), Ok(Action::Send(p)) if p == [3, 5]));
        assert!(matches!(parse(&args(&["raw", "0305"])), Ok(Action::Send(p)) if p == [3, 5]));
        assert!(matches!(parse(&args(&["led_dim"])), Ok(Action::Send(p)) if p == [0x51, 1]));
        assert!(parse(&args(&["volume"])).is_err());
        assert!(parse(&args(&["raw", "0"])).is_err());
        assert!(parse(&args(&["nonsense"])).is_err());
        assert!(parse(&args(&["status", "x"])).is_err());
    }
}

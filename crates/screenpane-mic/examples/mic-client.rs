// SPDX-License-Identifier: AGPL-3.0-or-later
//! Test tool: pairs with a Remote Mic helper and sends a 440 Hz tone, or the microphone with `--mic`.
//!   cargo run -p screenpane-mic --example mic-client -- <host> [--port P] [--seconds N] [--mic]
//! The pairing code is read from standard input (never an argument: it is a secret). The key is not kept.

use std::io::BufRead;
use std::net::ToSocketAddrs;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use screenpane_mic::{MicSender, PairError, Parec, Source, Tone};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    let host = args.first().context("usage: mic-client <host> [--port P] [--seconds N] [--mic]")?;
    let port: u16 = value("--port").map(|v| v.parse()).transpose()?.unwrap_or(screenpane_mic::PORT);
    let seconds: u64 = value("--seconds").map(|v| v.parse()).transpose()?.unwrap_or(10);
    let mic = args.iter().any(|a| a == "--mic");
    let helper = (host.as_str(), port).to_socket_addrs()?.find(|a| a.is_ipv4()).context("no IPv4 address")?;

    eprintln!("Asking to pair: click Allow in Remote Mic on the Mac.");
    let pending = screenpane_mic::request_pairing(helper, "mic-client", &AtomicBool::new(false))?;
    eprintln!("Type the code that Remote Mic shows:");
    let key = loop {
        let mut code = String::new();
        if std::io::stdin().lock().read_line(&mut code)? == 0 {
            anyhow::bail!("no code");
        }
        let started = Instant::now();
        match pending.confirm(code.trim()) {
            Ok(key) => {
                println!("paired (the check took {:?})", started.elapsed());
                break key;
            }
            Err(e @ (PairError::WrongCode | PairError::BadCode)) => eprintln!("{e}"),
            Err(e) => return Err(e.into()),
        }
    };

    let sender = MicSender::start(helper, key, Box::new(move || {
        Ok(if mic {
            Box::new(Parec::start()?) as Box<dyn Source>
        } else {
            Box::new(Tone::new(440.0, 0.2))
        })
    }))?;
    for second in 1..=seconds {
        std::thread::sleep(Duration::from_secs(1));
        println!("{second} s: {:?}", sender.state());
    }
    Ok(())
}

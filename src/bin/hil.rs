//! `contingency-hil` — an apparatus in its own process, without hardware.
//!
//! Speaks the apparatus side of the format in
//! `docs/en/apparatus-wire.md` ([`contingency::hw::wire`]) for a
//! [`VirtualApparatus`]. It runs no schedule: the host does, and sends
//! the reinforcers. Responses come from a script (`--responses`), a file
//! of `response` messages whose `time` counts from `start`.
//!
//! The lines go over standard input and output, or over TCP with
//! `--port`. One session is served, then the program exits. Notes for
//! people go to standard error.

use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::Parser;

use contingency::hw::wire::{ApparatusMessage, HostMessage};
use contingency::hw::{Apparatus, LogKind, VirtualApparatus};
use contingency::{ContingencyError, Reinforcer};

#[derive(Parser, Debug)]
#[command(
    name = "contingency-hil",
    about = "A virtual apparatus in its own process; the host runs the schedule"
)]
struct Cli {
    /// Serve one TCP client on this port instead of standard input and
    /// output; 0 lets the system choose the port.
    #[arg(long)]
    port: Option<u16>,

    /// Address to listen on with `--port`.
    #[arg(long, default_value = "127.0.0.1", requires = "port")]
    host: String,

    /// Name of an operandum. Repeat it for more than one.
    #[arg(long = "operandum", value_name = "NAME", default_value = "main")]
    operanda: Vec<String>,

    /// Name of a reinforcer channel. Repeat it for more than one.
    #[arg(long = "channel", value_name = "NAME", default_value = "food")]
    channels: Vec<String>,

    /// Name of a stimulus. Repeat it for more than one.
    #[arg(long = "stimulus", value_name = "NAME")]
    stimuli: Vec<String>,

    /// File of `response` messages, one per line, to send during the
    /// session. `time` is in seconds from `start`.
    #[arg(long, value_name = "FILE")]
    responses: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let script = match &cli.responses {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            read_script(&text, &cli.operanda).with_context(|| format!("in {}", path.display()))?
        }
        None => Vec::new(),
    };
    let apparatus = VirtualApparatus::new(
        cli.operanda,
        cli.channels,
        cli.stimuli,
        "contingency-hil".into(),
    )?;
    let mut rig = Rig::new(apparatus, script);

    let served = match cli.port {
        None => serve(&mut rig, io::stdin(), io::stdout()),
        Some(port) => {
            let listener = TcpListener::bind((cli.host.as_str(), port))
                .with_context(|| format!("binding {}:{port}", cli.host))?;
            // With `--port 0` the system chooses the port, so print the real one.
            eprintln!("contingency-hil: listening on {}", listener.local_addr()?);
            let (stream, _) = listener.accept().context("accepting a client")?;
            stream.set_nodelay(true).context("setting TCP_NODELAY")?;
            let reader = stream.try_clone().context("cloning the TCP stream")?;
            serve(&mut rig, reader, stream)
        }
    };
    match served {
        // The host went away without `stop`: the end of the session.
        Err(e) if matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset) => {}
        other => other.context("writing to the host")?,
    }

    let count = |kind| {
        let log = rig.apparatus.event_log();
        log.iter().filter(|e| e.kind == kind).count()
    };
    eprintln!(
        "contingency-hil: session over, {} responses, {} reinforcers",
        count(LogKind::Response),
        count(LogKind::Reinforcer)
    );
    Ok(())
}

/// The `response` messages of a script, in the order of their times.
fn read_script(text: &str, operanda: &[String]) -> Result<Vec<Due>> {
    let mut script = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let n = i + 1;
        match ApparatusMessage::parse(line).with_context(|| format!("line {n}"))? {
            Some(ApparatusMessage::Response { time, operandum }) => {
                if time < 0.0 {
                    bail!("line {n}: negative time {time}");
                }
                if !operanda.contains(&operandum) {
                    bail!("line {n}: unknown operandum {operandum:?}; available: {operanda:?}");
                }
                script.push(Due {
                    time,
                    what: What::Response(operandum),
                });
            }
            _ => bail!("line {n}: not a `response` message"),
        }
    }
    script.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(script)
}

/// Something that the apparatus does by itself at `time`.
struct Due {
    time: f64,
    what: What,
}

enum What {
    Response(String),
    ReinforcerDone(String),
}

/// A virtual apparatus with a clock that starts at `start`.
struct Rig {
    apparatus: VirtualApparatus,
    started: Option<Instant>,
    /// In the order of `time`. Nothing is due before `start`.
    due: Vec<Due>,
}

impl Rig {
    fn new(apparatus: VirtualApparatus, script: Vec<Due>) -> Self {
        Self {
            apparatus,
            started: None,
            due: script,
        }
    }

    fn now(&self) -> f64 {
        self.started.map_or(0.0, |t| t.elapsed().as_secs_f64())
    }

    /// How long until the next event; `None` if there is none to wait for.
    fn wait(&self) -> Option<Duration> {
        self.started?;
        let left = self.due.first()?.time - self.now();
        // A time too far away for a `Duration` is as good as never.
        Duration::try_from_secs_f64(left.max(0.0)).ok()
    }

    /// The messages for everything that is due by now.
    fn pass_time(&mut self) -> contingency::Result<Vec<ApparatusMessage>> {
        if self.started.is_none() {
            return Ok(Vec::new());
        }
        let now = self.now();
        let n = self.due.partition_point(|d| d.time <= now);
        let mut out = Vec::with_capacity(n);
        for Due { time, what } in self.due.drain(..n) {
            match what {
                What::Response(operandum) => {
                    self.apparatus.press(operandum, time)?;
                    let responses = self.apparatus.poll_responses(now)?;
                    out.extend(responses.into_iter().map(|r| ApparatusMessage::Response {
                        time: r.time,
                        operandum: r.operandum,
                    }));
                }
                What::ReinforcerDone(channel) => {
                    out.push(ApparatusMessage::ReinforcerDone { time, channel });
                }
            }
        }
        Ok(out)
    }

    /// Do what the host asks, `stop` excepted.
    fn obey(&mut self, msg: HostMessage) -> contingency::Result<Option<ApparatusMessage>> {
        match msg {
            HostMessage::Start { .. } => {
                if self.started.is_some() {
                    return Err(ContingencyError::Hardware("already started".into()));
                }
                self.apparatus.connect()?;
                self.started = Some(Instant::now());
                Ok(Some(ApparatusMessage::Ready { time: 0.0 }))
            }
            HostMessage::Reinforcer {
                operandum,
                channel,
                duration,
                magnitude,
                label,
                ..
            } => {
                if let Some(name) = operandum {
                    let known = self.apparatus.info().operanda;
                    if !known.contains(&name) {
                        return Err(ContingencyError::Hardware(format!(
                            "unknown operandum: {name:?}; available: {known:?}"
                        )));
                    }
                }
                let now = self.now();
                let mut reinforcer = Reinforcer::at(now);
                reinforcer.magnitude = magnitude.unwrap_or(reinforcer.magnitude);
                reinforcer.label = label.unwrap_or(reinforcer.label);
                self.apparatus
                    .deliver_reinforcer(now, &reinforcer, &channel)?;
                // Nothing is presented for real, so without a `duration`
                // the presentation is over at once.
                let time = now + duration.unwrap_or(0.0);
                let at = self.due.partition_point(|d| d.time <= time);
                let what = What::ReinforcerDone(channel);
                self.due.insert(at, Due { time, what });
                Ok(None)
            }
            HostMessage::Stimulus { stimulus, on, .. } => {
                self.apparatus.set_stimulus(self.now(), &stimulus, on)?;
                Ok(None)
            }
            HostMessage::Stop => Ok(None),
        }
    }
}

/// Lines of `reader`, read on their own thread so that a silent host does
/// not hold up what the apparatus does by itself. Closes at end of file.
fn lines_of(reader: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(reader).split(b'\n') {
            let Ok(line) = line else { break };
            if tx.send(String::from_utf8_lossy(&line).into()).is_err() {
                break;
            }
        }
    });
    rx
}

/// Run one session. Only a failure to write is an error; everything the
/// host gets wrong is answered with an `error` message.
fn serve(
    rig: &mut Rig,
    reader: impl Read + Send + 'static,
    mut writer: impl Write,
) -> io::Result<()> {
    let lines = lines_of(reader);
    let error = |e: ContingencyError| ApparatusMessage::Error {
        message: e.to_string(),
    };
    loop {
        let line = match rig.wait() {
            None => lines.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => lines.recv_timeout(wait),
        };
        let mut out = rig.pass_time().unwrap_or_else(|e| vec![error(e)]);
        let mut over = false;
        match line {
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => over = true,
            Ok(line) => match HostMessage::parse(&line) {
                Ok(None) => {}
                Ok(Some(HostMessage::Stop)) => over = true,
                Ok(Some(msg)) => out.extend(rig.obey(msg).unwrap_or_else(|e| Some(error(e)))),
                Err(e) => out.push(error(e)),
            },
        }
        for msg in &out {
            writer.write_all(msg.to_line().as_bytes())?;
        }
        writer.flush()?;
        if over {
            let _ = rig.apparatus.disconnect();
            return Ok(());
        }
    }
}

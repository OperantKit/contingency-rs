//! The `contingency-hil` binary as the apparatus of a session: this test
//! is the host. It runs the schedule and talks to the binary with
//! `hw::wire`, over standard input and output and over TCP.
//!
//! Every wait has a limit, and the child process is killed if a test
//! panics.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use contingency::hw::wire::{ApparatusMessage, HostMessage};
use contingency::{from_spec_str, ResponseEvent};

const LIMIT: Duration = Duration::from_secs(20);

struct Apparatus {
    child: Child,
    to: Option<Box<dyn Write>>,
    from: Receiver<String>,
}

impl Drop for Apparatus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn lines(reader: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn command(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_contingency-hil"));
    command.args(args);
    command
}

impl Apparatus {
    fn stdio(args: &[&str]) -> Self {
        let mut child = command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let to = Box::new(child.stdin.take().unwrap());
        let from = lines(child.stdout.take().unwrap());
        Self {
            child,
            to: Some(to),
            from,
        }
    }

    fn tcp(args: &[&str]) -> Self {
        let mut child = command(args)
            .args(["--port", "0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Read on to the end, so that the program can always write its notes.
        let notes = lines(child.stderr.take().unwrap());
        let said = notes.recv_timeout(LIMIT).unwrap();
        thread::spawn(move || notes.iter().for_each(drop));
        let (_, address) = said.split_once("listening on ").expect(&said);
        let stream = TcpStream::connect(address).unwrap();
        Self {
            child,
            from: lines(stream.try_clone().unwrap()),
            to: Some(Box::new(stream)),
        }
    }

    fn send_line(&mut self, line: &str) {
        let to = self.to.as_mut().unwrap();
        to.write_all(line.as_bytes()).unwrap();
        to.flush().unwrap();
    }

    fn send(&mut self, msg: HostMessage) {
        self.send_line(&msg.to_line());
    }

    fn next(&self) -> ApparatusMessage {
        let line = self.from.recv_timeout(LIMIT).expect("a line in time");
        ApparatusMessage::parse(&line).unwrap().expect(&line)
    }

    fn next_error(&self) -> String {
        match self.next() {
            ApparatusMessage::Error { message } => message,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    fn start(&mut self) {
        self.send(HostMessage::Start { session_id: None });
        assert!(matches!(self.next(), ApparatusMessage::Ready { .. }));
    }

    /// The stream closes without another line and the program succeeds.
    fn assert_over(&mut self) {
        assert_eq!(
            self.from.recv_timeout(LIMIT),
            Err(RecvTimeoutError::Disconnected)
        );
        let deadline = Instant::now() + LIMIT;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("contingency-hil did not exit");
    }
}

/// A script file that is removed at the end of the test.
struct Script(PathBuf);

impl Script {
    fn new(name: &str, text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hil-{}-{name}.jsonl", std::process::id()));
        std::fs::write(&path, text).unwrap();
        Self(path)
    }

    fn arg(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn presses(n: usize) -> String {
    (1..=n)
        .map(|i| {
            ApparatusMessage::Response {
                time: i as f64 * 0.01,
                operandum: "main".into(),
            }
            .to_line()
        })
        .collect()
}

fn reinforcer(channel: &str, duration: Option<f64>) -> HostMessage {
    HostMessage::Reinforcer {
        time: 0.0,
        operandum: None,
        channel: channel.into(),
        duration,
        magnitude: None,
        label: None,
    }
}

/// Seven responses on FR 3, with the schedule on this side of the line.
fn fr3_session(mut apparatus: Apparatus) {
    let mut schedule = from_spec_str(r#"{"type":"FR","params":{"n":3}}"#).unwrap();
    apparatus.start();
    let (mut responses, mut reinforcers, mut done) = (0, 0, 0);
    while responses < 7 || done < reinforcers {
        match apparatus.next() {
            ApparatusMessage::Response { time, operandum } => {
                responses += 1;
                let event = ResponseEvent { time, operandum };
                let outcome = schedule.step(time, Some(&event)).unwrap();
                if let Some(r) = outcome.reinforcer {
                    reinforcers += 1;
                    apparatus.send(HostMessage::Reinforcer {
                        time: r.time,
                        operandum: Some("main".into()),
                        channel: "food".into(),
                        duration: Some(0.001),
                        magnitude: Some(r.magnitude),
                        label: Some(r.label),
                    });
                }
            }
            ApparatusMessage::ReinforcerDone { channel, .. } => {
                assert_eq!(channel, "food");
                done += 1;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!((responses, reinforcers, done), (7, 2, 2));
    apparatus.send(HostMessage::Stop);
    apparatus.assert_over();
}

#[test]
fn the_host_runs_fr3_over_standard_input_and_output() {
    let script = Script::new("fr3-stdio", &presses(7));
    fr3_session(Apparatus::stdio(&["--responses", script.arg()]));
}

#[test]
fn the_host_runs_fr3_over_tcp() {
    let script = Script::new("fr3-tcp", &presses(7));
    fr3_session(Apparatus::tcp(&["--responses", script.arg()]));
}

#[test]
fn every_host_example_of_the_document_is_obeyed() {
    let doc = include_str!("../docs/en/apparatus-wire.md");
    let block = doc.split("```jsonl\n").nth(1).unwrap();
    let examples: Vec<&str> = block.split("```").next().unwrap().lines().collect();
    let mut apparatus = Apparatus::stdio(&["--operandum", "left", "--stimulus", "house_light"]);
    let mut got = Vec::new();
    for line in examples {
        // The 3 s of food would hold the test up; the rest is as written.
        apparatus.send_line(&format!("{}\n", line.replace("3.0", "0.0")));
        if line.contains(r#""reinforcer""#) || line.contains(r#""start""#) {
            got.push(apparatus.next());
        }
    }
    assert!(matches!(
        got[..],
        [
            ApparatusMessage::Ready { .. },
            ApparatusMessage::ReinforcerDone { .. },
            ApparatusMessage::ReinforcerDone { .. }
        ]
    ));
    // The stimulus drew no `error`, and `stop` ended the session.
    apparatus.assert_over();
}

#[test]
fn reinforcer_done_comes_after_the_duration() {
    let mut apparatus = Apparatus::stdio(&["--channel", "food", "--channel", "water"]);
    apparatus.start();
    let sent = Instant::now();
    apparatus.send(reinforcer("food", Some(0.5)));
    apparatus.send(reinforcer("water", None));
    // Without a duration it is over at once, before the food.
    let done = || match apparatus.next() {
        ApparatusMessage::ReinforcerDone { time, channel } => (channel, time),
        other => panic!("expected reinforcer_done, got {other:?}"),
    };
    let (first, second) = (done(), done());
    assert_eq!((first.0.as_str(), second.0.as_str()), ("water", "food"));
    assert!(sent.elapsed() >= Duration::from_millis(500));
    assert!(second.1 > first.1);
}

#[test]
fn nothing_happens_before_start() {
    let script = Script::new("before-start", &presses(3));
    let mut apparatus = Apparatus::stdio(&["--responses", script.arg()]);
    apparatus.send(reinforcer("food", None));
    assert!(apparatus.next_error().contains("not connected"));
    assert_eq!(
        apparatus.from.recv_timeout(Duration::from_millis(200)),
        Err(RecvTimeoutError::Timeout)
    );
    apparatus.start();
    assert!(matches!(
        apparatus.next(),
        ApparatusMessage::Response { .. }
    ));
}

#[test]
fn what_cannot_be_done_is_answered_with_an_error_and_the_session_goes_on() {
    let mut apparatus = Apparatus::stdio(&[]);
    apparatus.start();
    for (line, said) in [
        ("not json", "cannot read line"),
        (r#"{"type":"start"}"#, "already started"),
        (
            r#"{"type":"reinforcer","time":0,"channel":"water"}"#,
            "unknown reinforcer channel",
        ),
        (
            r#"{"type":"reinforcer","time":0,"channel":"food","operandum":"left"}"#,
            "unknown operandum",
        ),
        (
            r#"{"type":"stimulus","time":0,"stimulus":"tone","on":true}"#,
            "unknown stimulus",
        ),
    ] {
        apparatus.send_line(&format!("{line}\n"));
        let message = apparatus.next_error();
        assert!(message.contains(said), "{message}");
    }
    // Unknown types and responses sent by the host draw no answer.
    apparatus.send_line("{\"type\":\"later\"}\n");
    apparatus.send_line("{\"type\":\"response\",\"time\":1,\"operandum\":\"main\"}\n");
    apparatus.send(reinforcer("food", None));
    assert!(matches!(
        apparatus.next(),
        ApparatusMessage::ReinforcerDone { .. }
    ));
}

#[test]
fn closing_the_stream_ends_the_session() {
    let mut apparatus = Apparatus::stdio(&[]);
    apparatus.start();
    apparatus.to = None;
    apparatus.assert_over();
}

#[test]
fn a_bad_script_or_a_schedule_stops_the_program_at_once() {
    let script = Script::new(
        "bad",
        "{\"type\":\"response\",\"time\":1,\"operandum\":\"left\"}\n",
    );
    let output = command(&["--responses", script.arg()]).output().unwrap();
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("unknown operandum"), "{said}");

    // The program runs no schedule, so it must not accept one in silence.
    let output = command(&["--schedule", r#"{"type":"CRF"}"#])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

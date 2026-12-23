//! The outer layer, and the only one that does I/O: the stdout guard, the
//! threads, and the loop around [`Owner`] (DESIGN §19.3.2 item 3).

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::host::refusal;
use crate::lines::{self, Line, Lines, MAX_LINE_ENV};
use crate::owner::{Gauges, InFlightNow, Input, Outgoing, Owner, Running, StatusCell};
use crate::protocol::{self, HEARTBEAT_WRITES, Request};
use crate::registry::NetEntry;

/// The heartbeat period when the environment does not set one.
const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(30);

/// The environment variable that overrides the heartbeat period, in
/// milliseconds. Meant for tests, which cannot wait 30 seconds.
pub(crate) const HEARTBEAT_ENV: &str = "PETRITYPE_RUNNER_HEARTBEAT_MS";

/// How many messages may wait for the owner loop: requests and the returns
/// of transition functions. While that many wait, the reader reads no more
/// of stdin, so a host that writes faster than the net is served is slowed
/// down, never held in memory.
const OWNER_QUEUE: usize = 1024;

/// How many batches of lines may wait for the writer. While that many wait,
/// the host is reading nothing, and the owner loop waits for it.
const WRITER_QUEUE: usize = 1024;

/// How long the process waits at exit for the writer to write what waits:
/// a host that reads nothing more cannot keep the process from ending.
const EXIT_FLUSH: Duration = Duration::from_secs(5);

const USAGE: &str = "usage: <binary> [--net <name>]              serve the net protocol on stdin and stdout\n       \
                     <binary> [--net <name>] --describe   print the nets this binary carries as one JSON line\n\n  \
                     --net <name>   carry the net registered as <name> alone, so that describe lists it only";

/// Runs a net process: the whole of a runner binary's `main`.
///
/// - With no arguments, serves the net protocol on stdin and stdout until
///   `shutdown` or end of file, and exits 0.
/// - With `--describe`, prints the `describe` answer as one JSON line and
///   exits 0; this is how a build step learns what the binary carries.
/// - With `--net <name>`, before or after `--describe` or alone, carries
///   the one net registered as `<name>` and no other, so that `describe`
///   lists that net alone and `load` knows no other. This is how a host
///   replays a shared transcript of PROTOCOL.md §11 against the binary
///   over pipes, since a shared transcript is recorded against a runner
///   carrying its own net alone and may pin `describe` in full. A name the
///   binary does not carry is refused on stderr, with the names it does
///   carry, and the binary exits 2.
/// - With anything else, prints usage on stderr and exits 2.
///
/// While serving, file descriptor 1 is moved, for the rest of the process
/// (Unix only): the protocol keeps a private copy of the real stdout, opened
/// close-on-exec, and fd 1 becomes a copy of stderr. Whatever writes to
/// stdout from then on, a `println!` in a transition function, a library,
/// another thread, lands on stderr instead of corrupting the protocol, and
/// a child process a function starts inherits stderr as its stdout and
/// never the protocol stream. Anything written to stdout before `main` is
/// flushed first. Elsewhere stdout is shared, and nothing else may print to
/// it. So `main` is meant to be the whole of the binary's `main`, called
/// once: called again, it would take stderr for the protocol.
///
/// The heartbeat goes out every 30 seconds, or every
/// `PETRITYPE_RUNNER_HEARTBEAT_MS` milliseconds when that variable is set.
/// A heartbeat's `marking_stamp` is that of the lines written before it,
/// so it never runs ahead of a notification or falls behind one. A request
/// line is at most 4 MiB long without its newline, or
/// `PETRITYPE_RUNNER_MAX_LINE_BYTES` bytes when that variable holds a
/// positive integer: a longer one is skipped up to its newline without
/// being held and answered with `invalid_params` and the `id` `""`, and
/// the process serves the lines after it, as the Python runner does
/// (PROTOCOL.md §2).
///
/// The loop around the owner waits for a request, a function's return,
/// which the net tells it ([`Owner::wake_on_return`]), or the earliest
/// real-time limit of a firing in flight or, while a run goes, the next
/// thing due on the clock ([`Owner::wake_in`]), and for nothing else: no
/// poll and no periodic look. The tick a running net asks for once a turn
/// ended within a request waits behind every request that has come in, so a
/// `stop` sent then is answered before the net fires again.
///
/// What waits between the threads is bounded: while 1024 requests and
/// returns wait for the owner, stdin is not read further, and while 1024
/// batches of lines wait to be written, the owner serves nothing more, so
/// neither a host that writes faster than it is served nor one that stops
/// reading is buffered for without end. At exit the process waits 5 seconds
/// at most for its last lines to be written, then ends with whatever the
/// host has not read, abandoning the functions that have not returned. It
/// exits 1 when it cannot start one of its threads. A function runs on the
/// thread its launch started for it, unless its transition is inline.
///
/// `nets` is any list of entries, for example an array:
///
/// ```no_run
/// # use petritype_runner::{NetEntry, Params, LoadError};
/// # fn build(_: &Params) -> Result<petritype::Net, LoadError> { unimplemented!() }
/// fn main() -> std::process::ExitCode {
///     petritype_runner::main([NetEntry::new("my-net", build)])
/// }
/// ```
pub fn main(nets: impl IntoIterator<Item = NetEntry>) -> ExitCode {
    main_serving(nets, None)
}

/// [`main`], every net loaded or reset handing the tasks of its async
/// functions to `spawner`, the executor the binary runs
/// ([`Owner::set_spawner`]). Without one, as with [`main`], a launch of
/// an async function is refused `no_spawner`.
///
/// ```no_run
/// # use petritype_runner::{NetEntry, Params, LoadError};
/// # fn build(_: &Params) -> Result<petritype::Net, LoadError> { unimplemented!() }
/// # fn executor() -> petritype::Spawner { unimplemented!() }
/// fn main() -> std::process::ExitCode {
///     petritype_runner::main_with_spawner([NetEntry::new("my-net", build)], executor())
/// }
/// ```
pub fn main_with_spawner(
    nets: impl IntoIterator<Item = NetEntry>,
    spawner: petritype::Spawner,
) -> ExitCode {
    main_serving(nets, Some(spawner))
}

/// [`main`], with the spawner a host gave, if one.
fn main_serving(
    nets: impl IntoIterator<Item = NetEntry>,
    spawner: Option<petritype::Spawner>,
) -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Some(command) = parse_args(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let mut nets: Vec<NetEntry> = nets.into_iter().collect();
    if let Some(name) = &command.net {
        match one_net(nets, name) {
            Ok(net) => nets = vec![net],
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(2);
            }
        }
    }
    if command.describe {
        let owner = Owner::new(nets, StatusCell::default(), DEFAULT_HEARTBEAT);
        match protocol::to_line(owner.describe()) {
            Ok(line) => {
                println!("{line}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("petritype-runner: the describe answer is not JSON: {error}");
                ExitCode::FAILURE
            }
        }
    } else {
        serve(nets, spawner)
    }
}

/// What the command line asks for: `--describe`, and `--net <name>`, each
/// at most once and in either order.
#[derive(Clone, Debug, Default, PartialEq)]
struct Command {
    describe: bool,
    net: Option<OsString>,
}

/// The command the arguments spell, or `None` for anything else: an
/// unknown argument, one given twice, or `--net` with no name after it.
fn parse_args(args: &[OsString]) -> Option<Command> {
    let mut command = Command::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--describe" && !command.describe {
            command.describe = true;
        } else if arg == "--net" && command.net.is_none() {
            command.net = Some(args.next()?.clone());
        } else {
            return None;
        }
    }
    Some(command)
}

/// The entry registered as `name`, the first if several are, as `load`
/// would find it; or the message that refuses the name, listing the nets
/// there are.
fn one_net(nets: Vec<NetEntry>, name: &OsString) -> Result<NetEntry, String> {
    let carried: Vec<&str> = nets.iter().map(NetEntry::name).collect();
    let carried = if carried.is_empty() {
        "no nets".to_owned()
    } else {
        carried.join(", ")
    };
    let message = format!(
        "petritype-runner: unknown net {:?} for --net; this binary carries {carried}",
        name.to_string_lossy(),
    );
    nets.into_iter()
        .find(|entry| name == entry.name())
        .ok_or(message)
}

/// What the owner loop receives.
enum Message {
    Input(Input),
    /// A line the reader answered itself: a malformed request.
    Line(String),
    /// Stdin is at end of file.
    Eof,
}

/// What the writer receives.
enum WriterMessage {
    /// Lines to write together, in order, then flush, and, for the owner's
    /// lines, the owner's state once they are written: what the heartbeats
    /// after them say.
    Batch(Vec<String>, Option<Written>),
    /// A heartbeat to write, if a net is loaded, with the marking stamp of
    /// the lines written before it.
    Heartbeat(Beat),
    /// Flush and stop.
    Done,
}

/// The owner's state after a batch of its lines, as the writer keeps it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Written {
    loaded: bool,
    marking_stamp: u64,
}

impl Written {
    fn of(owner: &Owner) -> Written {
        Written {
            loaded: owner.is_loaded(),
            marking_stamp: owner.marking_stamp(),
        }
    }
}

/// What the heartbeat thread read when it woke: what is in flight, and
/// whether the net runs.
#[derive(Debug, Clone, Default)]
struct Beat {
    in_flight: InFlightNow,
    running: Running,
}

impl Beat {
    /// The `heartbeat` line, after lines that left the owner as `written`
    /// says; `None` while no net is loaded.
    fn line(self, written: Written) -> Option<String> {
        if !written.loaded {
            return None;
        }
        let line = self
            .in_flight
            .heartbeat(written.marking_stamp, self.running)
            .to_line()
            .expect(HEARTBEAT_WRITES);
        Some(line)
    }
}

fn heartbeat_period() -> Duration {
    std::env::var(HEARTBEAT_ENV)
        .ok()
        .and_then(|ms| ms.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map_or(DEFAULT_HEARTBEAT, Duration::from_millis)
}

/// The longest request line read, in bytes without its newline:
/// `PETRITYPE_RUNNER_MAX_LINE_BYTES` when it holds a positive integer,
/// else 4 MiB.
fn max_line_bytes() -> usize {
    lines::max_line_bytes(std::env::var(MAX_LINE_ENV).ok().as_deref())
}

/// Starts a thread named `name`, or says on stderr why it could not.
fn spawn<T: Send + 'static>(
    name: &str,
    run: impl FnOnce() -> T + Send + 'static,
) -> Option<thread::JoinHandle<T>> {
    match thread::Builder::new().name(name.to_owned()).spawn(run) {
        Ok(handle) => Some(handle),
        Err(error) => {
            eprintln!("petritype-runner: cannot start the {name} thread: {error}");
            None
        }
    }
}

fn serve(nets: Vec<NetEntry>, spawner: Option<petritype::Spawner>) -> ExitCode {
    let stdout = match guard_stdout() {
        Ok(stdout) => stdout,
        Err(error) => {
            eprintln!("petritype-runner: cannot take stdout for the protocol: {error}");
            return ExitCode::FAILURE;
        }
    };
    let status = StatusCell::default();
    let mut owner = Owner::new(nets, Arc::clone(&status), heartbeat_period());
    if let Some(spawner) = spawner {
        owner.set_spawner(spawner);
    }
    let max_line = max_line_bytes();
    let gauges = owner.gauges();
    let period = owner.heartbeat();

    let (to_owner, inbox) = mpsc::sync_channel::<Message>(OWNER_QUEUE);
    // A transition function's return is told on the loop's own channel. It
    // must not wait: with the channel full, the loop has inputs enough, and
    // the next of them lands what has returned.
    let returns = to_owner.clone();
    owner.wake_on_return(move || {
        let _ = returns.try_send(Message::Input(Input::Returned));
    });
    let (to_writer, writer_inbox) = mpsc::sync_channel::<WriterMessage>(WRITER_QUEUE);
    // Never sent on: the writer drops its end when it stops, which is what
    // the loop waits for at exit.
    let (writer_alive, writer_stopped) = mpsc::channel::<()>();
    let writer = spawn("petritype-runner writer", move || {
        let _alive = writer_alive;
        let mut stdout = stdout;
        write_lines(&mut stdout, &writer_inbox);
    });
    let Some(writer) = writer else {
        return ExitCode::FAILURE;
    };
    let reader = spawn("petritype-runner reader", {
        let to_owner = to_owner.clone();
        move || read_lines(&to_owner, max_line)
    });
    let heartbeat = spawn("petritype-runner heartbeat", {
        let to_writer = to_writer.clone();
        move || beat(period, &status, &gauges, &to_writer)
    });
    drop(to_owner);
    if reader.is_none() || heartbeat.is_none() {
        finish(writer, &to_writer, &writer_stopped);
        return ExitCode::FAILURE;
    }

    let mut tick_waiting = false;
    // What the writer has last been given.
    let mut written = Written::default();
    while let Some(message) = next_message(&inbox, &mut tick_waiting, owner.wake_in()) {
        let input = match message {
            Message::Input(input) => input,
            Message::Line(line) => {
                if to_writer
                    .send(WriterMessage::Batch(vec![line], None))
                    .is_err()
                {
                    break;
                }
                continue;
            }
            Message::Eof => break,
        };
        let mut batch = Vec::new();
        let mut exit = false;
        for outgoing in owner.handle(input) {
            match outgoing {
                Outgoing::Line(line) => batch.push(line),
                Outgoing::Exit => exit = true,
            }
        }
        // The marking stamp moves with the lines that tell of it, so a batch of
        // none rarely changes it; when it does, it goes all the same.
        let after = Written::of(&owner);
        if (!batch.is_empty() || after != written)
            && to_writer
                .send(WriterMessage::Batch(batch, Some(after)))
                .is_err()
        {
            break;
        }
        written = after;
        if exit {
            break;
        }
        if owner.wants_tick() {
            tick_waiting = true;
        }
    }

    finish(writer, &to_writer, &writer_stopped);
    ExitCode::SUCCESS
}

/// The heartbeat thread: every `period`, a heartbeat to the writer, which
/// writes it with the marking stamp of the lines before it, until the
/// writer has gone. It is not waited for: while the writer is a full queue
/// behind, the host is reading nothing and the heartbeat is let go. It reads the status
/// cell, and tells the owner nothing.
fn beat(
    period: Duration,
    status: &StatusCell,
    gauges: &Gauges,
    to_writer: &SyncSender<WriterMessage>,
) {
    loop {
        thread::sleep(period);
        let beat = Beat {
            in_flight: lock(status).clone(),
            running: gauges.running(),
        };
        if let Err(TrySendError::Disconnected(_)) =
            to_writer.try_send(WriterMessage::Heartbeat(beat))
        {
            return;
        }
    }
}

/// Tells the writer to stop once it has written what waits, and waits for
/// it [`EXIT_FLUSH`] at most: a host that reads none of the process's
/// output cannot keep it from ending. A writer still writing then is left
/// to end with the process.
fn finish(
    writer: thread::JoinHandle<()>,
    to_writer: &SyncSender<WriterMessage>,
    stopped: &Receiver<()>,
) {
    let deadline = Instant::now() + EXIT_FLUSH;
    let gone = |left: Duration| {
        matches!(
            stopped.recv_timeout(left),
            Err(RecvTimeoutError::Disconnected)
        )
    };
    let mut done = WriterMessage::Done;
    let ended = loop {
        match to_writer.try_send(done) {
            Ok(()) => break gone(deadline.saturating_duration_since(Instant::now())),
            Err(TrySendError::Disconnected(_)) => break true,
            Err(TrySendError::Full(back)) => {
                done = back;
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break false;
                }
                // A full queue: the writer is behind. Wait a moment for room,
                // or for the writer to stop.
                if gone(left.min(Duration::from_millis(10))) {
                    break true;
                }
            }
        }
    };
    if ended {
        let _ = writer.join();
    } else {
        eprintln!(
            "petritype-runner: the protocol stream was not read to the end within {EXIT_FLUSH:?} of exit; the lines still waiting are lost"
        );
    }
}

/// The next message for the owner loop, with every tick held back until
/// nothing else waits: `None` once every sender is gone.
///
/// A tick that comes in is not handed out at once. It sets `tick_waiting`,
/// and the loop gets [`Input::Tick`] only when the channel is empty, so the
/// ticks that came in while the owner was busy count as one, and a request
/// that arrived during an inline transition function is handled when that
/// function lands, before any tick fires the net again. The loop sets
/// `tick_waiting` itself when the owner [wants a tick](Owner::wants_tick),
/// and waits no longer than `wake_in` for a message before it hands out a
/// tick of its own ([`Owner::wake_in`]).
fn next_message(
    inbox: &Receiver<Message>,
    tick_waiting: &mut bool,
    wake_in: Option<Duration>,
) -> Option<Message> {
    loop {
        let message = match inbox.try_recv() {
            Ok(message) => message,
            Err(TryRecvError::Empty) if *tick_waiting => {
                *tick_waiting = false;
                return Some(Message::Input(Input::Tick));
            }
            Err(TryRecvError::Empty) => match wake_in {
                None => inbox.recv().ok()?,
                // The owner wants a tick by then, to fail a firing whose
                // time is up.
                Some(wait) => match inbox.recv_timeout(wait) {
                    Ok(message) => message,
                    Err(RecvTimeoutError::Timeout) => return Some(Message::Input(Input::Tick)),
                    Err(RecvTimeoutError::Disconnected) => return None,
                },
            },
            Err(TryRecvError::Disconnected) => return None,
        };
        if let Message::Input(Input::Tick) = message {
            *tick_waiting = true;
            continue;
        }
        return Some(message);
    }
}

/// Stdin, line by line, each at most `max` bytes, into the owner's
/// channel. A line that is not a request, too long or not UTF-8 among them,
/// is answered here, with `invalid_params` (PROTOCOL.md §2).
fn read_lines(to_owner: &SyncSender<Message>, max: usize) {
    for line in Lines::new(io::stdin().lock(), max) {
        let refused = match line {
            Line::Text(text) => match Request::parse(&text) {
                Ok(request) => {
                    if to_owner
                        .send(Message::Input(Input::Request(request)))
                        .is_err()
                    {
                        return;
                    }
                    continue;
                }
                Err(malformed) => refusal(malformed.id, malformed.message),
            },
            Line::Refused(message) => refusal("", message),
        };
        if let Some(answer) = refused
            && to_owner.send(Message::Line(answer)).is_err()
        {
            return;
        }
    }
    let _ = to_owner.send(Message::Eof);
}

/// Writes whole batches, flushing after each, so that nothing can come
/// between a request's notifications and its response, and the heartbeats
/// between them, each with the marking stamp of the owner's last batch.
/// Stops on [`WriterMessage::Done`], when every sender has gone, or when a
/// write fails.
fn write_lines(out: &mut dyn Write, inbox: &Receiver<WriterMessage>) {
    let mut written = Written::default();
    for message in inbox {
        let lines = match message {
            WriterMessage::Batch(lines, after) => {
                if let Some(after) = after {
                    written = after;
                }
                lines
            }
            WriterMessage::Heartbeat(beat) => match beat.line(written) {
                Some(line) => vec![line],
                None => continue,
            },
            WriterMessage::Done => break,
        };
        for line in lines {
            if writeln!(out, "{line}").is_err() {
                return;
            }
        }
        if out.flush().is_err() {
            return;
        }
    }
    let _ = out.flush();
}

/// Keeps a private copy of the real stdout for the protocol and points file
/// descriptor 1 at stderr, so that a transition function's `println!`
/// cannot corrupt the protocol stream.
#[cfg(unix)]
fn guard_stdout() -> io::Result<Box<dyn Write + Send>> {
    io::stdout().flush()?;
    // Close-on-exec, and above the standard three: a child process a
    // transition function spawns must not inherit the protocol stream.
    let protocol = rustix::io::fcntl_dupfd_cloexec(io::stdout(), 3)?;
    rustix::stdio::dup2_stdout(io::stderr())?;
    Ok(Box::new(io::BufWriter::new(std::fs::File::from(protocol))))
}

/// No guard where there are no file descriptors to move: stdout is shared.
#[cfg(not(unix))]
fn guard_stdout() -> io::Result<Box<dyn Write + Send>> {
    Ok(Box::new(io::stdout()))
}

fn lock<T>(cell: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    cell.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    fn net(name: &str) -> Option<OsString> {
        Some(OsString::from(name))
    }

    #[test]
    fn the_arguments() {
        assert_eq!(parse_args(&args(&[])), Some(Command::default()));
        let describe = Command {
            describe: true,
            net: None,
        };
        assert_eq!(parse_args(&args(&["--describe"])), Some(describe));
        let one = Command {
            describe: false,
            net: net("odd-names"),
        };
        assert_eq!(parse_args(&args(&["--net", "odd-names"])), Some(one));
        let both = Command {
            describe: true,
            net: net("workshop"),
        };
        for words in [
            ["--net", "workshop", "--describe"],
            ["--describe", "--net", "workshop"],
        ] {
            assert_eq!(parse_args(&args(&words)), Some(both.clone()));
        }
        // A name may be anything, a flag's spelling included.
        let odd = Command {
            describe: false,
            net: net("--describe"),
        };
        assert_eq!(parse_args(&args(&["--net", "--describe"])), Some(odd));
        for words in [
            &["--net"][..],
            &["--describe", "--describe"],
            &["--net", "a", "--net", "b"],
            &["--frobnicate"],
            &["workshop"],
        ] {
            assert_eq!(parse_args(&args(words)), None, "{words:?}");
        }
    }

    #[test]
    fn a_heartbeat_carries_the_marking_stamp_of_the_lines_written_before_it() {
        let (to_writer, inbox) = mpsc::sync_channel(16);
        let beat = || {
            WriterMessage::Heartbeat(Beat {
                in_flight: InFlightNow::default(),
                running: Running { is: true, stamp: 1 },
            })
        };
        let after = |stamp| {
            Some(Written {
                loaded: true,
                marking_stamp: stamp,
            })
        };
        let messages = [
            // Nothing loaded yet: no heartbeat.
            beat(),
            WriterMessage::Batch(vec![r#"{"method":"landed"}"#.into()], after(3)),
            beat(),
            // A refusal the reader made moves nothing.
            WriterMessage::Batch(vec![r#"{"id":""}"#.into()], None),
            beat(),
            WriterMessage::Batch(vec![r#"{"method":"added"}"#.into()], after(5)),
            beat(),
            WriterMessage::Done,
            beat(),
        ];
        for message in messages {
            to_writer.send(message).unwrap();
        }
        let mut out = Vec::new();
        write_lines(&mut out, &inbox);
        let lines: Vec<serde_json::Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let told: Vec<String> = lines
            .iter()
            .map(|line| match line["method"].as_str() {
                Some("heartbeat") => format!("heartbeat {}", line["params"]["marking_stamp"]),
                Some(method) => method.to_owned(),
                None => "refusal".to_owned(),
            })
            .collect();
        assert_eq!(
            told,
            [
                "landed",
                "heartbeat 3",
                "refusal",
                "heartbeat 3",
                "added",
                "heartbeat 5"
            ]
        );
    }

    #[test]
    fn one_net_of_several() {
        let build = |_: &crate::Params| -> Result<petritype::Net, crate::LoadError> {
            Ok(petritype::NetBuilder::new().build()?)
        };
        let nets = || {
            vec![
                NetEntry::new("first", build),
                NetEntry::new("second", build),
            ]
        };
        let found = one_net(nets(), &OsString::from("second")).unwrap();
        assert_eq!(found.name(), "second");
        let refused = one_net(nets(), &OsString::from("third")).err().unwrap();
        assert_eq!(
            refused,
            "petritype-runner: unknown net \"third\" for --net; this binary carries first, second"
        );
        let none = one_net(Vec::new(), &OsString::from("x")).err().unwrap();
        assert!(none.ends_with("this binary carries no nets"), "{none}");
    }
}

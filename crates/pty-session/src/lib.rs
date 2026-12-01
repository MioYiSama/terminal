//! A program running in a pseudo terminal (Unix pty / Windows ConPTY), with
//! its I/O on background threads so the caller never blocks on the child
//! process, and quoting rules for the shell it runs.

use std::error::Error;
use std::fmt;
use std::io::{self, Read, Write};
use std::mem;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use futures::SinkExt;
use futures::channel::mpsc::{Receiver, Sender, channel};
use futures::executor::block_on;
use pty::{Child, Killer, Master};

mod shell;

pub use pty::{Command, PtySize};
pub use shell::ShellKind;

/// How long output may still arrive after the shell exits. The reader is
/// usually done at once (Unix hangs up when the last process holding the
/// pty exits); ConPTY keeps its pipe open, and background jobs can keep a
/// Unix pty open, so the wait is bounded.
const EXIT_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);
/// Bytes read from the pty at once; each `Output` event holds at most this.
const READ_SIZE: usize = 64 * 1024;
/// `Output` events queued for the consumer. When it falls behind, the
/// reader waits, the pty fills up and the program blocks on its writes, so
/// at most about this many reads are buffered.
const OUTPUT_QUEUE: usize = 16;
/// Input queued for a program that is not reading it. Beyond this, input is
/// dropped: replies to queries the program keeps sending would otherwise
/// pile up without bound.
const MAX_PENDING_INPUT: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyEvent {
    Output(Vec<u8>),
    /// The shell exited (or its output ended). Sent once, after all output
    /// that arrived in time.
    Exited,
}

/// A running program attached to a pty. Dropping it kills the program.
pub struct Pty {
    master: Master,
    input: mpsc::Sender<Vec<u8>>,
    /// Bytes sent to `input` and not yet written.
    pending_input: Arc<AtomicUsize>,
    killer: Killer,
    shell: ShellKind,
}

/// The step of [`Pty::spawn`] that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpawnStep {
    Program,
    Reader,
    Writer,
    WaiterThread,
    ReaderThread,
    WriterThread,
}

/// [`Pty::spawn`] could not start the program or its I/O threads. No
/// process is left running.
#[derive(Debug)]
pub struct SpawnError {
    step: SpawnStep,
    source: io::Error,
}

impl SpawnError {
    /// Wraps the I/O error of `step`, for `map_err`.
    fn at(step: SpawnStep) -> impl FnOnce(io::Error) -> Self {
        move |source| Self { step, source }
    }
}

impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.step {
            SpawnStep::Program => "spawn shell",
            SpawnStep::Reader => "pty reader",
            SpawnStep::Writer => "pty writer",
            SpawnStep::WaiterThread => "spawn waiter thread",
            SpawnStep::ReaderThread => "spawn reader thread",
            SpawnStep::WriterThread => "spawn writer thread",
        })
    }
}

impl Error for SpawnError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.source)
    }
}

/// [`Pty::write`] dropped input because the program left too much unread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputDropped {
    bytes: usize,
}

impl InputDropped {
    /// How many bytes were dropped.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl fmt::Display for InputDropped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "dropped {} bytes of input: the program is not reading",
            self.bytes
        )
    }
}

impl Error for InputDropped {}

/// What the reader thread is doing, so the waiter can tell a quiet pty from
/// a reader held up by a busy consumer.
#[derive(Default)]
struct ReaderProgress {
    /// Blocked reading the pty.
    waiting: AtomicBool,
    /// Reads completed so far.
    reads: AtomicUsize,
}

/// Kills the child unless disarmed, so a failed start leaves no process.
struct KillOnDrop(Option<Killer>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(killer) = &self.0 {
            let _ = killer.kill();
        }
    }
}

impl Pty {
    /// Run `cmd` in a new pty of `size`. Output and exit notifications
    /// arrive on the returned channel; the program blocks on its writes
    /// while the channel is full.
    ///
    /// # Errors
    ///
    /// Fails if the program cannot be started or a pty handle or I/O thread
    /// cannot be created; the program is killed in that case.
    pub fn spawn(cmd: &Command, size: PtySize) -> Result<(Self, Receiver<PtyEvent>), SpawnError> {
        let shell = ShellKind::of(&cmd.program());
        let (master, mut child) =
            pty::spawn(cmd, size).map_err(SpawnError::at(SpawnStep::Program))?;
        let killer = child.killer();
        let mut guard = KillOnDrop(Some(killer.clone()));

        let (mut events_tx, events_rx) = channel::<PtyEvent>(OUTPUT_QUEUE);
        let (reader_done_tx, reader_done_rx) = mpsc::channel::<()>();
        // Output, then `Exited` at EOF. Either the reader or the waiter
        // reports the exit; the consumer stops at the first.
        let mut output_tx: Sender<PtyEvent> = events_tx.clone();
        let reader_progress = Arc::new(ReaderProgress::default());
        let progress = reader_progress.clone();

        // ConPTY keeps the output pipe open after the shell exits, so exit is
        // detected by waiting on the child. Output the shell wrote before
        // exiting may still be in flight: let the reader drain it first, so
        // `Exited` comes after it. Give up once the pty stays quiet, but not
        // while the reader is only waiting for the consumer to catch up.
        //
        // Started first, and handed the child only once running, so that
        // every later failure leaves the child (killed by `guard`) to be
        // reaped here.
        let (child_tx, child_rx) = mpsc::channel::<Child>();
        let waiter = thread::Builder::new()
            .name("pty-waiter".into())
            .spawn(move || {
                let Ok(mut child) = child_rx.recv() else {
                    return;
                };
                let _ = child.wait();
                let mut reads = reader_progress.reads.load(Ordering::Relaxed);
                while let Err(RecvTimeoutError::Timeout) =
                    reader_done_rx.recv_timeout(EXIT_DRAIN_TIMEOUT)
                {
                    let previous =
                        mem::replace(&mut reads, reader_progress.reads.load(Ordering::Relaxed));
                    if reader_progress.waiting.load(Ordering::Relaxed) && reads == previous {
                        break;
                    }
                }
                let _ = block_on(events_tx.send(PtyEvent::Exited));
            });
        if let Err(err) = waiter {
            // No thread will reap the child, so reap it here. It has just
            // started, so it ends promptly on hangup.
            let _ = killer.kill();
            let _ = child.wait();
            return Err(SpawnError::at(SpawnStep::WaiterThread)(err));
        }
        let _ = child_tx.send(child);

        let mut reader = master.reader().map_err(SpawnError::at(SpawnStep::Reader))?;
        let mut writer = master.writer().map_err(SpawnError::at(SpawnStep::Writer))?;
        thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let mut buf = vec![0u8; READ_SIZE];
                loop {
                    progress.waiting.store(true, Ordering::Relaxed);
                    let read = reader.read(&mut buf);
                    progress.waiting.store(false, Ordering::Relaxed);
                    progress.reads.fetch_add(1, Ordering::Relaxed);
                    let n = match read {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    // Waits while the queue is full; fails once the consumer is gone.
                    if block_on(output_tx.send(PtyEvent::Output(buf[..n].to_vec()))).is_err() {
                        // Before Windows 11 24H2, closing the pseudoconsole
                        // waits until its output is drained, so keep reading
                        // until it closes. A Unix reader holds the pty open,
                        // so it lets go at once instead.
                        if cfg!(windows) {
                            while matches!(reader.read(&mut buf), Ok(n) if n > 0) {}
                        }
                        return;
                    }
                }
                let _ = reader_done_tx.send(());
                let _ = block_on(output_tx.send(PtyEvent::Exited));
            })
            .map_err(SpawnError::at(SpawnStep::ReaderThread))?;

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        let pending_input = Arc::new(AtomicUsize::new(0));
        let written = pending_input.clone();
        thread::Builder::new()
            .name("pty-writer".into())
            .spawn(move || {
                for bytes in input_rx {
                    if writer
                        .write_all(&bytes)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                    written.fetch_sub(bytes.len(), Ordering::Relaxed);
                }
            })
            .map_err(SpawnError::at(SpawnStep::WriterThread))?;

        guard.0 = None;
        Ok((
            Self {
                master,
                input: input_tx,
                pending_input,
                killer,
                shell,
            },
            events_rx,
        ))
    }

    /// Quoting rules of the shell running here.
    pub fn shell(&self) -> ShellKind {
        self.shell
    }

    /// Queue `bytes` for the program without blocking. Input for a program
    /// whose input has closed is discarded.
    ///
    /// # Errors
    ///
    /// Drops `bytes` if the program left too much input unread.
    pub fn write(&self, bytes: Vec<u8>) -> Result<(), InputDropped> {
        if bytes.is_empty() {
            return Ok(());
        }
        let len = bytes.len();
        let pending = self.pending_input.fetch_add(len, Ordering::Relaxed);
        if pending + len > MAX_PENDING_INPUT {
            self.pending_input.fetch_sub(len, Ordering::Relaxed);
            return Err(InputDropped { bytes: len });
        }
        if self.input.send(bytes).is_err() {
            self.pending_input.fetch_sub(len, Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn resize(&self, size: PtySize) {
        let _ = self.master.resize(size);
    }

    /// Where relative paths printed by the foreground program point.
    pub fn foreground_cwd(&self) -> Option<PathBuf> {
        self.master.foreground_cwd()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

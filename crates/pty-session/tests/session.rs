#![cfg(unix)]

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use futures::StreamExt;
use futures::executor::block_on;
use pty_session::{Command, Pty, PtyEvent, PtySize, ShellKind};

const SIZE: PtySize = PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 640,
    pixel_height: 384,
};

#[test]
fn input_reaches_the_program_and_exit_follows_its_output() {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg("read line; echo got:$line");
    let (pty, mut events) = Pty::spawn(&cmd, SIZE).expect("spawn /bin/sh");
    assert_eq!(pty.shell(), ShellKind::Posix);
    pty.write(b"abc\r".to_vec()).expect("input queued");

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        while let Some(event) = block_on(events.next()) {
            if tx.send(event).is_err() {
                break;
            }
        }
    });
    let mut output = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(PtyEvent::Output(bytes)) => output.extend(bytes),
            Ok(PtyEvent::Exited) => break,
            Err(err) => panic!(
                "no exit ({err}); output: {:?}",
                String::from_utf8_lossy(&output)
            ),
        }
    }
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("got:abc"), "output: {output:?}");
}

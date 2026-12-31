//! The program itself, over the network, with a device that runs in a thread.

use hand_pim::record::{Kind, Note};
use hand_pim::store::{self, Class};
use hand_sync::{
    Changes, Consent, Done, Error, Host, Item, Job, Key, Memory, Names, Offer, PUBLIC, Pairing, Partner, Question,
    Reason, SEALED, encapsulate, serve,
};
use hand_testkit::Scratch;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;

#[allow(dead_code, reason = "shared with hand-pim")]
#[path = "../../hand-pim/src/testing.rs"]
mod flash;
#[allow(dead_code, reason = "shared with hand-sync")]
#[path = "../../hand-sync/src/testing.rs"]
mod testing;

use testing::*;

struct Net(TcpStream);

impl embedded_io_async::ErrorType for Net {
    type Error = embedded_io_async::ErrorKind;
}

impl embedded_io_async::Read for Net {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, Self::Error> {
        self.0.read(to).map_err(|_| embedded_io_async::ErrorKind::Other)
    }
}

impl embedded_io_async::Write for Net {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, Self::Error> {
        self.0.write(bytes).map_err(|_| embedded_io_async::ErrorKind::Other)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn program(state: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_handsync"));
    c.arg("--state").arg(state).args(args);
    // The test does not wait for the disk of this PC.
    c.env("HANDSYNC_TEST_FLUSH_MS", "0");
    c
}

/// What it shows on a terminal while it works. The rest is thrown away.
fn seen(state: &Path, args: &[&str]) -> String {
    let (mut ours, theirs) = serial2::SerialPort::pair().unwrap();
    let mut c = program(state, args);
    let mut c = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(OwnedFd::from(theirs)).spawn().unwrap();
    assert!(c.wait().unwrap().success());
    ours.set_read_timeout(std::time::Duration::from_millis(300)).unwrap();
    let (mut all, mut b) = (Vec::new(), [0; 256]);
    while let Ok(n @ 1..) = ours.read(&mut b) {
        all.extend(&b[..n]);
    }
    String::from_utf8(all).unwrap()
}

/// Runs the program; returns its exit code and what it printed.
fn handsync(state: &Path, args: &[&str], input: &str) -> (i32, String) {
    let mut c = program(state, args);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut c = c.spawn().unwrap();
    // It may end without reading.
    _ = c.stdin.take().unwrap().write_all(input.as_bytes());
    let o = c.wait_with_output().unwrap();
    let text = [o.stdout, o.stderr].concat();
    (o.status.code().unwrap(), String::from_utf8(text).unwrap())
}

#[test]
fn from_pairing_to_unpairing() {
    let (code_of, code) = mpsc::channel();
    let (tell, ends) = mpsc::channel();
    let net = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = net.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut arena = small();
        let mut d = Device::start(formatted(32), arena.memory(), flash::TestEnv::new());
        let note = |t: &str| Note { text: t, uid: "" }.encode(&mut [0; 200]).unwrap().to_vec();
        run(d.store.add(Class::new(Kind::NOTE), &note("From the device\nx"), &mut d.env)).unwrap();
        code_of.send(d.show_code()).unwrap();
        for s in net.incoming() {
            let end = embassy_futures::block_on(serve(Net(s.unwrap()), &mut d, &mut Box::new(Memory::NEW)));
            if end == Err(Error::Ended(hand_sync::Reason::WrongCode)) {
                let next = d.pairing.as_ref().and_then(Pairing::code).unwrap().to_owned();
                code_of.send(next).unwrap();
            }
            if tell.send(end).is_err() {
                return;
            }
        }
    });
    let dir = Scratch::new("cli");
    let (state, folder) = (dir.join("state"), dir.join("folder"));
    let path = folder.to_str().unwrap();
    let go = |args: &[&str], input: &str| handsync(&state, args, input);

    assert_eq!(go(&["nonsense"], "").0, 1);
    assert_eq!(go(&["--nonsense"], "").0, 2);
    assert!(go(&[], "").1.contains("No device yet"));
    let code: String = {
        let real = code.recv().unwrap();
        let wrong = if real == "000000" { "000001" } else { "000000" };
        let (exit, text) = go(&["pair", &port, path], wrong);
        assert!(exit == 1 && text.contains("Wrong code. Close the page"), "{text}");
        code.recv().unwrap()
    };
    // As people type it.
    let typed = format!("{} {}\n", &code[..3], &code[3..]);
    let (exit, text) = go(&["pair", &port, path], &typed);
    assert_eq!(exit, 0, "{text}");
    // Nobody else on this computer can read the key.
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&state.join("pairing")), mode(&state)), (0o600, 0o700));

    std::fs::create_dir(folder.join("Notes")).unwrap();
    std::fs::write(folder.join("Notes/here.md"), "From the folder\ny").unwrap();
    let (exit, text) = go(&["--dry-run"], "");
    assert!(exit == 0 && text.contains("Nothing was changed. This would happen"), "{text}");
    let (exit, text) = go(&[], "");
    assert!(exit == 0 && text.contains("note From the device") && text.contains("note From the folder"), "{text}");
    assert_eq!(std::fs::read_to_string(folder.join("Notes/From the device.md")).unwrap(), "From the device\nx");
    assert_eq!(mode(&folder.join("Notes/From the device.md")), 0o600);
    assert!(!text.contains('\r') && !text.contains("0 of"), "nobody looks at a line that changes: {text}");
    assert!(go(&["sync"], "").1.contains("No changes."));

    let (_, list) = go(&["backups"], "");
    let backup = Path::new(list.trim()).file_name().unwrap().to_str().unwrap();
    assert!(go(&["restore", backup], "").1.contains("No changes."));
    let out = dir.join("out");
    assert_eq!(go(&["export", backup, out.to_str().unwrap()], ""), (0, "1 entries written.\n".into()));
    assert!(out.join("Notes/From the device.md").exists());

    // On a terminal it says what it does, in one line that is gone at the end.
    std::fs::write(folder.join("Notes/more.md"), "More").unwrap();
    let text = seen(&state, &[]);
    for what in ["Reading the folder: 0", "Backup from before: 0 of 3", "Sending to the device: 0 of 1"] {
        assert!(text.contains(what), "{what}: {text:?}");
    }
    assert!(!text.contains('\n') && text.ends_with("\r\x1b[K"), "{text:?}");
    std::fs::remove_file(folder.join("Notes/more.md")).unwrap();
    assert_eq!(go(&["sync"], "").0, 0);

    assert_eq!(go(&["backups", "--remove-private"], ""), (0, "0 backups with private entries deleted.\n".into()));
    assert_eq!(go(&["sync", "--remove-private"], "").0, 1);

    let key = std::fs::read(state.join("pairing")).unwrap();
    // A pairing that an earlier version has written: nothing is asked of the
    // device, and the owner hears what to do.
    let old = [&b"handsync pairing 1\n"[..], &key[19..key.len() - 32]].concat();
    std::fs::write(state.join("pairing"), [&old[..], &Sha256::digest(&old)].concat()).unwrap();
    let (exit, text) = go(&[], "");
    assert!(exit == 1 && text.contains("Pair once more: open Settings, Computers, Pair"), "{text}");
    assert!(text.contains(&format!("run: handsync pair {path}\n")), "{text}");
    assert_eq!(go(&["unpair"], ""), (0, "Unpaired. The folder and the backups stay.\n".into()));
    std::fs::write(state.join("pairing"), &key).unwrap();
    let (exit, text) = go(&["unpair"], "");
    assert!(exit == 0 && text.starts_with("The device has forgotten this computer."), "{text}");
    assert!(go(&[], "").1.contains("No device yet"));
    // Whoever says "unknown" need not be the device.
    std::fs::write(state.join("pairing"), key).unwrap();
    let (exit, text) = go(&["unpair"], "");
    assert!(exit == 3 && text.contains("no proof") && text.contains("Settings, Computers"), "{text}");
    assert!(go(&[], "").1.contains("No device yet"));
    let ends: Vec<Result<Done, Error>> = ends.try_iter().collect();
    assert!(
        matches!(
            ends[..],
            [
                Err(_),
                Ok(Done::Paired(_)),
                Ok(Done::Looked),
                Ok(Done::Synced { .. }),
                ..,
                Ok(Done::Unpaired(_)),
                Err(Error::Ended(hand_sync::Reason::Unknown))
            ]
        ),
        "{ends:?}"
    );
}

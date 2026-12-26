//! `tools/bench.py put` against the firmware's part of it, over a serial port
//! that a console shares.

mod usb;

use embassy_time::{Duration, Timer};
use hand_fs::host::{SparseDisk, blank};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_system::put::{Cards, Failed, Memory, Put};
use hand_testkit::Scratch;
use std::path::Path;
use std::process::Command;

struct Slot<'a, 'c>(&'a mut Volume<'c, SparseDisk>);

impl Cards for Slot<'_, '_> {
    type Device = SparseDisk;
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, SparseDisk>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        f(self.0).await
    }
}

/// As fw/src/put.rs does it, and `read PATH` for the test.
async fn device(port: &'static hand_system::port::Port, console: usb::Console) {
    let mut cache = [CacheSlot::EMPTY; 8];
    let disk = blank(FsKind::ExFat, 8, 32 << 11);
    let mut card = Volume::mount(disk, &mut cache, MountOptions::default()).await.unwrap();
    let mut m = Box::new(Memory::new());
    loop {
        let Some(command) = console.take() else {
            Timer::after_millis(5).await;
            continue;
        };
        let (what, rest) = command.split_once(' ').unwrap_or((&command, ""));
        match what {
            "put" => {
                let (path, size) = rest.rsplit_once(' ').unwrap();
                let mut slot = Slot(&mut card);
                match Put::begin(&mut slot, path, size.parse().unwrap(), &mut m).await {
                    Ok(p) => {
                        console.print("hand_put ready");
                        let mut line = port.other(Duration::from_secs(10)).await.unwrap();
                        _ = p.run(&mut slot, &mut line, &mut m).await;
                    }
                    Err(e) => console.print(&format!("hand_error put {e:?}")),
                }
            }
            "card" => console.print("hand_card done"),
            "read" => {
                let mut f = card.open(rest, OpenMode::Read).await.unwrap();
                let mut b = vec![0; f.size() as usize];
                card.read_exact_or_eof(&mut f, &mut b).await.unwrap();
                console.print(&format!("read {} {:08x}", b.len(), hand_books::zip::crc32(0, &b)));
            }
            w => panic!("{w}"),
        }
    }
}

/// What the tool says, and whether it went well. Not by its `main`, which would
/// wait for somebody who uses the bench now.
fn put(port: &str, file: &Path, to: &str) -> (bool, String) {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools");
    let program = "import sys; sys.dont_write_bytecode = True; sys.path.insert(0, sys.argv[1]); \
                   import bench; bench.put(sys.argv[2], sys.argv[3])";
    let o = Command::new("python3").args(["-c", program]).arg(tools).arg(file).arg(to).env("HAND_PORT", port).output();
    let o = o.unwrap();
    (o.status.success(), String::from_utf8([o.stdout, o.stderr].concat()).unwrap())
}

#[test]
fn the_bench_puts_files_on_the_card() {
    let plug = usb::plug(device);
    let dir = Scratch::new("put");
    let file = dir.join("song.mp3");
    let data: Vec<u8> = (0..300_001_u32).map(|i| (i.wrapping_mul(0x9e37_79b1) >> 23) as u8).collect();
    std::fs::write(&file, &data).unwrap();
    let (ok, said) = put(&plug.name, &file, "/Music/An old song.mp3");
    assert!(ok && said.contains("300001 bytes in"), "{said}");
    // It replaces nothing.
    let (ok, said) = put(&plug.name, &file, "/Music/An old song.mp3");
    assert!(!ok && said.contains("Exists"), "{said}");
    std::fs::write(&file, "").unwrap();
    let (ok, said) = put(&plug.name, &file, "/empty");
    assert!(ok, "{said}");

    let mut typed = plug.typed;
    typed.set_read_timeout(std::time::Duration::from_secs(20)).unwrap();
    typed.discard_input_buffer().unwrap();
    typed.write_all(b"read /Music/An old song.mp3\n").unwrap();
    let want = format!("read {} {:08x}\r\n", data.len(), hand_books::zip::crc32(0, &data));
    let mut got = vec![0; want.len()];
    typed.read_exact(&mut got).unwrap();
    assert_eq!(String::from_utf8_lossy(&got), want);
}

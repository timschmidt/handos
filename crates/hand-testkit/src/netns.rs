//! Tests that need a network of their own, without any right on the PC: Linux gives each user namespaces in which they
//! may do everything, and which end with the test. The PC's own network is not even seen in there.

use crate::tools::tool;
use std::process::Command;

const INSIDE: &str = "HAND_TESTKIT_NETNS";

/// Runs the test with this name again, in a network namespace of its own with nothing but `lo` in it. False there, so
/// that the test goes on; true outside, where the test is over.
///
/// # Panics
/// If it fails in there, or if this PC gives no namespaces to its users.
#[must_use]
pub fn is_outside(test: &str) -> bool {
    if std::env::var_os(INSIDE).is_some() {
        run(Command::new("ip").args(["link", "set", "lo", "up"]));
        return false;
    }
    let here = std::fs::read_link("/proc/self/ns/net").expect("this needs Linux");
    let done = tool("unshare")
        // Who we are stays: some servers behave otherwise for root.
        .args(["--user", "--map-current-user", "--keep-caps", "--net", "--"])
        .arg(std::env::current_exe().expect("a test"))
        .args([test, "--exact", "--nocapture", "--include-ignored", "--test-threads=1"])
        .env(INSIDE, "1")
        .env("OUTER_NET", here)
        .status()
        .expect("start unshare");
    assert!(done.success(), "in its namespace, `{test}` failed: {done}");
    true
}

/// # Panics
/// If the command fails.
pub fn run(c: &mut Command) -> String {
    let o = c.output().expect("start a program");
    assert!(o.status.success(), "{c:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// `kernel_wg.py`, the kernel's own WireGuard, for the inside.
pub fn kernel_wg(args: &[&str]) -> String {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/kernel_wg.py");
    run(tool("python3").args(["-B", script]).args(args))
}

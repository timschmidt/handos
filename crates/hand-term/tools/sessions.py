#!/usr/bin/env python3
"""Records real programs for the tests of hand-term and asks tmux what the
screen should look like.

    python3 sessions.py record DIR     run the programs, write DIR/*.rec and *.txt
    python3 sessions.py screen COLS ROWS < bytes    what tmux makes of these bytes

Needs bwrap, tmux, vim, htop, less, nano, and `cargo build --example replay`.
The programs run in a container without the network, as user `pi` on a host
`attic`, so that a recording holds nothing of the PC it was made on. While they
run they talk to hand-term itself, which answers their questions.
"""
import fcntl, os, pathlib, pty, select, shutil, struct, subprocess, sys, tempfile, termios, time, unicodedata

ROOT = pathlib.Path(__file__).resolve().parents[3]
REPLAY = ROOT / "target/debug/examples/replay"
UP, DOWN, RIGHT, LEFT, ESC = "\x1bOA", "\x1bOB", "\x1bOC", "\x1bOD", "\x1b"

CODE = '''//! Counts words.
use std::collections::HashMap;

/// Every word with its number, most frequent first.
pub fn count(text: &str) -> Vec<(String, usize)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for word in text.split_whitespace() {
        // "Größe" and "größe" are one word.
        *seen.entry(word.to_lowercase()).or_default() += 1;
    }
    let mut all: Vec<_> = seen.into_iter().collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    all
}

fn main() {
    let text = std::fs::read_to_string("notes.txt").unwrap();
    for (word, n) in count(&text).iter().take(10) {
        println!("{n:>5} {word}");
    }
}
'''
NOTES = "".join(f"{i:3} The ferry left at {i % 12 + 6}:{i * 7 % 60:02}, wind {i * 5 % 9} from the west, naïve café Ærø 日本 e\u0301.\n" for i in range(1, 121))
PROFILE = "PS1='\\[\\e[1;32m\\]\\u@\\h\\[\\e[m\\]:\\[\\e[1;34m\\]\\w\\[\\e[m\\]\\$ '\nalias ls='ls --color=always'\n"

BUSY = "for i in 1 2 3 4 5 6 7 8 9; do sleep 9$i & done; yes > /dev/null & nice sh -c 'while :; do sleep 0.1; done' & "

# name, columns, rows, command, keys. Each entry of the keys is one step.
SESSIONS = [
    ("shell", 40, 21, "bash --rcfile /home/pi/.profile", [
        "ls -l\r", "echo one two three four five six seven eight nine ten eleven\r", "grep --color=always -n west notes.txt | head -5\r",
        "echo this line is typed and then edited" + "\x02" * 12 + "XX" + "\x01" + "\x1bf" * 2 + "\x0b" + "\r", "printf 'a\\tb\\tc\\n%.0s' 1 2 3\r", "clear\r", "head -30 main.rs\r"]),
    ("vim", 80, 30, "vim -u /home/pi/vimrc main.rs", [
        "", "/word\r", "nnn", "o// a new line: ä € 日本" + ESC, "dd", "ggVjj", ESC + ":split notes.txt\r", "\x06", "\x05\x05\x05", "\x15", ":q\r", "Gkk>>", ":%s/word/Wort/g\r", "uu", ":help motion\r", ":qa!\r"]),
    ("vim", 40, 21, "vim -u /home/pi/vimrc main.rs", ["", "10j", "A more" + ESC, "yyp", "dw", "\x06", "\x02", ":set nowrap\r", "$", "0", "ggdG", "u", ":qa!\r"]),
    ("htop", 80, 30, BUSY + "htop -d 5", ["", DOWN, DOWN, "\x1bOP", " ", "\x1b[15~", "\x1bOQ", ESC, "q"]),
    ("htop", 48, 33, BUSY + "htop -d 5", ["", DOWN, RIGHT * 4, "q"]),
    ("tmux", 80, 30, "tmux -f /dev/null new -n main 'bash --rcfile /home/pi/.profile'", [
        "ls\r", "\x02%", "ls -l\r", '\x02"', "head -40 notes.txt\r", "\x02o", "\x02z", "\x02z", "\x02[" + "\x15", "q", "\x02c", "exit\r", "\x02:kill-server\r"]),
    ("tmux", 40, 21, "tmux -f /dev/null new -n main 'bash --rcfile /home/pi/.profile'", ['\x02"', "cat main.rs\r", "\x02o", "ls\r", "\x02:kill-server\r"]),
    ("less", 40, 21, "less notes.txt", ["", " ", "j", "k", "b", "/wind 5\r", "n", "G", "g", "-S\r", "\x1b)", "q"]),
    ("man", 80, 30, "sh -c 'printf \".TH X 1\\n.SH NAME\\nx \\\\- one \\\\fBbold\\\\fP and \\\\fIunder\\\\fP\\n.SH TEXT\\n%s\\n\" \"$(head -c 3000 notes.txt)\" > x.1; man ./x.1'", ["", " ", "q"]),
    ("nano", 40, 21, "nano notes.txt", ["", "\x16", "\x0b\x0b", "\x15", "text ä", "\x17west\r", "\x07", "\x18", "\x18n"]),
    ("nano", 80, 30, "nano -l main.rs", ["", DOWN * 5, "\x01\x0b", "\x18n"]),
]


def files(home):
    for name, text in {"main.rs": CODE, "notes.txt": NOTES, ".profile": PROFILE, "vimrc": "syntax on\nset nu hls is ruler showcmd laststatus=2 nocp enc=utf-8\nfiletype plugin on\n"}.items():
        (home / name).write_text(text)
    (home / "logs").mkdir()
    etc = home.parent / "etc"
    etc.mkdir()
    (etc / "passwd").write_text("pi:x:1000:1000::/home/pi:/bin/bash\n")
    (etc / "group").write_text("pi:x:1000:\n")
    (etc / "man_db.conf").write_text("MANDATORY_MANPATH /usr/share/man\n")
    if pathlib.Path("/etc/alternatives").exists():
        shutil.copytree("/etc/alternatives", etc / "alternatives", symlinks=True)
    return etc


def container(home, etc, command):
    box = "bwrap --die-with-parent --unshare-all --hostname attic --uid 1000 --gid 1000 --clearenv --ro-bind /usr /usr --symlink usr/lib64 /lib64 --symlink usr/lib /lib --symlink usr/bin /bin --proc /proc --dev /dev --tmpfs /tmp".split()
    box += ["--ro-bind", str(etc), "/etc", "--bind", str(home), "/home/pi", "--chdir", "/home/pi"]
    for k, v in {"HOME": "/home/pi", "USER": "pi", "PATH": "/usr/bin", "TERM": "xterm-256color", "LANG": "C.UTF-8", "SHELL": "/bin/bash"}.items():
        box += ["--setenv", k, v]
    return box + ["sh", "-c", command]


def run(cols, rows, command, steps):
    """The bytes the program wrote, and the offsets after each step."""
    with tempfile.TemporaryDirectory() as d:
        home = pathlib.Path(d) / "home"
        home.mkdir()
        argv = container(home, files(home), command)
        pid, tty = pty.fork()
        if pid == 0:
            time.sleep(0.2)
            os.execvp(argv[0], argv)
        fcntl.ioctl(tty, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        term = subprocess.Popen([REPLAY, str(cols), str(rows), "--serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        out, marks, open_ = bytearray(), [], True

        def settle(quiet, most):
            nonlocal open_
            end = time.time() + most
            while open_ and time.time() < end:
                ready = select.select([tty, term.stdout], [], [], quiet)[0]
                if not ready:
                    return
                if tty in ready:
                    try:
                        data = os.read(tty, 65536)
                    except OSError:
                        data = b""
                    open_ = bool(data)
                    out.extend(data)
                    term.stdin.write(data)
                    term.stdin.flush()
                if term.stdout in ready:
                    os.write(tty, os.read(term.stdout.fileno(), 4096))

        settle(1.0, 3)
        for keys in steps:
            if open_ and keys:
                os.write(tty, keys.encode())
            settle(0.35, 1.5)
            if not marks or marks[-1] != len(out):
                marks.append(len(out))
        term.stdin.close()
        term.wait()
        os.close(tty)
        os.waitpid(pid, 0)
        return bytes(out), marks


def screen(data, cols, rows):
    """(lines, column, row) as tmux shows these bytes."""
    with tempfile.TemporaryDirectory() as d:
        path = pathlib.Path(d) / "bytes"
        path.write_bytes(data)
        t = ["tmux", "-u", "-S", f"{d}/s", "-f", "/dev/null"]
        env = {"PATH": os.environ["PATH"], "TERM": "xterm-256color", "LANG": "C.UTF-8", "HOME": d}
        call = lambda *a: subprocess.run([*t, *a], check=True, capture_output=True, env=env).stdout
        shell = f"stty raw -echo; cat {path}; tmux -S {d}/s wait-for -S done; exec sleep 60"
        call("start-server", ";", "set", "-g", "status", "off", ";", "set", "-g", "history-limit", "5000", ";",
             "new-session", "-d", "-x", str(cols), "-y", str(rows), shell, ";", "wait-for", "done")
        time.sleep(0.03)
        text = call("capture-pane", "-p", "-t", ":0").decode()
        x, y = call("display-message", "-p", "#{cursor_x} #{cursor_y}").split()
        call("kill-server")
        return [plain(line) for line in text.split("\n")[:rows]], int(x), int(y)


def plain(line):
    """tmux keeps the tabs it was sent; write them as blanks."""
    out, col = "", 0
    for c in line.rstrip():
        n = 8 - col % 8 if c == "\t" else 0 if unicodedata.combining(c) else 2 if unicodedata.east_asian_width(c) in "WF" else 1
        out += " " * n if c == "\t" else c
        col += n
    return out


def expect(stem, data, marks, cols, rows):
    text = ""
    for m in marks:
        lines, x, y = screen(data[:m], cols, rows)
        text += f"== {m} {x} {y}\n" + "\n".join(lines) + "\n"
    stem.with_suffix(".txt").write_text(text)


def main():
    if sys.argv[1] == "screen":
        lines, x, y = screen(sys.stdin.buffer.read(), int(sys.argv[2]), int(sys.argv[3]))
        print("\n".join(lines), x, y, sep="\n")
        return
    out = pathlib.Path(sys.argv[2])
    for name, cols, rows, command, steps in SESSIONS:
        if len(sys.argv) > 3 and name not in sys.argv[3:]:
            continue
        data, marks = run(cols, rows, command, steps)
        stem = out / f"{name}-{cols}x{rows}"
        stem.with_suffix(".rec").write_bytes(data)
        expect(stem, data, marks, cols, rows)
        print(stem.name, len(data), "bytes,", len(marks), "steps", flush=True)


main()

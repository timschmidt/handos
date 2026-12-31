# hand-sync

Sync of the calendar, contacts, tasks and notes with a computer: the protocol,
the device's side (`serve`) and the computer's (`Client`). How it works, and what
it protects against, is at the head of `src/lib.rs`. The tool for the computer is
`crates/handsync`.

On the USB port the sync shares the line with the console. How the two are told
apart is at the head of `src/port.rs`; the task that has the port is
`hand_system::port`, and `fw/src/port.rs` puts it on the hardware.

## For whoever writes a `Host`

This crate decides who may do what. It cannot see the screen, the lock or the
clock, so the following is up to the `Host`. Check each point, with a test where
one is possible.

**The lock**

- [ ] The session ends at every lock: drop the future of `serve`. A session
      never goes on after the next unlock.
- [ ] Then wipe the stack it ran on. `Memory` is cleared by itself, but keys and
      records pass through the stack too.
- [ ] Questions are never shown over the lock screen.

**Jobs**

- [ ] A job that has begun is finished, also if the session is dropped
      meanwhile. Between reading and writing the store nothing is awaited but the
      flash.
- [ ] The store is never held while waiting, neither for the cable nor for the
      owner. Between two jobs the rest of the system may use it as it likes,
      housekeeping included.
- [ ] Errors of the flash are passed on, not swallowed: return from `run` only
      with the job done, or leave it undone, which ends the session.
- [ ] After a break the owner is told if something was changed. `Host::changed`
      says how much, also if the future is dropped afterwards; only `Ok` from
      `serve` means that all is done.
- [ ] Afterwards lists and alarms are made anew. An entry that is open for
      editing notices that there is a newer version, and does not write over it.

**Time and chance**

- [ ] `random` is the hardware generator, with its entropy source switched on,
      and nothing else. The same goes for `Env::random` and `Pairing::new`.
- [ ] `uptime` never goes back, and does not stop while the device sleeps. It is
      not the wall clock, which the owner or a radio can set.
- [ ] `patience` begins anew with each call: 60 s. A computer whose disk is slow
      sends a request for no records after a piece of its work
      (`Client::still_here`), which ends one wait and begins the next.
- [ ] `connect` and `agree` have a limit of their own, 2 minutes. After that the
      answer is No.

**Pairing**

- [ ] `pairing` gives the page only while it is open, in front and unlocked.
- [ ] The code on the screen is read anew after each try: it is another one then.
- [ ] After success the page closes. After a wrong code advise the owner to
      close it and open it again (closing it at once is better still).

**The first question, `connect`**

- [ ] It shows the name from the pairing together with the day of the pairing
      (`Partner::paired`), here and in the list of computers. Letters of another
      script can make two names look the same.
- [ ] Putting a backup back is shown as a warning, not like a sync.
- [ ] Whether private records may go is asked each time, and "without" is the
      default. The last answer is not remembered.

**The second question, `agree`**

- [ ] For each kind it shows new, changed, made public and deleted, each by
      itself. "Changed" can mean emptied.
- [ ] "Made public" (`Count::open`) has a line of its own that cannot be
      overlooked.
- [ ] So has `keeps_old == false`: old versions are not kept this time. If a sync
      does not fit, the trash is what to empty.

**Both questions**

- [ ] The default is No.
- [ ] Keys and touches of the first moment are ignored: the owner may be typing
      something else when the question comes up.
- [ ] If the future is dropped, the question leaves the screen.

**All around**

- [ ] One session at a time, with one `Memory`, in PSRAM.
- [ ] Nothing of it is logged: no contents, names, codes, keys, nor how many
      private records there are.
- [ ] The device listens only while the owner wants it to. A build for the bench
      listens always, and asks. A release has its USB port off the bus except
      while the page Computers or Pair is open.
- [ ] Nothing here resets USB. On the computer nothing may set DTR or RTS either:
      the chip restarts when RTS is on while DTR is off.
- [ ] The stack and the watchdog are tested on the device with a record of 32 KB
      and a full store.

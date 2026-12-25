//! Compiles and runs Rune programs from standard input, and tells what
//! happened to each. A program starts after a line `=== build` or
//! `=== FUNCTION`, the function to call. The answer to each is a line `=== ok`
//! or `=== failed` with what it printed, or why it failed.
use rune::modules::capture_io::{self, CaptureIo};
use rune::runtime::{Globals, Vm, budget};
use rune::sync::Arc;
use rune::termcolor::NoColor;
use rune::{Context, Diagnostics, Source, Sources};
use std::io::Read;
use std::sync::mpsc;
use std::time::Duration;

fn go(call: &str, code: &str) -> Result<String, String> {
    let text = |e: &dyn std::fmt::Display| e.to_string();
    let io = CaptureIo::new();
    let mut context = Context::with_config(false).map_err(|e| text(&e))?;
    context.install(capture_io::module(&io).map_err(|e| text(&e))?).map_err(|e| text(&e))?;
    let runtime = Arc::try_new(context.runtime().map_err(|e| text(&e))?).map_err(|e| text(&e))?;
    let mut sources = Sources::new();
    sources.insert(Source::memory(code).map_err(|e| text(&e))?).map_err(|e| text(&e))?;
    let mut found = Diagnostics::new();
    let unit = rune::prepare(&mut sources).with_context(&context).with_diagnostics(&mut found).build();
    let mut why = NoColor::new(Vec::new());
    let unit = unit.map_err(|e| {
        let _ = found.emit(&mut why, &sources);
        format!("{e}\n{}", String::from_utf8_lossy(why.get_ref()))
    })?;
    if call != "build" {
        let unit = Arc::try_new(unit).map_err(|e| text(&e))?;
        // Without it there are no `static` variables.
        let globals = Globals::new(unit.clone()).map_err(|e| text(&e))?;
        let mut vm = Vm::new(runtime, unit).with_globals(globals);
        let run = async { vm.async_call([call], ()).await };
        let value = futures_executor::block_on(budget::with(5_000_000, run));
        let printed = io.drain_utf8().map_err(|e| text(&e))?.to_string();
        let mut why = NoColor::new(Vec::new());
        let value = value.map_err(|e| {
            let _ = e.emit(&mut why, &sources);
            format!("{printed}{e}\n{}", String::from_utf8_lossy(why.get_ref()))
        })?;
        // A script that ends with an `Err` has failed too.
        if let Ok(Err(e)) = rune::from_value::<Result<rune::Value, rune::Value>>(value) {
            return Err(format!("{printed}Err({e:?})"));
        }
        return Ok(printed);
    }
    Ok(String::new())
}

fn answer(program: &str) -> String {
    let (call, code) = program.split_once('\n').expect("a program");
    let (call, code) = (call.to_owned(), code.to_owned());
    // The budget does not count what happens inside of one function.
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || tell.send(go(&call, &code)));
    match told.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| Err("It does not come to an end.".into())) {
        Ok(t) => format!("=== ok\n{}\n", t.trim_end()),
        Err(t) => format!("=== failed\n{}\n", t.trim_end().replace("=== ", "")),
    }
}

fn main() {
    let mut all = String::new();
    std::io::stdin().read_to_string(&mut all).expect("the programs");
    let programs: Vec<&str> = all.split("=== ").skip(1).collect();
    let part = programs.len().div_ceil(4).max(1);
    std::thread::scope(|s| {
        let parts = programs.chunks(part).map(|p| s.spawn(|| p.iter().map(|p| answer(p)).collect::<String>()));
        for p in parts.collect::<Vec<_>>() {
            print!("{}", p.join().expect("an answer to each"));
        }
    });
}

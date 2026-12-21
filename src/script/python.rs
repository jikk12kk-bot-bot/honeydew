//! The scripts' Python: RustPython's VM ([module docs](super)).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use rustpython_vm::builtins::{PyBaseExceptionRef, PyStr};
use rustpython_vm::scope::Scope;
use rustpython_vm::signal::{self, UserSignalSender};
use rustpython_vm::{Interpreter, PyResult, Settings, VirtualMachine};

use super::{EPILOGUE, Failure, Input, Output, PRELUDE, TIME_LIMIT, header, notes_source, parse};

/// The script thread's stack: RustPython's frames are deep, and only what is touched is committed.
const STACK: usize = 64 << 20;

/// How long a stopped script may take to notice before the panel gives up on it (it is left to finish).
const GRACE: Duration = Duration::from_secs(1);

/// The message of a script stopped by `Stop`.
pub const STOPPED: &str = "Stopped.";

/// Runs `code` over `input` on this thread to the end: no time limit.
pub fn run(code: &str, input: &Input) -> Result<Output, Failure> {
    run_with(code, input, None)
}

fn settings() -> Settings {
    let mut s = Settings::default();
    // Not the app's Ctrl+C, nor the environment's PYTHON* variables, site-packages or any file.
    s.install_signal_handlers = false;
    s.import_site = false;
    s.allow_external_library = false;
    s.ignore_environment = true;
    s.isolated = true;
    s.path_list = Vec::new();
    s
}

/// A Python exception as its traceback text.
fn describe(vm: &VirtualMachine, exc: &PyBaseExceptionRef) -> String {
    let mut s = String::new();
    let _ = vm.write_exception(&mut s, exc);
    s.trim_end().to_owned()
}

/// The string global `name`, or `None`.
fn global(vm: &VirtualMachine, scope: &Scope, name: &str) -> Option<String> {
    let obj = scope.globals.get_item(name, vm).ok()?;
    let s = obj.downcast::<PyStr>().ok()?;
    Some(s.as_str().to_owned())
}

/// What the script printed so far.
fn log(vm: &VirtualMachine, scope: &Scope) -> String {
    let joined = vm.run_code_string(
        scope.clone(),
        "_hd_log_out = ''.join(str(x) for x in _hd_log)\n",
        "<honeydew>".to_owned(),
    );
    match joined {
        Ok(_) => global(vm, scope, "_hd_log_out").unwrap_or_default(),
        Err(_) => String::new(),
    }
}

/// Runs `code` over `input`; `stop` is the channel [`Job`] stops it by, and the flag its stops look at, cleared once
/// the script's own code is over (so that our epilogue, and the log of a stopped script, still run).
fn run_with(
    code: &str,
    input: &Input,
    stop: Option<(signal::UserSignalReceiver, Arc<AtomicBool>)>,
) -> Result<Output, Failure> {
    let (rx, live) = stop.unzip();
    let interpreter = Interpreter::with_init(settings(), |vm| {
        if let Some(rx) = rx {
            vm.set_user_signal_channel(rx);
        }
    });
    interpreter.enter(|vm| {
        let scope = vm.new_scope_with_builtins();
        let exec = |source: &str, path: &str| -> PyResult<()> {
            vm.run_code_string(scope.clone(), source, path.to_owned())
                .map(drop)
        };
        let fail = |exc: PyBaseExceptionRef| Failure {
            message: describe(vm, &exc),
            log: log(vm, &scope),
        };
        exec(&header(input), "<honeydew>").map_err(fail)?;
        exec(PRELUDE, "<honeydew>").map_err(fail)?;
        exec(&notes_source(&input.notes), "<honeydew>").map_err(fail)?;
        let ran = exec(code, "<script>");
        if let Some(live) = &live {
            live.store(false, Ordering::Release);
        }
        ran.map_err(fail)?;
        exec(EPILOGUE, "<honeydew>").map_err(fail)?;
        let log = global(vm, &scope, "_hd_log_out").unwrap_or_default();
        let err = global(vm, &scope, "_hd_err").unwrap_or_default();
        if !err.is_empty() {
            return Err(Failure { message: err, log });
        }
        let out = global(vm, &scope, "_hd_out").unwrap_or_default();
        match parse(&out) {
            Ok(notes) => Ok(Output { notes, log }),
            Err(message) => Err(Failure { message, log }),
        }
    })
}

/// The signal that stops a script while `live`: a `KeyboardInterrupt`, which an `except Exception` does not catch.
fn interrupt(live: &Arc<AtomicBool>) -> signal::UserSignal {
    let live = Arc::clone(live);
    Box::new(move |vm: &VirtualMachine| {
        if !live.load(Ordering::Acquire) {
            return Ok(());
        }
        Err(vm.new_exception_msg(
            vm.ctx.exceptions.keyboard_interrupt.to_owned(),
            "the script was stopped".to_owned(),
        ))
    })
}

/// A script running on its own thread.
pub struct Job {
    result: mpsc::Receiver<Result<Output, Failure>>,
    stop: UserSignalSender,
    /// The script's own code still runs: a stop stops it.
    live: Arc<AtomicBool>,
    started: Instant,
    /// Why and since when it is being stopped.
    stopping: Option<(String, Instant)>,
}

impl Job {
    /// Starts `code` over `input`.
    pub fn spawn(code: String, input: Input) -> Self {
        let (stop, stop_rx) = signal::user_signal_channel();
        let (tx, result) = mpsc::channel();
        let live = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&live);
        // A thread that does not start drops `tx`: the first poll says so.
        let _ = thread::Builder::new()
            .name("script".into())
            .stack_size(STACK)
            .spawn(move || {
                let _ = tx.send(run_with(&code, &input, Some((stop_rx, flag))));
            });
        Self {
            result,
            stop,
            live,
            started: Instant::now(),
            stopping: None,
        }
    }

    /// Stops the script (`Stop`).
    pub fn stop(&mut self) {
        self.stop_for(STOPPED.to_owned());
    }

    fn stop_for(&mut self, why: String) {
        self.stopping.get_or_insert((why, Instant::now()));
        let _ = self.stop.send(interrupt(&self.live));
    }

    /// Its result once it has one; stops it past [`TIME_LIMIT`].
    pub fn poll(&mut self) -> Option<Result<Output, Failure>> {
        match self.result.try_recv() {
            Ok(Err(failure)) if self.stopping.is_some() => {
                let why = self.stopping.as_ref().map(|(why, _)| why.clone());
                Some(Err(Failure {
                    message: why.unwrap_or_default(),
                    log: failure.log,
                }))
            }
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => {
                Some(Err(Failure::new("The script stopped unexpectedly.")))
            }
            Err(TryRecvError::Empty) => {
                if self.stopping.is_none() && self.started.elapsed() > TIME_LIMIT {
                    let secs = TIME_LIMIT.as_secs();
                    self.stop_for(format!(
                        "Stopped: the script ran longer than {secs} seconds."
                    ));
                }
                let (why, since) = self.stopping.clone()?;
                if since.elapsed() > GRACE {
                    return Some(Err(Failure::new(format!(
                        "{why} (It is busy inside one long Python call, which is left to finish.)"
                    ))));
                }
                // Again: a bare `except:` may have caught the last one.
                let _ = self.stop.send(interrupt(&self.live));
                None
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.stop.send(interrupt(&self.live));
    }
}

#[cfg(test)]
mod tests {
    use super::super::Note;
    use super::*;

    fn input(keys: &[u8]) -> Input {
        Input {
            notes: (keys.iter().enumerate())
                .map(|(i, &key)| Note {
                    key,
                    start: i as f64,
                    length: 0.5,
                    velocity: 0.8,
                    pan: 0.0,
                    slide: false,
                })
                .collect(),
            bpm: 120.0,
            beats_per_bar: 4,
            steps_per_beat: 4,
            clip_length: 4.0,
            selection: true,
            seed: 1,
        }
    }

    #[test]
    fn a_script_changes_the_notes_in_place() {
        let out = run("for n in notes:\n    n.key += 12\n", &input(&[60, 64])).unwrap();
        let keys: Vec<u8> = out.notes.iter().map(|n| n.key).collect();
        assert_eq!(keys, [72, 76]);
        assert_eq!(out.notes[1].start, 1.0);
        assert_eq!(out.notes[1].length, 0.5);
    }

    #[test]
    fn a_script_may_give_new_notes_and_tuples_and_prints_into_its_log() {
        let code = "print('had', len(notes), bpm)\nnotes = [Note(key_of('A3'), 0, 2), (62, 1.5)]\n";
        let out = run(code, &input(&[60])).unwrap();
        assert_eq!(out.log, "had 1 120.0\n");
        assert_eq!(out.notes.len(), 2);
        assert_eq!((out.notes[0].key, out.notes[0].length), (57, 2.0));
        assert_eq!(
            (out.notes[1].key, out.notes[1].start, out.notes[1].length),
            (62, 1.5, 1.0)
        );
    }

    #[test]
    fn math_random_and_the_helpers_work() {
        let code = "import math, random\n\
            random.seed(3)\n\
            a = [random.randint(1, 6) for _ in range(50)]\n\
            random.seed(3)\n\
            b = [random.randint(1, 6) for _ in range(50)]\n\
            print(a == b, min(a) >= 1, max(a) <= 6, len(set(a)) > 2)\n\
            print(round(math.sin(math.pi / 2), 9), round(math.cos(0), 9), math.sqrt(16))\n\
            print(round(math.log(math.e), 9), round(math.log2(8), 9), round(math.atan2(1, 1) * 4, 9))\n\
            print(note_name(60), snap_to_scale(61), scale_keys('C', 'major', 60, 64))\n\
            print(math.floor(-1.5), math.ceil(1.2), round(random.gauss(), 3) == round(random.gauss(), 3))\n";
        let out = run(code, &input(&[])).unwrap();
        assert_eq!(
            out.log,
            "True True True True\n1.0 1.0 4.0\n1.0 3.0 3.141592654\nC4 60 [60, 62, 64]\n-2 2 False\n"
        );
    }

    #[test]
    fn an_error_says_where_with_what_was_printed() {
        let err = run("print('before')\nx = 1 +\n", &input(&[60])).unwrap_err();
        assert!(err.message.contains("SyntaxError"), "{}", err.message);
        let err = run("print('before')\nnope()\n", &input(&[60])).unwrap_err();
        assert!(err.message.contains("NameError"), "{}", err.message);
        assert!(err.message.contains("line 2"), "{}", err.message);
        assert_eq!(err.log, "before\n");
        let err = run("notes = [Note(200, 0)]\n", &input(&[60])).unwrap_err();
        assert!(err.message.contains("outside 0-127"), "{}", err.message);
        let err = run("notes = 5\n", &input(&[60])).unwrap_err();
        assert!(err.message.contains("must be a list"), "{}", err.message);
    }

    #[test]
    fn a_job_runs_and_stop_ends_an_endless_script() {
        let wait = |job: &mut Job| {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(result) = job.poll() {
                    return result;
                }
                assert!(Instant::now() < until, "the job did not end");
                thread::sleep(Duration::from_millis(10));
            }
        };
        let mut job = Job::spawn("notes = notes[:1]\n".into(), input(&[60, 61]));
        assert_eq!(wait(&mut job).unwrap().notes.len(), 1);
        let mut job = Job::spawn("print('go')\nwhile True:\n    try:\n        pass\n    except Exception:\n        pass\n".into(), input(&[]));
        thread::sleep(Duration::from_millis(200));
        job.stop();
        let err = wait(&mut job).unwrap_err();
        assert_eq!(err.message, STOPPED);
        assert_eq!(err.log, "go\n");
    }
}

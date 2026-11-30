//! Acting on processes: signals, nice and I/O priority.

use super::process::IoClass;

/// What a signal does to a program that hasn't installed a handler for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    Quit,
    Core,
    Pause,
    Resume,
    Nothing,
}

impl Effect {
    pub fn word(self) -> &'static str {
        match self {
            Effect::Quit => "quits",
            Effect::Core => "core dump",
            Effect::Pause => "pauses",
            Effect::Resume => "resumes",
            Effect::Nothing => "no effect",
        }
    }
}

pub struct Sig {
    pub num: i32,
    pub name: &'static str,
    pub what: &'static str,
    pub effect: Effect,
}

const fn sig(num: i32, name: &'static str, what: &'static str, effect: Effect) -> Sig {
    Sig { num, name, what, effect }
}

/// Picker row that sends TERM and follows up with KILL if the process is still there.
pub const ESCALATE: i32 = -1;
pub const ESCALATE_SECS: u64 = 5;

/// The signals people actually send come first, then the rest; each group by number.
pub const SIGNALS: &[Sig] = &[
    sig(libc::SIGHUP, "HUP", "Hang up; daemons reload config", Effect::Quit),
    sig(libc::SIGINT, "INT", "Interrupt, like Ctrl-C", Effect::Quit),
    sig(libc::SIGQUIT, "QUIT", "Quit with a core dump", Effect::Core),
    sig(libc::SIGKILL, "KILL", "Force quit; no cleanup", Effect::Quit),
    sig(libc::SIGUSR1, "USR1", "User signal 1 (program-defined)", Effect::Quit),
    sig(libc::SIGUSR2, "USR2", "User signal 2 (program-defined)", Effect::Quit),
    sig(libc::SIGTERM, "TERM", "Ask it to quit cleanly", Effect::Quit),
    sig(ESCALATE, "TERM → KILL", "Quit cleanly, force after 5 s", Effect::Quit),
    sig(libc::SIGCONT, "CONT", "Resume if paused", Effect::Resume),
    sig(libc::SIGSTOP, "STOP", "Pause (can't be refused)", Effect::Pause),
    sig(libc::SIGILL, "ILL", "Illegal instruction", Effect::Core),
    sig(libc::SIGTRAP, "TRAP", "Debugger breakpoint", Effect::Core),
    sig(libc::SIGABRT, "ABRT", "Abort, like abort()", Effect::Core),
    sig(libc::SIGBUS, "BUS", "Bus error (bad memory access)", Effect::Core),
    sig(libc::SIGFPE, "FPE", "Arithmetic error (divide by 0)", Effect::Core),
    sig(libc::SIGSEGV, "SEGV", "Segfault (invalid memory)", Effect::Core),
    sig(libc::SIGPIPE, "PIPE", "Wrote to a pipe nobody reads", Effect::Quit),
    sig(libc::SIGALRM, "ALRM", "Timer expired", Effect::Quit),
    sig(libc::SIGSTKFLT, "STKFLT", "Coprocessor stack fault", Effect::Quit),
    sig(libc::SIGCHLD, "CHLD", "A child stopped or exited", Effect::Nothing),
    sig(libc::SIGTSTP, "TSTP", "Pause politely, like Ctrl-Z", Effect::Pause),
    sig(libc::SIGTTIN, "TTIN", "Background terminal read", Effect::Pause),
    sig(libc::SIGTTOU, "TTOU", "Background terminal write", Effect::Pause),
    sig(libc::SIGURG, "URG", "Urgent socket data", Effect::Nothing),
    sig(libc::SIGXCPU, "XCPU", "CPU time limit exceeded", Effect::Core),
    sig(libc::SIGXFSZ, "XFSZ", "File size limit exceeded", Effect::Core),
    sig(libc::SIGVTALRM, "VTALRM", "Virtual timer expired", Effect::Quit),
    sig(libc::SIGPROF, "PROF", "Profiling timer expired", Effect::Quit),
    sig(libc::SIGWINCH, "WINCH", "Terminal resized; TUIs redraw", Effect::Nothing),
    sig(libc::SIGIO, "IO", "I/O ready on a watched file", Effect::Quit),
    sig(libc::SIGPWR, "PWR", "Power failure", Effect::Quit),
    sig(libc::SIGSYS, "SYS", "Bad system call", Effect::Core),
];
pub const COMMON: usize = 10;

pub fn signal(num: i32) -> Option<&'static Sig> {
    SIGNALS.iter().find(|s| s.num == num)
}

pub fn signal_name(num: i32) -> &'static str {
    signal(num).map(|s| s.name).unwrap_or("?")
}

/// How one process will react to a signal, from its SigCgt/SigIgn masks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reaction {
    Handles,
    Ignores,
    Blocks,
    Default,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Masks {
    caught: u64,
    ignored: u64,
    blocked: u64,
}

impl Masks {
    pub fn read(pid: i32) -> Option<Masks> {
        Some(Masks::parse(&std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?))
    }

    pub fn parse(status: &str) -> Masks {
        let mut m = Masks::default();
        for l in status.lines() {
            let Some((k, v)) = l.split_once(':') else { continue };
            let v = u64::from_str_radix(v.trim(), 16).unwrap_or(0);
            match k {
                "SigCgt" => m.caught = v,
                "SigIgn" => m.ignored = v,
                "SigBlk" => m.blocked = v,
                _ => {}
            }
        }
        m
    }

    pub fn reaction(&self, num: i32) -> Reaction {
        let num = if num == ESCALATE { libc::SIGTERM } else { num };
        if num == libc::SIGKILL || num == libc::SIGSTOP || num <= 0 {
            return Reaction::Default;
        }
        let bit = 1u64 << (num - 1);
        if self.ignored & bit != 0 {
            Reaction::Ignores
        } else if self.caught & bit != 0 {
            Reaction::Handles
        } else if self.blocked & bit != 0 {
            Reaction::Blocks
        } else {
            Reaction::Default
        }
    }
}

fn errno() -> String {
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EPERM) | Some(libc::EACCES) => "permission denied (try running as root)".into(),
        Some(libc::ESRCH) => "process no longer exists".into(),
        _ => e.to_string(),
    }
}

pub fn send_signal(pid: i32, sig: i32) -> Result<(), String> {
    // SAFETY: kill has no memory-safety preconditions.
    if unsafe { libc::kill(pid, sig) } == 0 { Ok(()) } else { Err(errno()) }
}

pub fn set_nice(pid: i32, nice: i32) -> Result<(), String> {
    // SAFETY: setpriority has no memory-safety preconditions.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, nice.clamp(-20, 19)) } == 0 { Ok(()) } else { Err(errno()) }
}

pub fn set_ioprio(pid: i32, class: IoClass, level: u8) -> Result<(), String> {
    let c = match class {
        IoClass::Auto => 0,
        IoClass::Realtime => 1,
        IoClass::BestEffort => 2,
        IoClass::Idle => 3,
    };
    let v = (c << 13) | (level.min(7) as i64);
    // SAFETY: ioprio_set(IOPRIO_WHO_PROCESS, pid, value) takes plain integers.
    if unsafe { libc::syscall(libc::SYS_ioprio_set, 1, pid, v) } == 0 { Ok(()) } else { Err(errno()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        let m = Masks::parse("Name:\tx\nSigBlk:\t0000000000000000\nSigIgn:\t0000000000001000\nSigCgt:\t0000000000004003\n");
        assert_eq!(m.reaction(libc::SIGHUP), Reaction::Handles);
        assert_eq!(m.reaction(libc::SIGINT), Reaction::Handles);
        assert_eq!(m.reaction(libc::SIGPIPE), Reaction::Ignores);
        assert_eq!(m.reaction(libc::SIGTERM), Reaction::Handles);
        assert_eq!(m.reaction(ESCALATE), Reaction::Handles);
        assert_eq!(m.reaction(libc::SIGKILL), Reaction::Default);
        assert_eq!(m.reaction(libc::SIGUSR1), Reaction::Default);
    }

    #[test]
    fn every_standard_signal_listed_once() {
        for n in 1..=31 {
            assert_eq!(SIGNALS.iter().filter(|s| s.num == n).count(), 1, "signal {n}");
        }
        assert_eq!(SIGNALS[COMMON - 1].name, "STOP");
    }
}

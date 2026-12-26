//! The shared types: a process, a folder, an owner answer, a git answer and a verdict. The four ports (readings,
//! owners, judge, walk) fill these in; none of them changes a shape without changing every part.

/// One process, as read from the kernel. No program is started to read it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Process {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    /// Start time in milliseconds since the epoch; with the pid it names one process for good.
    pub started_ms: i64,
    /// Physical footprint in KB (`ri_phys_footprint`), not RSS.
    pub footprint_kb: u64,
    /// CPU time so far, user plus system, in milliseconds.
    pub cpu_ms: u64,
    /// Stopped by a signal (job control), as `ps` shows `T`.
    pub stopped: bool,
    /// The program's path; the arguments are not read.
    pub command: String,
}

/// One folder the walk saw: its path and its own modification time. The cache keeps a hash of both, never the path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folder {
    pub path: String,
    pub mtime_ms: i64,
    pub size_bytes: u64,
}

/// One entry of the process list as the judge reads it: enough to name a path in a command line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcRef {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    pub command: String,
    /// Start time in milliseconds since the epoch; 0 when it could not be read.
    pub started_ms: i64,
}

/// What the owner readers answer about one item. `Unknown` means no reader could say; it keeps the item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OwnerAnswer {
    /// A live session or agent owns it; `who` is a plain name, never a path.
    Mine { who: String },
    /// Its session or parent process is over: the owner readers proved it (`yes` in Node).
    Over { who: String },
    /// No reader claims it.
    NotMine,
    #[default]
    Unknown,
}

/// What git says about a folder. `Unknown` means git could not be asked; it keeps the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitAnswer {
    Clean,
    /// Uncommitted work.
    Dirty,
    /// Commits no remote holds.
    Unpushed,
    NotARepo,
    #[default]
    Unknown,
}

/// The judge's answer for one item, as in the Node engine: `{ keep: why }` or `{ remove: why }`. This preview
/// never acts on a `Remove`; it only logs what it would say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Keep(String),
    Remove(String),
    /// A process with a live owner while the Mac is hot: paused, never ended (the Node `pause`). Preview: never acted on.
    Pause(String),
}

impl Verdict {
    /// The answer of a part that has no body yet: keep.
    pub fn keep(why: &str) -> Verdict {
        Verdict::Keep(why.to_string())
    }

    pub fn is_keep(&self) -> bool {
        matches!(self, Verdict::Keep(_))
    }
}

/// What kind of item the judge is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Process,
    Folder,
}

/// One item for the judge, with what the other parts found out about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Process(Process, OwnerAnswer),
    Folder(Folder, OwnerAnswer, GitAnswer),
}

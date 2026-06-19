use std::path::PathBuf;

pub enum WalkJob {
  Dir(PathBuf)
}

pub enum SizeReport {
  File { path: PathBuf, size: u64 }
}

// A unit of hashing work, tagged with the tier to run. Random carries the start_index the coordinator drew once for
// the whole collision group, so every file in that group hashes the identical [start_index, start_index + 1 MiB] window.
pub enum HashJob {
  Head { path: PathBuf },
  Random { path: PathBuf, start_index: u64 },
  Full { path: PathBuf },
}

pub enum Result {
  HashedHead { path: PathBuf, hash: [u8; 32] },
  HashedRandom { path: PathBuf, hash: [u8; 32] },
  HashedFull { path: PathBuf, hash: [u8; 32] },

  DupeConfirmed { size: u64, paths: Vec<PathBuf> }
}

pub enum Progress {
  DirProcessed,
  FileFound,
  FileSized, // a found file passed the min-size gate and was handed to the coordinator for hashing
  HashCandidate { size: u64, path: PathBuf },
  HashPending(usize), // current count of hash jobs handed out but not yet answered
  Done, // emitted once by the coordinator after the walk finishes and all hashing has drained
}

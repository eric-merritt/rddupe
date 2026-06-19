/* Imports: std::fs::File, std::io::{Read, Seek, SeekFrom}, std::path::PathBuf, crossbeam_channel::Sender, crate::{protocol::{HashJob, Result}, worker::Worker} */
use crossbeam_channel::Sender;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use crate::protocol::{HashJob, Result};
use crate::worker::Worker;
use blake3::Hasher;


const HEAD_BYTES: usize = 8 * 1024;        // 8 KiB cheap-tier sample
const RANDOM_CHUNK: u64 = 1024 * 1024;     // 1 MiB mid-file sample


#[derive(Clone)]
pub struct HashWorker {
  hash_map_tx: Sender<Result>,
}

impl HashWorker {
  pub fn new(hash_map_tx: Sender<Result>) -> Self {
    HashWorker { hash_map_tx }
  }
}

impl Worker for HashWorker {
  type Job = HashJob;

  // Hash the file at the tier named by the job and send the matching Result back; the coordinator decides on escalation.
  fn process(&self, job: HashJob) {
    let result = match job {
      HashJob::Head { path } => hash_head(&path).map(|hash| Result::HashedHead { path, hash }),
      HashJob::Random { path, start_index } => hash_random(&path, start_index).map(|hash| Result::HashedRandom { path, hash }),
      HashJob::Full { path } => hash_full(&path).map(|hash| Result::HashedFull { path, hash }),
    };

    if let Some(result) = result {
      self.hash_map_tx.send(result).ok();
    }
  }
}

// Read the first 8 KiB and hash them — the cheap tier that filters same-size-but-different files before a full read.
fn hash_head(path: &PathBuf) -> Option<[u8; 32]> {
  let mut file = File::open(path).ok()?;
  let mut buffer = [0u8; HEAD_BYTES];
  let bytes_read = file.read(&mut buffer).ok()?;

  let mut hasher = Hasher::new();
  hasher.update(&buffer[..bytes_read]);
  Some(*hasher.finalize().as_bytes())
}

// Hash the 1 MiB window the coordinator chose for this collision group: [start_index, start_index + 1 MiB].
// The index is shared across the group, so byte-identical files hash the exact same bytes and match here.
fn hash_random(path: &PathBuf, start_index: u64) -> Option<[u8; 32]> {
  let mut file = File::open(path).ok()?;
  file.seek(SeekFrom::Start(start_index)).ok()?;

  let mut buffer = Vec::new();
  file.take(RANDOM_CHUNK).read_to_end(&mut buffer).ok()?;

  let mut hasher = Hasher::new();
  hasher.update(&buffer);
  Some(*hasher.finalize().as_bytes())
}

// Stream the whole file through the hasher — only called when head and random samples both collide.
fn hash_full(path: &PathBuf) -> Option<[u8; 32]> {
  let mut file = File::open(path).ok()?;
  let mut hasher = Hasher::new();
  let mut buffer = [0u8; HEAD_BYTES];

  loop {
    let bytes_read = file.read(&mut buffer).ok()?;
    if bytes_read == 0 {
      break;
    }
    hasher.update(&buffer[..bytes_read]);
  }

  Some(*hasher.finalize().as_bytes())
}

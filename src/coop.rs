/* Imports: std::collections::HashMap, std::path::PathBuf, std::thread, std::thread::JoinHandle, crossbeam_channel::{Sender, Receiver, Select}, crate::protocol::{SizeReport, HashJob, Progress, Result} */
use crate::protocol::{SizeReport, HashJob, Progress, Result};
use std::collections::HashMap;
use std::path::PathBuf;
use std::thread;
use std::thread::JoinHandle;
use crossbeam_channel::{Sender, Receiver, Select};
use rand::Rng;

// Random samples stay >= 1 MiB from each edge so a full 1 MiB window always fits in-bounds.
const EDGE_MARGIN: u64 = 1024 * 1024;

// Coordinator state: single-owner thread, so no lock needed.
//   size_map:      size -> paths seen so far (drives "two same-size files => hash their heads").
//   sizes:         path -> size, kept for the file's whole journey so any tier can recover its size.
//   *_groups:      (size, digest) -> paths sharing it at that tier; a group of >=2 escalates to the next tier.
//   pending:       hash jobs handed out but not yet answered; lets us close the queue once the walk is done.
// hash_tx is an Option so we can drop the hash queue once the walk is done and nothing is left in flight.
pub struct Coordinator {
  files_seen: usize,
  pending: usize,
  hash_tx: Option<Sender<HashJob>>,
  progress_tx: Sender<Progress>,
  dupe_tx: Sender<Result>,
  size_map: HashMap<u64, Vec<PathBuf>>,
  sizes: HashMap<PathBuf, u64>,
  head_groups: HashMap<(u64, [u8; 32]), Vec<PathBuf>>,
  random_groups: HashMap<(u64, [u8; 32]), Vec<PathBuf>>,
  full_groups: HashMap<(u64, [u8; 32]), Vec<PathBuf>>,
  random_index: HashMap<(u64, [u8; 32]), u64>,
}

// Spawn the coordinator thread: fold sizeReport + hashResult until both close, escalating collisions through the
// head -> random -> full tiers and emitting DupeConfirmed once full digests match. Returns its handle.
pub fn spawn(
  size_report: Receiver<SizeReport>,
  hash_queue: Sender<HashJob>,
  progress_tx: Sender<Progress>,
  hash_results: Receiver<Result>,
  dupe_tx: Sender<Result>,
) -> JoinHandle<()> {

  let mut coordinator = Coordinator {
    files_seen: 0,
    pending: 0,
    hash_tx: Some(hash_queue),
    progress_tx,
    dupe_tx,
    size_map: HashMap::new(),
    sizes: HashMap::new(),
    head_groups: HashMap::new(),
    random_groups: HashMap::new(),
    full_groups: HashMap::new(),
    random_index: HashMap::new(),
  };

  thread::spawn(move || {
    run(&mut coordinator, size_report, hash_results);
  })
}

// Single-owner event loop: select over both upstreams, draining each until it disconnects. Once the walk is done
// and nothing is in flight, drop the hash queue so the pool drains and closes hashResults, ending the loop.
fn run(coordinator: &mut Coordinator, size_report: Receiver<SizeReport>, hash_results: Receiver<Result>) {
  let mut selector = Select::new();
  let size_idx = selector.recv(&size_report);
  let hash_idx = selector.recv(&hash_results);
  let mut size_open = true;
  let mut hash_open = true;

  while size_open || hash_open {
    let op = selector.select();
    match op.index() {
      idx if idx == size_idx => match op.recv(&size_report) {
        Ok(SizeReport::File { path, size }) => on_file_report(coordinator, size, path),
        Err(_) => { selector.remove(size_idx); size_open = false; }
      },
      idx if idx == hash_idx => match op.recv(&hash_results) {
        Ok(result) => on_hash_result(coordinator, result),
        Err(_) => { selector.remove(hash_idx); hash_open = false; }
      },
      _ => unreachable!(),
    }

    coordinator.progress_tx.send(Progress::HashPending(coordinator.pending)).ok(); // live "still hashing" count

    if !size_open && coordinator.pending == 0 {
      coordinator.hash_tx = None; // close the hash queue so the pool can finish and exit
    }
  }

  coordinator.progress_tx.send(Progress::Done).ok(); // walk closed and every hash drained: truly complete
}

// Record one (size, path). On the 2nd file of a size, hash both heads; thereafter hash each new one's head.
fn on_file_report(coordinator: &mut Coordinator, size: u64, path: PathBuf) {
  coordinator.files_seen += 1;
  let paths = coordinator.size_map.entry(size).or_default();
  paths.push(path);

  let to_hash: Vec<PathBuf> = match paths.len() {
    1 => Vec::new(),
    2 => paths.clone(),
    _ => vec![paths.last().unwrap().clone()],
  };

  for stored in to_hash {
    enqueue_head(coordinator, stored, size);
  }
}

// Route one finished hash to its tier's grader (and account for the job leaving the queue).
fn on_hash_result(coordinator: &mut Coordinator, result: Result) {
  coordinator.pending = coordinator.pending.saturating_sub(1);
  match result {
    Result::HashedHead { path, hash } => grade(coordinator, Tier::Head, path, hash),
    Result::HashedRandom { path, hash } => grade(coordinator, Tier::Random, path, hash),
    Result::HashedFull { path, hash } => grade(coordinator, Tier::Full, path, hash),
    _ => {}
  }
}

enum Tier {
  Head,
  Random,
  Full,
}

// Fold a digest into its tier's (size, digest) group; matches escalate to the next tier, full matches confirm.
fn grade(coordinator: &mut Coordinator, tier: Tier, path: PathBuf, hash: [u8; 32]) {
  let size = match coordinator.sizes.get(&path) {
    Some(size) => *size,
    None => return,
  };

  match tier {
    Tier::Head => {
      let matched = collide(&mut coordinator.head_groups, size, hash, path);
      if !matched.is_empty() {
        // One RNG draw per head-collision group, stored and reused so every member samples the same window.
        let start_index = *coordinator.random_index.entry((size, hash)).or_insert_with(|| pick_start_index(size));
        for next in matched {
          enqueue_random(coordinator, next, start_index);
        }
      }
    }
    Tier::Random => {
      let matched = collide(&mut coordinator.random_groups, size, hash, path);
      for next in matched {
        enqueue_full(coordinator, next);
      }
    }
    Tier::Full => {
      let matched = collide(&mut coordinator.full_groups, size, hash, path);
      if !matched.is_empty() {
        let group = coordinator.full_groups.get(&(size, hash)).unwrap().clone();
        coordinator.dupe_tx.send(Result::DupeConfirmed { size, paths: group }).ok();
      }
    }
  }
}

// Push a path into its (size, digest) group and report who now needs to advance: nobody on the 1st arrival,
// both on the 2nd (the pioneer skipped the next tier until now), just the newcomer once the group is established.
fn collide(group_map: &mut HashMap<(u64, [u8; 32]), Vec<PathBuf>>, size: u64, hash: [u8; 32], path: PathBuf) -> Vec<PathBuf> {
  let group = group_map.entry((size, hash)).or_default();
  group.push(path);

  match group.len() {
    1 => Vec::new(),
    2 => group.clone(),
    _ => vec![group.last().unwrap().clone()],
  }
}

// Enqueue the cheap head tier; this is also where a path first registers its size and shows up as a UI candidate.
fn enqueue_head(coordinator: &mut Coordinator, path: PathBuf, size: u64) {
  coordinator.sizes.insert(path.clone(), size);
  coordinator.pending += 1;
  coordinator.progress_tx.send(Progress::HashCandidate { size, path: path.clone() }).ok();
  if let Some(hash_tx) = &coordinator.hash_tx {
    hash_tx.send(HashJob::Head { path }).ok();
  }
}

// Enqueue the mid tier with the group's shared start index; the worker hashes [start_index, start_index + 1 MiB].
fn enqueue_random(coordinator: &mut Coordinator, path: PathBuf, start_index: u64) {
  coordinator.pending += 1;
  if let Some(hash_tx) = &coordinator.hash_tx {
    hash_tx.send(HashJob::Random { path, start_index }).ok();
  }
}

// Draw a single random byte index in [EDGE_MARGIN, size - EDGE_MARGIN); files too small for a full window sample from 0.
fn pick_start_index(size: u64) -> u64 {
  let min = EDGE_MARGIN;
  let max = size.saturating_sub(EDGE_MARGIN);
  if max <= min {
    return 0;
  }
  rand::rng().random_range(min..max)
}

// Enqueue the full-content tier; a match here is a real duplicate.
fn enqueue_full(coordinator: &mut Coordinator, path: PathBuf) {
  coordinator.pending += 1;
  if let Some(hash_tx) = &coordinator.hash_tx {
    hash_tx.send(HashJob::Full { path }).ok();
  }
}

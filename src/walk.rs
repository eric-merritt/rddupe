/* Imports: std::fs, std::path::PathBuf, std::sync::Arc, std::sync::atomic::{AtomicUsize, Ordering}, crossbeam_channel::Sender, crate::worker::Worker */
use crossbeam_channel::Sender;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use crate::protocol::{WalkJob, Progress, SizeReport};
use crate::worker::Worker;
use std::fs;
use std::sync::Arc;


    // Skip policy: the single home for "is this worth walking / tracking at all?".
    // no_hidden drops dotted dirs; min_file_size drops tiny files; exclude holds names to skip.
    #[derive(Clone)]
    pub struct WalkFilter {
      no_hidden: bool,
      min_file_size: u64,
      exclude: Vec<String>,
    }

    impl WalkFilter {
      pub fn new(no_hidden: bool, min_file_size: u64, exclude: Vec<String>) -> Self {
        WalkFilter { no_hidden, min_file_size, exclude }
      }

      // True when a subdir should not be queued at all (so no job is pushed and no count is incremented).
      fn should_skip_dir( &self, path: &Path ) -> bool {
        let name = match path.file_name().and_then(|name| name.to_str()) {
          Some(name) => name,
          None => return false,
        };
        if self.no_hidden && name.starts_with('.') { return true; }
        self.exclude.iter().any(|e| e == name)
      }

      // True when a file is too small to bother tracking as a dup candidate.
      fn excludes_file( &self, size: u64 ) -> bool {
        size < self.min_file_size
      }
    }

// Holds the handles a walk thread needs: self-feed walkQueue Sender, sizeReport Sender, progress Sender,
// shared walkPending counter, and the dir-skip policy.
#[derive(Clone)]
pub struct WalkWorker {

  walk_queue_tx: Sender<WalkJob>,
  size_report_tx: Sender<SizeReport>,
  progress_tx: Sender<Progress>,
  walk_pending: Arc<AtomicUsize>,
  filter: WalkFilter,

}

impl WalkWorker {
  // Bundle the handles a walk thread needs into one shareable worker.
  pub fn new(
    walk_queue_tx: Sender<WalkJob>,
    size_report_tx: Sender<SizeReport>,
    progress_tx: Sender<Progress>,
    walk_pending: Arc<AtomicUsize>,
    filter: WalkFilter,
  ) -> Self {
    WalkWorker { walk_queue_tx, size_report_tx, progress_tx, walk_pending, filter }
  }
}

struct PendingGuard(Arc<AtomicUsize>);

impl Drop for PendingGuard {
  fn drop(&mut self){
    self.0.fetch_sub(1, Ordering::SeqCst);
  }
}

enum Entry {
  Dir(PathBuf),
  File{ path: PathBuf, size: u64 }
}

impl Worker for WalkWorker {
  type Job = WalkJob;

  // List one directory: push subdirs back onto walkQueue (incrementing walkPending), emit (size, path) + FileFound per file,
  // then DirProcessed; the guard decrements walkPending on the way out so a 0 count means the whole walk is done.
  fn process(&self, job: WalkJob) {
    let _guard = PendingGuard(Arc::clone(&self.walk_pending));
    let WalkJob::Dir(dir) = job;

    let entries = match fs::read_dir(&dir) {
      Ok(entries) => entries,
      Err(_) => return,
    };

    for entry in entries {
      let child = match entry {
        Ok(child) => child.path(),
        Err(_) => continue,
      };
      match classify(child) {
        Some(Entry::Dir(sub)) => {
          if self.filter.should_skip_dir(&sub) {
            continue;
          }
          self.walk_pending.fetch_add(1, Ordering::SeqCst);
          self.walk_queue_tx.send(WalkJob::Dir(sub)).ok();
        },
        Some(Entry::File { path, size }) => {
          self.progress_tx.send(Progress::FileFound).ok();
          if !self.filter.excludes_file(size) {
            self.progress_tx.send(Progress::FileSized).ok();
            self.size_report_tx.send(SizeReport::File { path, size }).ok();
          }
        },
        None => {}
      }
    }

    self.progress_tx.send(Progress::DirProcessed).ok();
  }
}


// Read a dir entry and classify it as subdir vs file; isolates the fs error handling from the loop above.
fn classify( path: PathBuf ) -> Option<Entry> {
  let meta = fs::symlink_metadata(&path).ok()?;
  if meta.file_type().is_dir() {
    Some(Entry::Dir(path))
  } else if meta.file_type().is_file() {
    let size = meta.len();
    Some(Entry::File { path, size })
  } else {
    None
  }
}

/* Imports: std::thread, std::thread::JoinHandle, crossbeam_channel::Receiver */
use std::thread;
use std::thread::{JoinHandle};
use crossbeam_channel::Receiver;
use std::sync::Arc;

// Contract a pool worker must satisfy. Knows nothing about files; just consumes one Job at a time.
pub trait Worker {
  type Job;

  // Process exactly one job (walk a dir, hash a file). Side effects go out via channels held inside the impl.
  fn process( &self, job: Self::Job );
}

// Generic pool runner: spawn `count` threads, each looping recv -> process until the queue closes. Returns the handles.
pub fn spawn_pool<W>(
  count: usize,
  jobs: Receiver<W::Job>,
  worker_impl: W
) -> Vec<JoinHandle<()>>
where
  W: Worker + Send + Sync + 'static,
  W::Job: Send + 'static,
  {
    let mut handles = Vec::with_capacity(count);

    let worker = Arc::new(worker_impl);

    for _ in 0..count {
      let rx = jobs.clone();
      let w = Arc::clone(&worker);

      let handle = thread::spawn(move || {
        while let Ok(job) = rx.recv() {
          w.process(job);
        }
      });

      handles.push(handle);

    }

    handles

  }

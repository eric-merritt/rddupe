/* Imports: std::path::PathBuf, std::collections::HashMap, crossbeam_channel::Sender (Command out) */
use std::path::PathBuf;
use std::collections::HashMap;
use crossbeam_channel::Sender;
use clap::{Parser, Subcommand};
use std::sync::atomic::{AtomicUsize, Ordering};
use rayon::{par_iter, };
use num_cpusd;

// App state: scan roots, live progress counters, dup groups (digest -> paths) for display, current view/selection, running flag.
pub struct App {
  roots: Vec<PathBuf>,
  dupes: Result<T>,
  hashDB: HashMap<Hashed>,

 }

// The input alphabet the loop feeds into update(): key events, ticks, and results streamed back from the pipeline.
pub enum Message { /* Key, Tick, Found, Hashed, ScanComplete, ... */ }

// Things App asks the outside world to do; the loop dispatches these (e.g. spawn a scan).
pub enum Command { /* StartScan(Vec<PathBuf>), Quit, ... */ }

impl App {
  // Construct initial state from CLI roots; nothing running yet.
  pub fn new( roots: Vec<PathBuf> ) -> Self { todo!() }

  // THE single mutation point: match on message, mutate self, optionally return a Command for the loop to dispatch.
  pub fn update( &mut self, message: Message ) -> Option<Command> { todo!() }

  // Fold one Message::Hashed into the digest -> paths map; this is how dup groups accumulate for display.
  fn recordHash( &mut self, digest: u64, path: PathBuf ) { todo!() }

  // Translate a key press into a Message/Command (quit, start, navigate, mark for deletion).
  fn onKey( &mut self, key: KeyEvent ) -> Option<Command> { todo!() }

  // True once the loop should tear down (user quit).
  pub fn isFinished( &self ) -> bool { todo!() }
}

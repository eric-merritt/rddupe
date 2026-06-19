/* Imports: std::path::PathBuf, std::sync::Arc, std::sync::atomic::AtomicUsize, std::thread::JoinHandle, crossbeam_channel::{Sender, Receiver, bounded}, crate::{app::Message, coop, walk, hash, worker} */

// Handles shared by every stage; cloned into each worker. All channels + the walk in-flight counter, no raw state.
#[derive(Clone)]
pub struct Pipeline { /* walkQueue, sizeReport, hashQueue, resultTx, walkPending */ }

// Owns the spawned threads so run() can join them on shutdown.
pub struct Handles { /* Vec<JoinHandle<()>> for walkers, hashers, coordinator */ }

// Build all channels + walkPending, seed walkQueue with roots, spawn coop + both pools, return Handles.
pub fn spawn( roots: Vec<PathBuf>, resultTx: Sender<Message> ) -> Handles { todo!() }

// Construct the bounded channels and the Arc<AtomicUsize>; pre-seed walkPending with roots.len().
fn buildChannels( rootCount: usize ) -> Pipeline { todo!() }

// Join all worker threads; used when the scan is cancelled or the app exits.
pub fn shutdown( handles: Handles ) { todo!() }

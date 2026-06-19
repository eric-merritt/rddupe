mod protocol;
mod worker;
mod walk;
mod coop;
mod hash;
mod ui;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use clap::Parser;
use crossbeam_channel::{unbounded, Receiver};
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, MouseButton, MouseEventKind};

use protocol::{WalkJob, Progress};
use walk::{WalkWorker, WalkFilter};
use hash::HashWorker;
use ui::{Panel, FileAction};

// Files smaller than this are never tracked as dup candidates (default size floor).
const MIN_FILE_SIZE: u64 = 1 << 20; // 1 MiB

// Pass "dev_dirs" to --exclude-dir to skip these common build/env directories.
const DEV_DIRS: &[&str] = &[
  ".venv", "venv", "env", "__pycache__", ".conda", "conda", "node_modules",
  ".mypy_cache", ".pytest_cache", ".tox", "target", "dist", "build",
  ".git", ".cargo", ".gradle", ".next", ".cache",
];

// Replace any "dev_dirs" token in the exclude list with the DEV_DIRS expansion.
fn expand_dev_dirs(exclude: Vec<String>) -> Vec<String> {
  exclude.into_iter().flat_map(|name| {
    if name == "dev_dirs" {
      DEV_DIRS.iter().map(|dir| dir.to_string()).collect::<Vec<_>>()
    } else {
      vec![name]
    }
  }).collect()
}

// CLI surface: the root to scan plus the dir-skip policy.
    /// Parallel duplicate-file finder.
    ///
    /// Walks WORK_DIR, groups candidate files by size, then confirms byte-for-byte
    /// duplicates with a three-tier Blake3 hash (an 8 KiB head sample, a shared
    /// random 1 MiB window, then the full file). Confirmed groups open in an
    /// interactive TUI where you can queue duplicate copies for deletion or
    /// hard-linking and reclaim the space.
    #[derive(Parser)]
    #[command(name = "rddupe")]
    struct Args {
      /// Directory to scan (defaults to the current directory).
      #[arg(value_name = "WORK_DIR", default_value = ".")]
      root: PathBuf,

      /// Descend into hidden directories (those whose name starts with ".",
      /// e.g. .git, .cache). Off by default; hidden directories are skipped
      /// unless this is set.
      #[arg(long = "hidden")]
      hidden: bool,

      /// Comma-separated directory names to skip anywhere in the tree
      /// (e.g. "node_modules,target,.venv"). The token "dev_dirs" expands to a
      /// built-in set of common build and environment directories.
      #[arg(short = 'x', long = "exclude-dir", value_delimiter = ',')]
      exclude: Vec<String>,

      /// Track files of every size, dropping the default 1 MiB floor. Tiny files
      /// are rarely worth de-duplicating, so they are skipped unless this is set.
      #[arg(long = "no-min")]
      no_min: bool,
    }

    fn main(){

    let args = Args::parse();
    let size_floor = if args.no_min { 0 } else { MIN_FILE_SIZE }; // --no-min drops the floor so every file is tracked
    let n = num_cpus::get();
    let walk_n = (n / 2).max(2).min(4);
    let hash_n = (n.saturating_sub(4)).max(2);

    let (walk_queue_tx, walk_queue_rx) = unbounded();
    let (size_report_tx, size_report_rx) = unbounded();
    let (hash_queue_tx, hash_queue_rx) = unbounded();
    let (hash_result_tx, hash_result_rx) = unbounded();
    let (dupe_tx, dupe_rx) = unbounded();
    let (progress_tx, progress_rx) = unbounded();

    let walk_pending = Arc::new(AtomicUsize::new(1)); // seeded for the root dir

    let walker = WalkWorker::new(
      walk_queue_tx.clone(),
      size_report_tx,
      progress_tx.clone(),
      Arc::clone(&walk_pending),
        WalkFilter::new(!args.hidden, size_floor, expand_dev_dirs(args.exclude)),
    );

    let _walk_handles = worker::spawn_pool(walk_n, walk_queue_rx, walker);

    let hasher = HashWorker::new(hash_result_tx);
    let _hash_handles = worker::spawn_pool(hash_n, hash_queue_rx, hasher);

    let _coop_handle = coop::spawn(size_report_rx, hash_queue_tx, progress_tx, hash_result_rx, dupe_tx);

    walk_queue_tx.send(WalkJob::Dir(args.root)).ok();
    drop(walk_queue_tx);

    run_ui(progress_rx, dupe_rx, walk_pending, !args.no_min).ok();
  }

// Drain Progress + DupeConfirmed into local state each tick, hand it to ui::render, and quit on q/Esc.
// Tab switches the active panel; in Confirmed, ↑/↓ move the focus over group headers, S/D/L queue an
// action for the focused group's files, and R runs every queued action. Threads die when the process exits.
fn run_ui(
  progress_rx: Receiver<Progress>,
  dupe_rx: Receiver<protocol::Result>,
  walk_pending: Arc<AtomicUsize>,
  floor_active: bool, // true unless --no-min: picks the "1MB+" vs "Sized" Files label
) -> std::io::Result<()> {
  #[allow(unused)]
  ratatui::run(move |mut terminal| {
    let _mouse = MouseCapture::new()?; // enable click events; the guard turns capture back off on any exit
    let mut dirs_walked: u64 = 0;
    let mut files_found: u64 = 0;
    let mut files_sized: u64 = 0;
    let mut candidates: Vec<(u64, PathBuf)> = Vec::new();
    let mut candidate_rows: Vec<String> = Vec::new();
    let mut confirmed: Vec<(u64, Vec<PathBuf>)> = Vec::new();
    let mut actions: HashMap<PathBuf, FileAction> = HashMap::new();
    let mut cand_scroll: usize = 0;
    let mut conf_focus: usize = 0;
    let mut follow_tail = true; // keep the Confirmed focus pinned to the newest group until the user scrolls away
    let mut focus_panel = Panel::Confirmed;
    let mut needs_candidate_sort = false; // re-sort + rebuild candidate rows only when new candidates arrived
    let mut needs_confirmed_sort = false; // re-sort confirmed groups by size only when a group changed
    let mut pending_run = false; // Shift+R arms this; a second Shift+R commits the queued actions
    let mut has_run = false; // flips once a run completes so the footer shows the reclaimed banner
    let mut reclaimed: u64 = 0; // running total of bytes freed across every committed run
    let mut complete = false; // set by the coordinator's Progress::Done once walk + hashing are fully drained
    let mut hash_pending = 0; // live count of hash jobs still in flight, shown so the tail end never looks frozen
    loop {
      while let Ok(progress) = progress_rx.try_recv() {
        match progress {
          Progress::DirProcessed => dirs_walked += 1,
          Progress::FileFound => files_found += 1,
          Progress::FileSized => files_sized += 1,
          Progress::HashCandidate { size, path } => {
            candidates.push((size, path));
            needs_candidate_sort = true;
          }
          Progress::HashPending(count) => hash_pending = count,
          Progress::Done => {
            // Hashing is fully drained: matched files already migrated to Confirmed, so every candidate still
            // here is a definitive non-match. Clear them so the list empties out. (Non-matches can't be drained
            // earlier — a lone file may still match one discovered later in the walk.)
            complete = true;
            candidates.clear();
            candidate_rows.clear();
          }
        }
      }

      while let Ok(result) = dupe_rx.try_recv() {
        if let protocol::Result::DupeConfirmed { size, paths } = result {
          remove_candidates(&mut candidates, &paths); // promoted to confirmed: pop them out of the candidates list
          record_confirmed(&mut confirmed, size, paths);
          needs_candidate_sort = true;
          needs_confirmed_sort = true;
        }
      }

      if needs_candidate_sort {
        ui::sort_candidates(&mut candidates);
        candidate_rows = ui::build_candidate_rows(&candidates);
        needs_candidate_sort = false;
      }

      if needs_confirmed_sort {
        confirmed.sort_by_key(|(size, _)| *size); // smallest groups first, largest at the tail
        needs_confirmed_sort = false;
      }

      let last_group = confirmed.len().saturating_sub(1);
      conf_focus = if follow_tail { last_group } else { conf_focus.min(last_group) };

      let walk_done = walk_pending.load(Ordering::SeqCst) == 0;
      let counts = ui::Counts {
        dirs_walked,
        files_found,
        files_sized,
        confirmed: confirmed.len(),
        possible: candidates.len(),
      };
      terminal.draw(|frame| ui::render(frame, counts, &confirmed, &actions, conf_focus, &candidate_rows, cand_scroll, focus_panel, walk_done, complete, hash_pending, pending_run, has_run, reclaimed, floor_active))?;

      if event::poll(Duration::from_millis(100))? {
        match event::read()? {
          Event::Key(key) => match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break Ok(()),
            KeyCode::Tab => { focus_panel = toggle_panel(focus_panel); pending_run = false; }
            code => match focus_panel {
              Panel::Confirmed => {
                let run_requested = handle_confirmed_key(code, &mut conf_focus, &mut follow_tail, &confirmed, &mut actions);
                arm_or_run(run_requested, &confirmed, &mut actions, &mut pending_run, &mut has_run, &mut reclaimed);
              }
              Panel::Candidates => handle_candidate_key(code, &mut cand_scroll, candidate_rows.len()),
            },
          },
          Event::Mouse(mouse) => {
            if let Some(panel) = clicked_panel(mouse.kind, mouse.column, mouse.row, terminal.size()?) {
              focus_panel = panel;
              pending_run = false;
            }
          }
          _ => {}
        }
      }
    }
  })
}

// Map a left-button click to the panel under it; other mouse events and clicks outside a panel are ignored.
fn clicked_panel(kind: MouseEventKind, column: u16, row: u16, size: ratatui::layout::Size) -> Option<Panel> {
  if kind != MouseEventKind::Down(MouseButton::Left) {
    return None;
  }
  ui::panel_at(ratatui::layout::Rect::new(0, 0, size.width, size.height), column, row)
}

// Enables terminal mouse capture for its lifetime and disables it again on drop, so the terminal is left
// clean however the UI loop exits.
struct MouseCapture;

impl MouseCapture {
  fn new() -> std::io::Result<Self> {
    crossterm::execute!(std::io::stdout(), EnableMouseCapture)?;
    Ok(MouseCapture)
  }
}

impl Drop for MouseCapture {
  fn drop(&mut self) {
    let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
  }
}

// Flip the active panel.
fn toggle_panel(panel: Panel) -> Panel {
  match panel {
    Panel::Confirmed => Panel::Candidates,
    Panel::Candidates => Panel::Confirmed,
  }
}

// Move the Confirmed focus over the group headers (one stop per group). Lowercase s/d/l queue an action
// for the focused group; the shifted S/D/L queue it for every group. Returns true when Shift+R asks to run.
fn handle_confirmed_key(
  code: KeyCode,
  focus: &mut usize,
  follow_tail: &mut bool,
  confirmed: &[(u64, Vec<PathBuf>)],
  actions: &mut HashMap<PathBuf, FileAction>,
) -> bool {
  let last = confirmed.len().saturating_sub(1);
  let focused = confirmed.get(*focus).into_iter();
  match code {
    KeyCode::Up => { *focus = focus.saturating_sub(1); *follow_tail = false; }
    KeyCode::Down => { *focus = (*focus + 1).min(last); *follow_tail = false; }
    KeyCode::PageUp => { *focus = focus.saturating_sub(10); *follow_tail = false; }
    KeyCode::PageDown => { *focus = (*focus + 10).min(last); *follow_tail = false; }
    KeyCode::Home | KeyCode::Char('g') => { *focus = 0; *follow_tail = false; }
    KeyCode::End | KeyCode::Char('G') => { *focus = last; *follow_tail = true; }
    KeyCode::Char('s') => mark_deletes(focused, actions, keeper_deepest, FileAction::DeleteShallow),
    KeyCode::Char('S') => mark_deletes(confirmed.iter(), actions, keeper_deepest, FileAction::DeleteShallow),
    KeyCode::Char('d') => mark_deletes(focused, actions, keeper_shallowest, FileAction::DeleteDeep),
    KeyCode::Char('D') => mark_deletes(confirmed.iter(), actions, keeper_shallowest, FileAction::DeleteDeep),
    KeyCode::Char('l') => mark_hardlinks(focused, actions),
    KeyCode::Char('L') => mark_hardlinks(confirmed.iter(), actions),
    KeyCode::Char('R') => return true,
    _ => {}
  }
  false
}

// Resolve a Shift+R: first press arms the confirm prompt; a second press while armed commits the run and
// folds the freed bytes into the running total. Any non-run key clears the armed state.
fn arm_or_run(
  run_requested: bool,
  confirmed: &[(u64, Vec<PathBuf>)],
  actions: &mut HashMap<PathBuf, FileAction>,
  pending_run: &mut bool,
  has_run: &mut bool,
  reclaimed: &mut u64,
) {
  if !run_requested {
    *pending_run = false;
  } else if actions.is_empty() {
    *pending_run = false;
  } else if *pending_run {
    *reclaimed += run_selected(confirmed, actions);
    *has_run = true;
    *pending_run = false;
  } else {
    *pending_run = true;
  }
}

// Queue a delete on every file in each group except the keeper that choose_keeper picks; the keeper is cleared.
fn mark_deletes<'groups>(
  groups: impl Iterator<Item = &'groups (u64, Vec<PathBuf>)>,
  actions: &mut HashMap<PathBuf, FileAction>,
  choose_keeper: fn(&[PathBuf]) -> Option<&PathBuf>,
  delete_kind: FileAction,
) {
  for (_, paths) in groups {
    let keeper = choose_keeper(paths).cloned();
    for path in paths {
      if Some(path) == keeper.as_ref() {
        actions.remove(path);
      } else {
        actions.insert(path.clone(), delete_kind);
      }
    }
  }
}

// Queue every file in each group to be hard-linked together (Run picks the surviving link source per group).
fn mark_hardlinks<'groups>(
  groups: impl Iterator<Item = &'groups (u64, Vec<PathBuf>)>,
  actions: &mut HashMap<PathBuf, FileAction>,
) {
  for (_, paths) in groups {
    for path in paths {
      actions.insert(path.clone(), FileAction::Hardlink);
    }
  }
}

// Length of a path's final component; the tiebreak when two candidates sit at the same depth — shortest name wins.
fn name_len(path: &Path) -> usize {
  path.file_name().map(|name| name.len()).unwrap_or(0)
}

// The shallowest path (fewest components); the keeper for Delete Deep, which removes the deep copies.
// Ties at equal depth fall to the shortest file name.
fn keeper_shallowest(paths: &[PathBuf]) -> Option<&PathBuf> {
  paths.iter().min_by_key(|path| (path.components().count(), name_len(path)))
}

// The deepest path (most components); the keeper for Delete Shallow, which removes the shallow copies.
// Ties at equal depth fall to the shortest file name.
fn keeper_deepest(paths: &[PathBuf]) -> Option<&PathBuf> {
  paths.iter().min_by_key(|path| (std::cmp::Reverse(path.components().count()), name_len(path)))
}

// Carry out every queued action and return the total bytes reclaimed. Actions are cleared as applied.
fn run_selected(confirmed: &[(u64, Vec<PathBuf>)], actions: &mut HashMap<PathBuf, FileAction>) -> u64 {
  confirmed.iter().map(|(size, paths)| run_group(*size, paths, actions)).sum()
}

// Apply one group's queued actions: delete the flagged files, then hardlink the flagged ones onto the
// group's shallowest survivor so they share an inode. Each freed copy reclaims one file's worth of bytes.
fn run_group(size: u64, paths: &[PathBuf], actions: &mut HashMap<PathBuf, FileAction>) -> u64 {
  let mut reclaimed = 0;

  for path in paths {
    if actions.get(path).map(|action| action.is_delete()).unwrap_or(false) {
      if std::fs::remove_file(path).is_ok() { reclaimed += size; }
      actions.remove(path);
    }
  }

  let to_link: Vec<PathBuf> = paths
    .iter()
    .filter(|path| actions.get(*path) == Some(&FileAction::Hardlink))
    .cloned()
    .collect();
  if let Some(source) = keeper_shallowest(&to_link).cloned() {
    for path in &to_link {
      if *path != source && relink(&source, path) { reclaimed += size; }
    }
  }
  for path in &to_link {
    actions.remove(path);
  }
  reclaimed
}

// Replace `target` with a hardlink to `source` without ever leaving `target` missing: link into a sibling
// temp path, then atomically rename it over `target`. Returns true once the link is in place. A source on
// another filesystem can't be linked, so the link fails and the original `target` is left untouched.
fn relink(source: &Path, target: &Path) -> bool {
  let mut temp = target.as_os_str().to_owned();
  temp.push(".rddupe-tmp");
  let temp = PathBuf::from(temp);

  if std::fs::hard_link(source, &temp).is_err() {
    return false;
  }
  if std::fs::rename(&temp, target).is_err() {
    std::fs::remove_file(&temp).ok();
    return false;
  }
  true
}

// Scroll the Hash Candidates list.
fn handle_candidate_key(code: KeyCode, scroll: &mut usize, len: usize) {
  match code {
    KeyCode::Up => *scroll = scroll.saturating_sub(1),
    KeyCode::Down => *scroll = (*scroll + 1).min(len),
    KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
    KeyCode::PageDown => *scroll = (*scroll + 10).min(len),
    KeyCode::Home | KeyCode::Char('g') => *scroll = 0,
    KeyCode::End | KeyCode::Char('G') => *scroll = len,
    _ => {}
  }
}

// Merge a DupeConfirmed group into the live list, replacing the prior state of a group by its lead path
// (the coordinator builds groups deterministically, so the first path is a stable identity as the group grows).
fn record_confirmed(confirmed: &mut Vec<(u64, Vec<PathBuf>)>, size: u64, paths: Vec<PathBuf>) {
  let lead = match paths.first() {
    Some(lead) => lead.clone(),
    None => return,
  };
  match confirmed.iter_mut().find(|(_, existing)| existing.first() == Some(&lead)) {
    Some(group) => *group = (size, paths),
    None => confirmed.push((size, paths)),
  }
}

// Drop the just-confirmed paths from the candidates list so each file lives in exactly one panel: it leaves
// "being checked" and lands in Confirmed. Groups are small, so a linear membership test is fine.
fn remove_candidates(candidates: &mut Vec<(u64, PathBuf)>, confirmed_paths: &[PathBuf]) {
  candidates.retain(|(_, path)| !confirmed_paths.contains(path));
}

/* Imports: std::collections::HashMap, std::path::PathBuf, ratatui::Frame, ratatui::layout::{Constraint, Layout, Rect}, ratatui::style::{Modifier, Style}, ratatui::text::Line, ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Row, Scrollbar, ScrollbarOrientation, ScrollbarState, Table} */
use std::collections::HashMap;
use std::path::PathBuf;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
  Block, BorderType, Borders, Cell, List, ListItem, ListState, Paragraph, Row, Scrollbar,
  ScrollbarOrientation, ScrollbarState, Table,
};

// Explicit RGB status colours so the terminal's ANSI palette can't remap them (the named Color::Green
// was rendering as a muted olive/orange under some themes). Green = kept/done, yellow = link/running, red = delete.
const GREEN: Color = Color::Rgb(64, 192, 87);
const YELLOW: Color = Color::Rgb(240, 200, 40);
const RED: Color = Color::Rgb(224, 64, 64);

// Which panel the arrow keys (and Space) currently drive; the focused one gets a thick border.
#[derive(Clone, Copy, PartialEq)]
pub enum Panel {
  Candidates,
  Confirmed,
}

// What a confirmed file is queued to have done to it on Run. Absence from the action map means "keep".
// DeleteShallow (removes the shallow copies, keeps the deepest) and DeleteDeep (removes the deep copies,
// keeps the shallowest) both delete the file on Run; they carry distinct box glyphs by which key queued them.
#[derive(Clone, Copy, PartialEq)]
pub enum FileAction {
  DeleteShallow,
  DeleteDeep,
  Hardlink,
}

impl FileAction {
  // True when running this action removes the file (as opposed to hard-linking it).
  pub fn is_delete(self) -> bool {
    matches!(self, FileAction::DeleteShallow | FileAction::DeleteDeep)
  }
}

// Order candidates by size ascending so the biggest savings sit at the bottom (G jumps there);
// within a size group the shallowest path leads, then lexical for stability.
pub fn sort_candidates(candidates: &mut [(u64, PathBuf)]) {
  candidates.sort_by(|left, right| {
    left.0.cmp(&right.0)
      .then_with(|| depth(&left.1).cmp(&depth(&right.1)))
      .then_with(|| left.1.cmp(&right.1))
  });
}

// Path depth = number of components; the shallowest candidate is the natural keeper.
fn depth(path: &PathBuf) -> usize {
  path.components().count()
}

// Flatten sorted candidates into display rows: a size header once per group, then its indented paths.
pub fn build_candidate_rows(candidates: &[(u64, PathBuf)]) -> Vec<String> {
  let mut rows = Vec::new();
  let mut current_size: Option<u64> = None;
  for (size, path) in candidates {
    if current_size != Some(*size) {
      rows.push(format!("── {} ──", human_size(*size)));
      current_size = Some(*size);
    }
    rows.push(format!("  {}", path.display()));
  }
  rows
}

// Render a byte count as a compact unit-scaled size, e.g. "1.2 GiB".
fn human_size_short(bytes: u64) -> String {
  const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
  let mut value = bytes as f64;
  let mut unit_index = 0;
  while value >= 1024.0 && unit_index < UNITS.len() - 1 {
    value /= 1024.0;
    unit_index += 1;
  }
  format!("{:.1} {}", value, UNITS[unit_index])
}

// The compact size with the exact byte count alongside, for the candidate/confirmed headers.
fn human_size(bytes: u64) -> String {
  format!("{} ({} bytes)", human_size_short(bytes), bytes)
}

// The screen regions each panel occupies, derived once so rendering and click hit-testing never drift apart.
struct Areas {
  counters: Rect,
  candidates: Rect,
  confirmed: Rect,
  legend: Rect,
  status: Rect,
}

// Split the frame: left column is a short counters strip over the candidates box; the right column stacks the
// confirmed-dupes list over its action legend; a status footer runs underneath.
fn layout_areas(area: Rect) -> Areas {
  let layout = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
  let body = Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)]).split(layout[0]);
  let left = Layout::vertical([Constraint::Length(5), Constraint::Min(0)]).split(body[0]);
  let right = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(body[1]);
  Areas {
    counters: left[0],
    candidates: left[1],
    confirmed: right[0],
    legend: right[1],
    status: layout[1],
  }
}

// Hit-test a click at (column, row) against the layout, returning the focusable panel under it, if any.
pub fn panel_at(area: Rect, column: u16, row: u16) -> Option<Panel> {
  let areas = layout_areas(area);
  if rect_contains(areas.candidates, column, row) {
    return Some(Panel::Candidates);
  }
  if rect_contains(areas.confirmed, column, row) {
    return Some(Panel::Confirmed);
  }
  None
}

// Whether (column, row) falls inside rect (origin inclusive, far edges exclusive).
fn rect_contains(rect: Rect, column: u16, row: u16) -> bool {
  column >= rect.x && column < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height
}

// The live tallies shown in the counters strip: walk progress (dirs/files), how many files passed the size
// gate, and the duplicate split (confirmed groups vs files still possibly-duplicate in the candidates list).
#[derive(Clone, Copy)]
pub struct Counts {
  pub dirs_walked: u64,
  pub files_found: u64,
  pub files_sized: u64,
  pub confirmed: usize,
  pub possible: usize,
}

// Compose the frame from the shared layout regions.
pub fn render(
  frame: &mut Frame,
  counts: Counts,
  groups: &[(u64, Vec<PathBuf>)],
  actions: &HashMap<PathBuf, FileAction>,
  conf_focus: usize,
  candidate_rows: &[String],
  cand_scroll: usize,
  focus_panel: Panel,
  walk_done: bool,
  complete: bool,
  hash_pending: usize,
  pending_run: bool,
  has_run: bool,
  reclaimed: u64,
  floor_active: bool,
) {
  let areas = layout_areas(frame.area());

  render_counters(frame, areas.counters, counts, walk_done, complete, hash_pending, floor_active);
  render_candidates(frame, areas.candidates, candidate_rows, cand_scroll, focus_panel == Panel::Candidates);
  render_confirmed(frame, areas.confirmed, groups, actions, conf_focus, focus_panel == Panel::Confirmed);
  render_legend(frame, areas.legend);
  render_status(frame, areas.status, pending_run, has_run, reclaimed);
}

// Top-left strip: a three-column counters table with vertical dividers. Each column stacks a bold group title
// (Dirs/Files/Dupes), a sub-label (Walked / 1MB+·Found / Confirmed·Possible), then the values. Dirs/Files turn
// green once the walk finishes; Dupes once hashing is fully done.
fn render_counters(
  frame: &mut Frame,
  area: Rect,
  counts: Counts,
  walk_done: bool,
  complete: bool,
  hash_pending: usize,
  floor_active: bool,
) {
  let dirs = counts.dirs_walked.to_string();
  let files = format!("{} / {}", counts.files_sized, counts.files_found);
  let dupes = format!("{} / {}", counts.confirmed, counts.possible);
  // The first Files count tracks only files that pass the size floor; without it every sized file qualifies.
  let files_label = if floor_active { "1MB+ / Found" } else { "Sized / Found" };

  let titles = Row::new(vec![
    Cell::from("Dirs"), divider_cell(),
    Cell::from("Files"), divider_cell(),
    Cell::from("Dupes"),
  ]).style(Style::default().add_modifier(Modifier::BOLD));
  let labels = Row::new(vec![
    Cell::from("Walked"), divider_cell(),
    Cell::from(files_label), divider_cell(),
    Cell::from("Confirmed / Possible"),
  ]);
  let values = Row::new(vec![
    Cell::from(dirs.clone()).style(phase_style(walk_done)), divider_cell(),
    Cell::from(files.clone()).style(phase_style(walk_done)), divider_cell(),
    Cell::from(dupes.clone()).style(phase_style(complete)),
  ]);
  // Every column hugs its widest cell (label or value); any slack falls past the last column.
  let widths = [
    column_width(&["Dirs", "Walked", &dirs]), Constraint::Length(1),
    column_width(&["Files", files_label, &files]), Constraint::Length(1),
    column_width(&["Dupes", "Confirmed / Possible", &dupes]),
  ];

  let table = Table::new(vec![labels, values], widths)
    .header(titles)
    .block(Block::default().borders(Borders::ALL).title(counters_title(complete, hash_pending)));
  frame.render_widget(table, area);
}

// Prominent panel title carrying the live phase state: bold green "Complete" once everything is hashed,
// else bold yellow "Working… (N hashing)" with the live in-flight count so the sparse tail never looks frozen.
fn counters_title(complete: bool, hash_pending: usize) -> Line<'static> {
  if complete {
    return Line::from(vec![
      Span::raw("rddupe — "),
      Span::styled("Complete", Style::default().fg(GREEN).add_modifier(Modifier::BOLD)),
    ]);
  }
  Line::from(vec![
    Span::raw("rddupe — "),
    Span::styled(format!("Working… ({} hashing)", hash_pending), Style::default().fg(YELLOW).add_modifier(Modifier::BOLD)),
  ])
}

// A thin column holding the vertical divider glyph between counter columns.
fn divider_cell() -> Cell<'static> {
  Cell::from("│")
}

// Width a counter column needs to fit its widest stacked cell (title, sub-label, or value), snug with no padding.
fn column_width(cells: &[&str]) -> Constraint {
  Constraint::Length(cells.iter().map(|cell| cell.len()).max().unwrap_or(0) as u16)
}

// Green once a phase has finished, yellow while it is still running.
fn phase_style(done: bool) -> Style {
  Style::default().fg(if done { GREEN } else { YELLOW })
}

// Right column: confirmed dup groups as a scrollable list. Only the group headers are focusable (conf_focus
// is a group index); each file shows a read-only [ ]/[S]/[D]/[L] box for its queued action. The focused
// header is reversed, the list scrolls to keep the focused group's files visible, and the panel border
// thickens when active.
fn render_confirmed(
  frame: &mut Frame,
  area: Rect,
  groups: &[(u64, Vec<PathBuf>)],
  actions: &HashMap<PathBuf, FileAction>,
  conf_focus: usize,
  panel_focused: bool,
) {
  let mut items: Vec<ListItem> = Vec::new();
  let mut focus_row: Option<usize> = None;
  let mut focus_group_len = 0;

  for (group_index, (size, paths)) in groups.iter().enumerate() {
    if group_index == conf_focus {
      focus_row = Some(items.len());
      focus_group_len = paths.len();
    }
    items.push(ListItem::new(format!("── {} × {} ──", human_size(*size), paths.len())));

    for path in paths {
      let action = actions.get(path);
      let line = format!("  {} {}", action_mark(action), path.display());
      items.push(ListItem::new(line).style(action_style(action)));
    }
  }

  let border_type = if panel_focused { BorderType::Thick } else { BorderType::Plain };
  let block = Block::default()
    .borders(Borders::ALL)
    .border_type(border_type)
    .title("Confirmed Duplicates");

  let view = block.inner(area).height as usize;
  let item_count = items.len();
  let offset = group_scroll_offset(focus_row, focus_group_len, view);
  let mut state = ListState::default().with_offset(offset);
  state.select(focus_row);

  let list = List::new(items)
    .block(block)
    .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD))
    .highlight_symbol("▶ ");
  frame.render_stateful_widget(list, area, &mut state);

  let mut scrollbar_state = ScrollbarState::new(item_count.saturating_sub(view)).position(offset);
  let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);
  frame.render_stateful_widget(scrollbar, area, &mut scrollbar_state);
}

// Scroll offset that keeps the whole focused group on screen: anchor its last file row to the bottom of the
// viewport so the entries below the header stay visible, but never push the header off the top (a group taller
// than the viewport pins to its header instead).
fn group_scroll_offset(focus_row: Option<usize>, group_len: usize, view: usize) -> usize {
  let header = match focus_row {
    Some(header) => header,
    None => return 0,
  };
  let group_end = header + group_len; // index of the group's last file row
  let anchored_bottom = group_end.saturating_sub(view.saturating_sub(1));
  anchored_bottom.min(header)
}

// The deletion-box glyph for a file's queued action.
fn action_mark(action: Option<&FileAction>) -> &'static str {
  match action {
    Some(FileAction::DeleteShallow) => "[S]",
    Some(FileAction::DeleteDeep) => "[D]",
    Some(FileAction::Hardlink) => "[L]",
    None => "[ ]",
  }
}

// Row colour by fate: red for files queued to delete, yellow for hardlink, green for keepers (no action).
fn action_style(action: Option<&FileAction>) -> Style {
  let color = match action {
    Some(FileAction::DeleteShallow) | Some(FileAction::DeleteDeep) => RED,
    Some(FileAction::Hardlink) => YELLOW,
    None => GREEN,
  };
  Style::default().fg(color)
}

// Action legend under the Confirmed column: the keys that mark the focused group, plus Run.
fn render_legend(frame: &mut Frame, area: Rect) {
  let legend = "| Delete (S)hallow | Delete (D)eep | Hard(L)ink All | (R)un Selected |";
  frame.render_widget(Paragraph::new(legend), area);
}

// Bottom-left: same-size collision candidates in a scrollable box; only the visible slice is built each frame.
fn render_candidates(frame: &mut Frame, area: Rect, rows: &[String], scroll: usize, panel_focused: bool) {
  let border_type = if panel_focused { BorderType::Thick } else { BorderType::Plain };
  let block = Block::default()
    .borders(Borders::ALL)
    .border_type(border_type)
    .title("Hash Candidates");
  let inner_height = block.inner(area).height as usize;
  let max_scroll = rows.len().saturating_sub(inner_height);
  let offset = scroll.min(max_scroll);

  let end = (offset + inner_height).min(rows.len());
  let visible: Vec<Line> = rows[offset..end]
    .iter()
    .map(|row| Line::from(row.as_str()))
    .collect();
  frame.render_widget(Paragraph::new(visible).block(block), area);

  let mut scrollbar_state = ScrollbarState::new(max_scroll).position(offset);
  let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);
  frame.render_stateful_widget(scrollbar, area, &mut scrollbar_state);
}

// Bottom strip: the reclaimed banner once a run finishes, else the run-confirm prompt while armed,
// else the scanning/done key hint.
fn render_status(frame: &mut Frame, area: Rect, pending_run: bool, has_run: bool, reclaimed: u64) {
  let status = status_text(pending_run, has_run, reclaimed);
  frame.render_widget(Paragraph::new(status), area);
}

// Pick the footer text for the current run state. Armed and reclaimed states take priority over the key hint;
// the Working…/Complete phase lives in the counters panel title instead.
fn status_text(pending_run: bool, has_run: bool, reclaimed: u64) -> String {
  if pending_run {
    return "Apply queued actions? Shift+R confirms — any other key cancels.".to_string();
  }
  if has_run {
    return format!("Done! {} Reclaimed!", human_size_short(reclaimed));
  }
  "Tab switch, ↑/↓ groups, s/d/l mark group (Shift = all groups), Shift+R run, q quit".to_string()
}

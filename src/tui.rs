/* Imports: std::io::Stdout, std::time::Duration, std::thread, ratatui::Terminal, crossterm (raw mode, alt screen, event::read), crossbeam_channel, crate::{app, ui, pipeline} */

// Set up terminal: enable raw mode, enter alt screen, install a panic hook that restores it; return the Terminal handle.
pub fn init() -> Result<Terminal, TuiError> { todo!() }

// Reverse of init(): leave alt screen, disable raw mode. Call on every exit path.
pub fn restore( terminal: &mut Terminal ) -> Result<(), TuiError> { todo!() }

// Spawn a thread that blocks on crossterm event::read() and forwards each event as a Message onto the channel.
pub fn spawnInput( tx: Sender<Message> ) -> JoinHandle<()> { todo!() }

// The main loop: recv_timeout(tickRate) for Message (key/tick/pipeline result) -> app.update -> dispatch Command -> ui::render.
pub fn runLoop( terminal: &mut Terminal, app: &mut App, rx: Receiver<Message> ) -> Result<(), TuiError> { todo!() }

// Turn a Command from app.update into action: e.g. StartScan -> pipeline::spawn(roots, tx).
fn dispatch( command: Command, tx: &Sender<Message> ) { todo!() }

//! Opening and quitting Matilde. The window you left unfolds from a ball of paper with everything
//! already on it, and quitting crumples it again: the sheet of the first launch, twice as fast.
//!
//! What stands in the window is there from the start and takes typing at once: paper_sheet only
//! draws the sheet in its place. Quitting saves everything before the paper moves, and never waits
//! for the paper: whatever goes wrong, the app ends. Only on the Mac, where a window can become
//! see-through while it is open, and never under Reduce Motion.

use std::cell::Cell;
use std::time::Duration;

use rune::{CloseResponse, El, QuitReason, QuitResponse, Tx, WakeKey, el};

use crate::model::{Screen, State};
use crate::paper_sheet::{CRUMPLED, FLAT, SMOOTH};
use crate::{updates, windows};

const WAKE: WakeKey = WakeKey::new(32);

/// How much faster than the first launch the paper moves.
pub const SPEED: f64 = 2.0;
/// How long an opening window waits for the graphics card before it simply stands there.
const OPEN_PATIENCE: f64 = 0.8;
const QUIT_PATIENCE: f64 = 0.2;
/// The app has ended by now, even if no frame was ever drawn.
const LATEST_END: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Opening,
    Leaving,
}

/// What the window shows instead of its content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sheet {
    /// Nothing yet, or its content while there is no picture of it to crumple.
    Waiting { leaving: bool },
    Opening(f64),
    Crumpling(f64),
}

#[derive(Default)]
pub struct Door {
    way: Option<Way>,
    see_through: bool,
    /// The paper's colour, known once the window has been laid out.
    paper: Cell<Option<[f32; 4]>>,
    /// The graphics card is ready to draw the paper.
    ready: Cell<bool>,
    waiting: Option<f64>,
    started: Option<f64>,
}

impl Door {
    /// Called while drawing.
    pub fn look(&self, paper: rune::Color) {
        self.paper.set(Some([paper.r, paper.g, paper.b, 1.0]));
    }

    pub fn paper(&self) -> [f32; 4] {
        self.paper.get().unwrap_or([1.0; 4])
    }

    pub fn paper_is_ready(&self) {
        self.ready.set(true);
    }

    /// What to draw at a moment, with the seconds since the paper started to move.
    pub fn sheet(&self, now: f64) -> Option<Sheet> {
        let way = self.way?;
        Some(match (way, self.started) {
            (way, None) => Sheet::Waiting { leaving: way == Way::Leaving },
            (Way::Opening, Some(started)) => Sheet::Opening(now - started),
            (Way::Leaving, Some(started)) => Sheet::Crumpling(now - started),
        })
    }

    pub fn is_leaving(&self) -> bool {
        self.way == Some(Way::Leaving)
    }

    fn begin(&mut self, way: Way) {
        self.way = Some(way);
        self.ready.set(false);
        (self.waiting, self.started) = (None, None);
    }

    /// The window is itself again.
    fn fill(&mut self, window: &str, tx: &mut Tx) {
        if std::mem::take(&mut self.see_through) {
            tx.set_window_transparent(false);
            windows::show_frame(window, true);
        }
    }
}

impl State {
    /// Unfold the window as the app opens. The first launch has its own opening.
    pub fn begin_opening(&mut self) -> bool {
        let opens = cfg!(target_os = "macos") && self.screen != Screen::Welcome;
        if opens {
            self.door.begin(Way::Opening);
            self.door.see_through = true;
        }
        opens
    }

    /// Save everything and crumple the window. False if it can't be seen or shouldn't move, and
    /// the app should end at once.
    fn begin_leaving(&mut self, tx: &mut Tx) -> bool {
        crate::flush_on_exit(self, tx);
        if self.door.way.is_some()
            || self.paper_motion.is_still()
            || self.is_see_through()
            || !windows::is_on_screen(&self.window)
        {
            return false;
        }
        self.door.begin(Way::Leaving);
        tx.wake_at_key(WAKE, 0.0);
        true
    }
}

/// A window at rest isn't drawn again while its content stays the same, and catching the page
/// takes one more frame. A speck of paper behind everything makes the difference, unseen.
pub fn stir(s: &State, paper: rune::Color) -> El {
    el().key("paper-speck").size(2.0, 2.0).absolute(0.0, 0.0).inert().fill(if s.door.is_leaving() { paper } else { rune::Color::TRANSPARENT })
}

/// The app was asked to quit.
pub fn quit_requested(s: &mut State, reason: QuitReason, tx: &mut Tx) -> QuitResponse {
    // The system and the updater are waiting for the app to be gone.
    let at_once = !cfg!(target_os = "macos") || !matches!(reason, QuitReason::User | QuitReason::Unknown) || updates::is_busy();
    if at_once { QuitResponse::Quit } else { leave(s, tx) }
}

/// Every window crumples together, and then the app ends.
fn leave(s: &mut State, tx: &mut Tx) -> QuitResponse {
    // Asking again while the paper moves ends the app right away.
    if !s.begin_leaving(tx) {
        return QuitResponse::Quit;
    }
    for other in windows::other_handles(&s.window) {
        other.update(|s, tx| {
            s.begin_leaving(tx);
        });
    }
    if let Some(app) = windows::handle(&s.window) {
        std::thread::spawn(move || {
            std::thread::sleep(LATEST_END);
            app.quit();
        });
    }
    QuitResponse::Defer
}

/// Closing the last window ends the app, so it looks the same.
pub fn close_requested(s: &mut State, tx: &mut Tx) -> CloseResponse {
    let last = windows::other_handles(&s.window).is_empty();
    if cfg!(target_os = "macos") && last && !updates::is_busy() && leave(s, tx) == QuitResponse::Defer {
        CloseResponse::Defer
    } else {
        CloseResponse::Close
    }
}

pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(way) = s.door.way else { return false };
    if s.door.paper.get().is_none() {
        tx.wake_at_key(WAKE, now + 0.008);
        return false;
    }
    let still = s.paper_motion.is_still();
    let door = &mut s.door;
    let Some(started) = door.started else {
        let waiting = *door.waiting.get_or_insert(now);
        let patience = if way == Way::Opening { OPEN_PATIENCE } else { QUIT_PATIENCE };
        if still || (!door.ready.get() && now >= waiting + patience) {
            if way == Way::Leaving {
                tx.quit();
            } else {
                door.way = None;
                door.fill(&s.window, tx);
            }
            return true;
        }
        if door.ready.get() {
            door.started = Some(now);
            if way == Way::Leaving {
                door.see_through = true;
                tx.set_window_transparent(true);
                windows::show_frame(&s.window, false);
            }
        }
        tx.wake_at_key(WAKE, now + 0.008);
        // The page is caught while drawing, and nothing else makes a resting window draw.
        return way == Way::Leaving || door.started.is_some();
    };
    let at = now - started;
    let end = match way {
        Way::Leaving => CRUMPLED,
        Way::Opening if door.see_through => FLAT,
        Way::Opening => FLAT + SMOOTH,
    } / SPEED;
    if at < end {
        tx.wake_at_key(WAKE, started + end);
        return false;
    }
    match way {
        Way::Leaving => tx.quit(),
        Way::Opening if door.see_through => {
            door.fill(&s.window, tx);
            tx.wake_at_key(WAKE, now + 0.008);
        }
        Way::Opening => door.way = None,
    }
    true
}

/// For pictures: the window on its way in or out.
pub fn scene(dark: bool, leaving: bool) -> State {
    let mut s = State::default();
    s.theme_override = Some(dark);
    s.screen = Screen::Home;
    s.paper_motion.look(820.0, false);
    s.door.begin(if leaving { Way::Leaving } else { Way::Opening });
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    const FRAME: f64 = 1.0 / 60.0;

    fn opened(still: bool) -> (tempfile::TempDir, Runtime<State>) {
        let temp = tempfile::tempdir().unwrap();
        let (root, store) = (temp.path().join("notes"), temp.path().join("store"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Letter.md"), "Dear you,").unwrap();
        let mut state = State::loaded(Workspace::open(&root, &store).unwrap()).unwrap();
        state.theme_override = Some(false);
        let mut runtime = Runtime::new(state, crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.set_system_reduced_motion(still);
        runtime.poll = Some(crate::model::poll_state);
        runtime.frame(0.0);
        (temp, runtime)
    }

    fn run(runtime: &mut Runtime<State>, seconds: f64) {
        for _ in 0..(seconds / FRAME).ceil() as usize {
            runtime.frame(FRAME);
        }
    }

    fn asked_to_quit(runtime: &mut Runtime<State>) -> QuitResponse {
        let mut answer = QuitResponse::Quit;
        runtime.update(|s, tx| answer = leave(s, tx));
        answer
    }

    fn has_quit(runtime: &Runtime<State>) -> bool {
        runtime.shell_request.is_some()
    }

    #[test]
    fn quitting_saves_first_then_crumples_and_ends() {
        let (temp, mut runtime) = opened(false);
        runtime.update(|s, _tx| s.open_note(0));
        run(&mut runtime, 0.2);
        runtime.update(|s, _tx| s.notes[0].body = crate::model::body_edit("Dear you, wait for me."));
        assert_eq!(asked_to_quit(&mut runtime), QuitResponse::Defer);
        assert_eq!(std::fs::read_to_string(temp.path().join("notes/Letter.md")).unwrap(), "Dear you, wait for me.");
        runtime.state.door.paper_is_ready();
        run(&mut runtime, 0.2);
        assert!(matches!(runtime.state.door.sheet(runtime.clock()), Some(Sheet::Crumpling(_))));
        assert!(!has_quit(&runtime));
        // Keys no longer reach the note.
        runtime.key(KeyEvent { key: Key::Text("x".into()), mods: Mods::NONE });
        run(&mut runtime, 0.3);
        assert_eq!(runtime.state.notes[0].body.text, "Dear you, wait for me.");
        assert!(has_quit(&runtime));
    }

    #[test]
    fn quitting_never_waits_for_the_paper() {
        // No graphics card.
        let (_temp, mut runtime) = opened(false);
        assert_eq!(asked_to_quit(&mut runtime), QuitResponse::Defer);
        run(&mut runtime, 0.3);
        assert!(has_quit(&runtime));
        // Asked twice.
        let (_temp, mut runtime) = opened(false);
        assert_eq!(asked_to_quit(&mut runtime), QuitResponse::Defer);
        assert_eq!(asked_to_quit(&mut runtime), QuitResponse::Quit);
        // Reduce Motion.
        let (_temp, mut runtime) = opened(true);
        assert_eq!(asked_to_quit(&mut runtime), QuitResponse::Quit);
        // The system is shutting down, or an update is being put in place.
        for reason in [QuitReason::SessionEnd, QuitReason::Update] {
            let (_temp, mut runtime) = opened(false);
            runtime.update(|s, tx| assert_eq!(quit_requested(s, reason, tx), QuitResponse::Quit));
            assert!(!runtime.state.door.is_leaving());
        }
    }

    fn opening(still: bool) -> (tempfile::TempDir, Runtime<State>) {
        let (temp, mut runtime) = opened(still);
        runtime.state.door.begin(Way::Opening);
        runtime.state.door.see_through = true;
        (temp, runtime)
    }

    #[test]
    fn the_window_unfolds_and_is_itself_again() {
        let (_temp, mut runtime) = opening(false);
        run(&mut runtime, 0.1);
        assert_eq!(runtime.state.door.sheet(0.0), Some(Sheet::Waiting { leaving: false }));
        runtime.state.door.paper_is_ready();
        run(&mut runtime, 0.5);
        assert!(runtime.state.door.see_through);
        run(&mut runtime, 0.2);
        assert!(!runtime.state.door.see_through && runtime.state.door.way.is_some(), "the last creases ease out");
        run(&mut runtime, 1.0);
        assert!(runtime.state.door.way.is_none());
        assert!(!has_quit(&runtime));
    }

    #[test]
    fn a_window_without_paper_is_simply_there() {
        let (_temp, mut runtime) = opening(false);
        run(&mut runtime, 0.9);
        assert!(runtime.state.door.way.is_none() && !runtime.state.door.see_through);
        let (_temp, mut runtime) = opening(true);
        run(&mut runtime, 0.05);
        assert!(runtime.state.door.way.is_none() && !runtime.state.door.see_through);
    }

    #[test]
    fn the_first_launch_keeps_its_own_opening() {
        let mut state = crate::welcome::welcome_state();
        assert!(!state.begin_opening() && state.door.way.is_none());
    }
}

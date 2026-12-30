//! The first minutes with Matilde: a ball of paper appears and opens into a sheet, the name is
//! written on it, and the first page asks one question. The answer is a real note. Once there is something to read, one
//! prepared comment shows how Matilde replies, and the page is finished with the seal.
//!
//! The comment is only drawn: nothing is sent, and nothing about it is saved with the note. The
//! page is a guide in memory, so leaving it at any point simply leaves the note behind.

use std::cell::Cell;
use std::ops::Range;
use std::sync::LazyLock;

use rune::{
    Curve, Cx, Easing, El, ElementShader, Live, ShaderPending, ShaderSpec, ShaderUniforms, Span, TextEdit, TextHighlight, Transition,
    Tx, WakeKey, col, el, row, text,
};

use crate::comments::{self, MarginKey};
use crate::keep_going;
use crate::markdown::StyledMarkdown;
use crate::model::{Note, Screen, State};
use crate::paper_sheet;
use crate::theme::{Paper, serif, ui_font};
use crate::ui;
use crate::windows;

const WAKE: WakeKey = WakeKey::new(31);

pub const TITLE: &str = "On my mind";
pub const QUESTION: &str = "What\u{2019}s been on your mind lately?";
pub const PLACEHOLDER: &str = "A sentence or two is plenty\u{2026}";
const REPLY: &str = "What made you think of this now? The answer might be your next sentence.";
const HONEST: &str = "An example. Nothing was sent.";

/// Set in the workspace once its first page has been offered.
const OFFERED: &str = "firstPage";

// When each part of the welcome begins, in seconds after the window is first drawn.
/// How long the opening waits for the graphics card to be ready for the paper.
const PATIENCE: f64 = 2.0;
/// Nothing is written before the sheet lies flat.
const NAME_AT: f64 = paper_sheet::FLAT + 0.1;
const NAME_SECONDS: f32 = 1.5;
const LINE_AT: f64 = NAME_AT + 1.0;
const START_AT: f64 = NAME_AT + 1.35;

/// Matilde answers once there is something to read and the writer has stopped for a moment.
const ENOUGH_WORDS: usize = 5;
const PAUSE: f64 = 1.6;
const LONG_PAUSE: f64 = 5.0;

pub struct FirstPage {
    arrival: Arrival,
    page: Option<Page>,
    /// The notes folder is gone or can't be opened, so the welcome offers another one.
    pub needs_folder: bool,
}

/// The welcome screen coming together.
struct Arrival {
    /// Drawn once, and ready to move without a stutter.
    drawn: Cell<bool>,
    ready: Cell<bool>,
    waiting: Option<f64>,
    started: Option<f64>,
    landed: bool,
    /// The window shows what is behind it until the sheet lies flat.
    see_through: bool,
    name: Live<f32>,
    line: Live<f32>,
    start: Live<f32>,
}

struct Page {
    note: usize,
    /// The caret still has to go to the page.
    focus: bool,
    body: String,
    changed: f64,
    answered: bool,
}

/// Where the first page is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Writing,
    Answered,
    Finished,
}

impl Default for FirstPage {
    fn default() -> Self {
        Self {
            arrival: Arrival {
                drawn: Cell::new(false),
                ready: Cell::new(false),
                waiting: None,
                started: None,
                landed: false,
                see_through: false,
                name: Live::new(0.0),
                line: Live::new(0.0),
                start: Live::new(0.0),
            },
            page: None,
            needs_folder: false,
        }
    }
}

impl Arrival {
    /// Everything in place at once.
    fn stand(&mut self) {
        for part in [&self.name, &self.line, &self.start] {
            part.snap(1.0);
        }
        self.landed = true;
    }
}

impl FirstPage {
    /// The graphics card has everything it needs for the paper.
    pub fn paper_is_ready(&self) {
        self.arrival.ready.set(true);
    }

    /// Seconds since the ball appeared, while there is paper to draw.
    pub fn paper_time(&self, now: f64) -> Option<f64> {
        self.arrival.started.map(|started| now - started)
    }

    /// Someone who has written here before: no opening, and a way to their folder.
    pub fn look_for_folder(&mut self) {
        self.needs_folder = true;
        self.arrival.stand();
    }
}

impl State {
    /// A real first launch on the Mac opens in a see-through window. Windows can't change a
    /// window that way without making a new one, so there the ball lands on the desk.
    pub fn begin_see_through(&mut self) -> bool {
        let clear = cfg!(target_os = "macos") && self.screen == Screen::Welcome && !self.first_page.arrival.landed;
        self.first_page.arrival.see_through = clear;
        clear
    }

    /// Whether the window behind the welcome is still see-through.
    pub fn is_see_through(&self) -> bool {
        self.screen == Screen::Welcome && self.first_page.arrival.see_through && !self.paper_motion.is_still()
    }
}

impl State {
    /// Open the first page in a workspace that holds nothing but the welcome note.
    pub fn begin_first_page(&mut self) {
        let Some(workspace) = &self.workspace else { return };
        let state = |name: &str| workspace.state(name).ok().flatten();
        let new = state(OFFERED).is_none()
            && self.notes.len() == 1
            && state("welcomeDraft").is_some_and(|draft| draft == self.notes[0].draft_id);
        if !new {
            return;
        }
        if let Err(error) = workspace.set_state(OFFERED, "true") {
            eprintln!("Matilde: could not remember the first page: {error}");
        }
        let Some(note) = self.create_note_now() else { return };
        self.notes[self.active].title = TextEdit::new(TITLE);
        self.flush_active();
        self.sidebar_open = false;
        self.first_page.page =
            Some(Page { note, focus: true, body: String::new(), changed: 0.0, answered: false });
    }

    /// Where the first page is, while this note is it.
    pub fn first_page_step(&self, note: &Note) -> Option<Step> {
        let page = self.first_page.page.as_ref().filter(|page| page.note == note.id)?;
        Some(if self.finished.is_sealed(note) {
            Step::Finished
        } else if page.answered {
            Step::Answered
        } else {
            Step::Writing
        })
    }

    fn leave_first_page(&mut self) {
        self.first_page.page = None;
        self.sidebar_open = true;
    }
}

/// Bring the welcome together, and notice when the first page is ready for an answer.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let arriving = s.screen == Screen::Welcome;
    let redraw = arriving && arrive(s, now, tx);
    let arrival = &mut s.first_page.arrival;
    if arrival.see_through && (!arriving || arrival.landed) {
        arrival.see_through = false;
        tx.set_window_transparent(false);
        windows::show_buttons(&s.window, true);
        return true;
    }
    if arriving {
        return redraw;
    }
    let Some(page) = s.first_page.page.as_mut() else { return false };
    let open = (s.screen == Screen::Editor).then(|| s.notes.get(s.active)).flatten();
    let Some(note) = open.filter(|note| note.id == page.note) else {
        s.leave_first_page();
        return true;
    };
    if page.focus {
        page.focus = false;
        tx.focus(format!("body-{}", note.id), false);
    }
    if page.answered || s.finished.is_sealed(note) {
        return false;
    }
    if page.body != note.body.text {
        page.body = note.body.text.to_string();
        page.changed = now;
    }
    if passage(&page.body).is_none() {
        return false;
    }
    let enough = page.body.split_whitespace().count() >= ENOUGH_WORDS;
    let due = page.changed + if enough { PAUSE } else { LONG_PAUSE };
    if now < due {
        tx.wake_at_key(WAKE, due);
        return false;
    }
    page.answered = true;
    tx.animated();
    true
}

fn arrive(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let still = s.paper_motion.is_still();
    let arrival = &mut s.first_page.arrival;
    if !arrival.drawn.get() {
        tx.wake_at_key(WAKE, now + 0.008);
        return false;
    }
    let smooth = arrival.started.is_none_or(|started| paper_sheet::is_over(now - started));
    if arrival.landed && arrival.start.get() == 1.0 {
        if !smooth {
            tx.wake_at_key(WAKE, now + 0.2);
        } else if arrival.started.take().is_some() {
            return true;
        }
        return false;
    }
    if still {
        arrival.stand();
        return true;
    }
    let waiting = *arrival.waiting.get_or_insert(now);
    if arrival.started.is_none() && !arrival.ready.get() {
        if now < waiting + PATIENCE {
            tx.wake_at_key(WAKE, now + 0.016);
            return false;
        }
        // Without the paper there is nothing to wait for.
        arrival.stand();
        return true;
    }
    let started = *arrival.started.get_or_insert(now);
    let mut next = None;
    for (at, part) in
        [(NAME_AT, &arrival.name), (LINE_AT, &arrival.line), (START_AT, &arrival.start)]
    {
        if now >= started + at {
            if part.get() != 1.0 {
                part.set(1.0);
            }
        } else if next.is_none() {
            next = Some(started + at);
        }
    }
    let land = started + paper_sheet::FLAT;
    let mut redraw = false;
    if !arrival.landed {
        if now >= land {
            arrival.landed = true;
            redraw = true;
        } else {
            next = Some(next.map_or(land, |next| f64::min(next, land)));
        }
    }
    if let Some(next) = next {
        tx.wake_at_key(WAKE, next);
    }
    redraw
}

/// The welcome screen's paper, appearing as a ball and opening under the words written on it.
pub fn unfold(s: &State, surface: El, words: El, p: Paper) -> El {
    let arrival = &s.first_page.arrival;
    arrival.drawn.set(true);
    let mut sheet = el().key("welcome-sheet").w_full().h_full().absolute(0.0, 0.0);
    if arrival.landed {
        sheet = sheet.child(surface);
    }
    if !arrival.landed || arrival.started.is_some() {
        sheet = sheet.child(
            rune::effect(paper_sheet::SLOT)
                .key("welcome-paper-ball")
                .effect_data([p.bg.r, p.bg.g, p.bg.b, 1.0])
                .w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .inert(),
        );
    }
    sheet.child(words)
}

/// The name, written in ink that spreads into the paper and dries.
pub fn name(s: &State, p: Paper) -> El {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(NAME_WGSL));
    let uniforms = ShaderUniforms::new()
        .live_f32(s.first_page.arrival.name.smooth_with(Curve::linear(NAME_SECONDS)))
        .vec4(crate::ink::srgb(p.accent));
    el().key("welcome-name")
        .px(36.0)
        .py(10.0)
        .shader(ElementShader::new((*SPEC).clone()).pending(ShaderPending::Hidden).uniforms(uniforms))
        .child(text("Matilde").font(serif(84.0, 400.0, 100.0)).color(p.ink))
}

/// The line under the name, then the ways to begin: each comes up on its own.
pub fn line_appears(s: &State, content: El) -> El {
    appears(&s.first_page.arrival.line, content)
}

pub fn start_appears(s: &State, content: El) -> El {
    appears(&s.first_page.arrival.start, content)
}

fn appears(part: &Live<f32>, content: El) -> El {
    content.live_opacity(part.smooth_with(Curve::tween(0.7, Easing::EASE_OUT)))
}

/// The question, in place of the space between the title and the writing.
pub fn question(p: Paper) -> El {
    text(QUESTION)
        .font(serif(20.0, 400.0, 28.0).italic())
        .color(p.muted)
        .w_full()
        .wrap()
        .pb(8.0)
}

/// The sentence Matilde replies to: the first one on the page.
fn passage(body: &str) -> Option<Range<usize>> {
    let first = body.find(|c: char| !c.is_whitespace())?;
    let line_end = body[first..].find('\n').map_or(body.len(), |index| first + index);
    let start = keep_going::line_content_start(body, line_end).max(first);
    let end = keep_going::boundaries(body, start, line_end).first().copied().unwrap_or(line_end);
    let end = start + body[start..end].trim_end().len();
    (end > start).then_some(start..end)
}

fn answered_passage(s: &State, note: &Note) -> Option<Range<usize>> {
    (s.first_page_step(note)? != Step::Writing).then(|| passage(&note.body.text)).flatten()
}

/// Whether the prepared comment stands in the margin.
pub fn has_comment(s: &State, note: &Note) -> bool {
    answered_passage(s, note).is_some()
}

const PASSAGE: &str = "first-page-passage";

/// Mark the sentence the comment is about, the way a real one is marked.
pub fn mark(s: &State, note: &Note, styled: &mut StyledMarkdown, p: Paper) {
    if let Some(range) = answered_passage(s, note) {
        styled.spans.push(Span::new(range.start, range.end).underline(p.accent.alpha(0.45)));
    }
}

pub fn highlight(s: &State, note: &Note, p: Paper) -> Option<TextHighlight> {
    let range = answered_passage(s, note)?;
    Some(TextHighlight::new(range, p.accent.alpha(0.05)).radius(2.0).key(PASSAGE))
}

/// The prepared comment, beside the sentence it is about.
pub fn margin(s: &State, cx: &Cx<State>, note: &Note, p: Paper) -> El {
    let quote = answered_passage(s, note).map(|range| note.body.text[range].to_string()).unwrap_or_default();
    // The writing's own top until the sentence has been laid out once.
    let top = comments::card_top(cx, PASSAGE, s.prefs.scale())
        .or_else(|| comments::card_top(cx, &format!("body-{}", note.id), s.prefs.scale()))
        .unwrap_or(150.0);
    let width = comments::card_width(cx);
    let card = comments::card_surface("first-page-comment", width, p.ink.alpha(0.09), 0.04, p)
        .gap(8.0)
        .child(comments::passage_quote(&quote, 2, MarginKey::Ask(uuid::Uuid::nil()), p))
        .child(comments::matilde_label(p))
        .child(comments::card_copy(REPLY, p))
        .child(text(HONEST).font(ui_font(11.5, 400.0)).color(p.muted));
    ui::floating(el()).key("first-page-margin").w(width).min_w(width).h(top + 260.0).child(card.absolute(0.0, top))
}

/// Height of the guide at the foot of the page. The writing stops above it, so the caret never
/// goes behind the guide.
pub const FOOT: f32 = 96.0;

/// One quiet line at the foot of the page: what just happened, and the way on.
pub fn guide(s: &State, note: &Note, p: Paper) -> Option<El> {
    let step = s.first_page_step(note)?;
    let (words, action) = match step {
        Step::Writing => (
            "Only you can read this.".to_string(),
            ui::link_button("Skip", p, |s: &mut State, _tx| s.leave_first_page()),
        ),
        Step::Answered => (
            "Matilde asks. The writing stays yours.".to_string(),
            ui::primary_button("Finish this page", true, p, crate::finished::toggle),
        ),
        Step::Finished => (
            format!("Your first page. It\u{2019}s in {}.", s.first_page_folder()),
            ui::primary_button("Look around", true, p, |s: &mut State, _tx| s.leave_first_page()),
        ),
    };
    Some(
        col()
            .key("first-page-foot")
            .w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .justify_end()
            .child(
                row().key("first-page-guide").w_full().h(FOOT).center()
                    .child(
                        row()
                            .key(format!("first-page-{step:?}"))
                            .center_y()
                            .gap(14.0)
                            .transition(Transition::opacity())
                            .transition_motion(
                                Curve::tween(0.35, Easing::EASE_OUT),
                                Curve::tween(0.12, Easing::EASE_IN),
                            )
                            .child(text(words).font(ui_font(13.0, 400.0)).color(p.muted))
                            .child(action),
                    ),
            ),
    )
}

impl State {
    fn first_page_folder(&self) -> String {
        let Some(workspace) = &self.workspace else { return "Documents/Matilde".into() };
        let shown = crate::prefs::display_path(workspace.root());
        match shown.strip_prefix("~/") {
            Some(inside) => inside.to_string(),
            None => workspace.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or(shown),
        }
    }
}

const NAME_WGSL: &str = r#"
fn hash(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    q += dot(q, q.yzx + vec3<f32>(33.33));
    return fract((q.x + q.y) * q.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(i), hash(i + vec2<f32>(1.0, 0.0)), u.x),
        mix(hash(i + vec2<f32>(0.0, 1.0)), hash(i + vec2<f32>(1.0, 1.0)), u.x),
        u.y,
    );
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let t = clamp(rune_param(0u), 0.0, 1.0);
    if (t <= 0.0) { return vec4<f32>(0.0); }
    if (t >= 1.0) { return rune_sample(in.uv); }
    let size = u_rune.size;
    let at = in.uv * size;
    let c = rune_sample_srgb(in.uv);
    if (c.a <= 0.002) { return vec4<f32>(0.0); }

    // The hand moves from left to right, leaning a little, and slows towards the end.
    let hand = 1.0 - pow(1.0 - clamp(t / 0.8, 0.0, 1.0), 1.6);
    let behind = hand * (size.x + 90.0) - at.x + (at.y - size.y * 0.5) * 0.28;
    // Ink reaches some fibres sooner than others.
    let fibre = noise(at * 0.11) * 0.75 + noise(at * 0.4) * 0.25;
    let soaked = smoothstep(fibre * 58.0, fibre * 58.0 + 26.0, behind);
    // It is a shade warmer while it is wet, and all dry at the end.
    let wet = (1.0 - smoothstep(20.0, 190.0, behind)) * (1.0 - smoothstep(0.8, 1.0, t));
    let warm = vec3<f32>(rune_param(1u), rune_param(2u), rune_param(3u));
    let alpha = c.a * soaked;
    if (alpha <= 0.002) { return vec4<f32>(0.0); }
    return rune_from_srgb(vec4<f32>(mix(c.rgb, warm, wet * 0.65), alpha));
}
"#;

/// For pictures: the first page at one of its steps.
pub fn scene(dark: bool, step: Step) -> State {
    let mut s = crate::welcome::welcome_state();
    let folder = std::env::temp_dir().join(format!("matilde-first-page-{}", std::process::id()));
    if let Ok(loaded) = crate::welcome::load_workspace(&folder.join("Matilde"), &folder.join("store")) {
        s = loaded;
        s.begin_first_page();
    }
    s.theme_override = Some(dark);
    if step != Step::Writing {
        let note = &mut s.notes[0];
        note.body = crate::model::body_edit(
            "I keep thinking about the flat we almost took in Lisbon. Two rooms, a lemon tree in the yard, and a landlord who wanted to know if we sang.\n\nWe said no and signed nothing. I still hum when I do the dishes, and I wonder who lives there now.",
        );
        s.first_page.page.as_mut().unwrap().answered = true;
    }
    if step == Step::Finished {
        s.write_seal(0, Some(crate::workspace::now_seconds()));
    }
    s
}

/// For pictures: the welcome note, once the first page is over.
pub fn note_scene(dark: bool) -> State {
    let mut s = scene(dark, Step::Finished);
    s.leave_first_page();
    s.open_note(1);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use std::path::Path;

    const FRAME: f64 = 1.0 / 60.0;

    fn launched(folder: &Path, still: bool) -> Runtime<State> {
        let mut state = crate::welcome::welcome_state();
        state.prefs_path = Some(folder.join("rune-preferences.json"));
        state.default_root = Some(folder.join("Matilde"));
        state.theme_override = Some(false);
        let env = Env::new(true, 1.0);
        let mut runtime = Runtime::new(state, crate::view, (1240.0, 820.0), env);
        runtime.set_system_reduced_motion(still);
        runtime.poll = Some(crate::model::poll_state);
        runtime.state.first_page.paper_is_ready();
        runtime.frame(0.0);
        runtime
    }

    fn run(runtime: &mut Runtime<State>, seconds: f64) {
        for _ in 0..(seconds / FRAME).ceil() as usize {
            runtime.frame(FRAME);
        }
    }

    fn begin(runtime: &mut Runtime<State>) {
        run(runtime, 5.0);
        press(runtime, "welcome-body", "Start writing");
        run(runtime, 0.6);
    }

    fn press(runtime: &mut Runtime<State>, scope: &str, label: &str) {
        let button = runtime.find_by_role_in(scope, "button", label).unwrap_or_else(|_| panic!("no {label}"));
        let rect = button.rect;
        let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.frame(FRAME);
        runtime.pointer_up(x, y);
        runtime.frame(FRAME);
    }

    fn type_text(runtime: &mut Runtime<State>, words: &str) {
        runtime.key(KeyEvent { key: Key::Text(words.into()), mods: Mods::NONE });
        runtime.frame(FRAME);
    }

    fn open_note(s: &State) -> &Note {
        &s.notes[s.active]
    }

    fn step(runtime: &Runtime<State>) -> Option<Step> {
        runtime.state.first_page_step(open_note(&runtime.state))
    }

    #[test]
    fn the_first_page_is_asked_answered_and_finished() {
        let temp = tempfile::tempdir().unwrap();
        let mut runtime = launched(temp.path(), false);
        begin(&mut runtime);
        assert_eq!(open_note(&runtime.state).title.text, TITLE);
        assert!(temp.path().join("Matilde/On my mind.md").exists());
        assert_eq!(runtime.state.notes.len(), 2, "the welcome note waits beside it");
        assert!(!runtime.state.sidebar_open);
        assert!(runtime.presented("editor-top-actions").is_none());

        // The caret is already on the page, and nothing interrupts the writing.
        type_text(&mut runtime, "I miss the sea more than I thought.");
        run(&mut runtime, 1.0);
        assert_eq!(step(&runtime), Some(Step::Writing));
        type_text(&mut runtime, " Every single day.");
        run(&mut runtime, 1.0);
        assert_eq!(step(&runtime), Some(Step::Writing));
        run(&mut runtime, 1.2);
        assert_eq!(step(&runtime), Some(Step::Answered));
        assert!(runtime.presented("first-page-comment").is_some());

        // However much there is, the writing stops above the guide.
        let guide = runtime.presented("first-page-guide").unwrap().0;
        let page = runtime.presented(&crate::place::page_key(open_note(&runtime.state).id)).unwrap().0;
        assert!(page[1] + page[3] <= guide[1] + 0.5);

        // The example is only drawn: nothing of it is kept with the note.
        let note = open_note(&runtime.state);
        assert!(note.reviews.is_empty() && note.private_comments.is_empty());
        press(&mut runtime, "first-page-guide", "Finish this page");
        run(&mut runtime, 2.0);
        assert_eq!(step(&runtime), Some(Step::Finished));
        press(&mut runtime, "first-page-guide", "Look around");
        run(&mut runtime, 0.6);
        assert_eq!(step(&runtime), None);
        assert!(runtime.state.sidebar_open);
        assert!(runtime.presented("first-page-comment").is_none());
        assert!(runtime.presented("editor-top-actions").is_some());
        let kept = std::fs::read_to_string(temp.path().join("Matilde/On my mind.md")).unwrap();
        assert_eq!(kept, "I miss the sea more than I thought. Every single day.");
    }

    #[test]
    fn a_long_first_page_follows_the_caret_above_the_guide() {
        let temp = tempfile::tempdir().unwrap();
        let mut runtime = launched(temp.path(), false);
        begin(&mut runtime);
        for line in 0..40 {
            type_text(&mut runtime, &format!("Something small, number {line}."));
            runtime.key(KeyEvent { key: Key::Enter, mods: Mods::NONE });
            runtime.frame(FRAME);
        }
        run(&mut runtime, 1.0);
        let guide = runtime.presented("first-page-guide").unwrap().0;
        let body = runtime.presented(&format!("body-{}", open_note(&runtime.state).id)).unwrap().0;
        assert!(body[1] < 0.0, "the page scrolled");
        assert!(body[1] + body[3] <= guide[1] + 40.0, "{body:?} {guide:?}");
    }

    #[test]
    fn it_can_be_skipped_or_left_and_is_offered_once() {
        let temp = tempfile::tempdir().unwrap();
        let mut runtime = launched(temp.path(), false);
        begin(&mut runtime);
        type_text(&mut runtime, "Bread.");
        press(&mut runtime, "first-page-guide", "Skip");
        run(&mut runtime, 0.6);
        assert_eq!(step(&runtime), None);
        assert!(runtime.state.sidebar_open);
        assert_eq!(open_note(&runtime.state).body.text, "Bread.");

        let other = tempfile::tempdir().unwrap();
        let mut runtime = launched(other.path(), false);
        begin(&mut runtime);
        runtime.update(|s, _tx| s.go_home());
        run(&mut runtime, 0.2);
        assert!(runtime.state.first_page.page.is_none() && runtime.state.sidebar_open);
        runtime.update(|s, _tx| s.begin_first_page());
        assert_eq!(runtime.state.notes.len(), 2);
        assert!(runtime.state.first_page.page.is_none());
    }

    #[test]
    fn a_folder_that_holds_writing_opens_as_it_is() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Matilde");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Letter.md"), "Dear you").unwrap();
        let mut runtime = launched(temp.path(), false);
        begin(&mut runtime);
        assert_eq!(runtime.state.notes.len(), 1);
        assert_eq!(step(&runtime), None);
        assert_eq!(std::fs::read_to_string(root.join("Letter.md")).unwrap(), "Dear you");
    }

    #[test]
    fn the_welcome_comes_together_once_and_stands_at_once_under_reduce_motion() {
        let temp = tempfile::tempdir().unwrap();
        let mut runtime = launched(temp.path(), false);
        run(&mut runtime, 1.5);
        assert!(!runtime.state.first_page.arrival.landed);
        assert_eq!(runtime.state.first_page.arrival.start.get(), 0.0);
        run(&mut runtime, 2.4);
        assert!(runtime.state.first_page.arrival.landed);
        assert_eq!(runtime.state.first_page.arrival.start.get(), 1.0);
        assert!(runtime.presented("welcome-paper-ball").is_some(), "the last creases ease out under the words");
        run(&mut runtime, 1.6);
        assert!(runtime.presented("welcome-paper-ball").is_none());
        let mut runtime = launched(temp.path(), true);
        run(&mut runtime, 0.05);
        assert!(runtime.state.first_page.arrival.landed);
        assert_eq!(runtime.state.first_page.arrival.start.get(), 1.0);
    }

    #[test]
    fn the_window_is_see_through_only_until_the_sheet_lies_flat() {
        let opening = |still: bool| {
            let temp = tempfile::tempdir().unwrap();
            let mut runtime = launched(temp.path(), still);
            runtime.state.first_page.arrival.see_through = true;
            runtime.frame(FRAME);
            (temp, runtime)
        };
        let (_temp, mut runtime) = opening(false);
        run(&mut runtime, 1.0);
        assert!(runtime.state.is_see_through());
        run(&mut runtime, 2.2);
        assert!(!runtime.state.first_page.arrival.see_through);

        // Return starts writing at once, and the page is never see-through.
        let (_temp, mut runtime) = opening(false);
        runtime.update(|s, tx| s.start_writing(tx));
        run(&mut runtime, 0.2);
        assert_eq!(step(&runtime), Some(Step::Writing));
        assert!(!runtime.state.first_page.arrival.see_through);

        let (_temp, mut runtime) = opening(true);
        assert!(!runtime.state.is_see_through());
        run(&mut runtime, 0.1);
        assert!(!runtime.state.first_page.arrival.see_through);
    }

    #[test]
    fn the_ball_waits_until_it_can_be_drawn_but_not_forever() {
        let temp = tempfile::tempdir().unwrap();
        let mut runtime = launched(temp.path(), false);
        runtime.state.first_page.arrival.ready.set(false);
        run(&mut runtime, 1.0);
        assert!(runtime.state.first_page.arrival.started.is_none());
        assert_eq!(runtime.state.first_page.arrival.start.get(), 0.0);
        run(&mut runtime, 1.2);
        assert!(runtime.state.first_page.arrival.landed);
        assert_eq!(runtime.state.first_page.arrival.start.get(), 1.0);
    }

    #[test]
    fn a_missing_folder_can_be_replaced_from_the_welcome() {
        let temp = tempfile::tempdir().unwrap();
        let mut runtime = launched(temp.path(), false);
        assert!(runtime.find_by_role_in("welcome-body", "button", "Choose a folder\u{2026}").is_err());
        runtime.update(|s, _tx| s.first_page.look_for_folder());
        run(&mut runtime, 0.1);
        assert!(runtime.find_by_role_in("welcome-body", "button", "Choose a folder\u{2026}").is_ok());
        assert!(!runtime.state.begin_see_through());
    }

    #[test]
    fn the_comment_is_about_the_first_sentence() {
        let quoted = |body: &str| passage(body).map(|range| body[range].to_string());
        assert_eq!(quoted("One thing. Another."), Some("One thing.".into()));
        assert_eq!(quoted("\n\n- a list, first\n- second"), Some("a list, first".into()));
        assert_eq!(quoted("no full stop yet"), Some("no full stop yet".into()));
        assert_eq!(quoted("Über Straßen… und mehr"), Some("Über Straßen…".into()));
        assert_eq!(quoted("  \n "), None);
        assert_eq!(quoted("- "), None);
    }
}

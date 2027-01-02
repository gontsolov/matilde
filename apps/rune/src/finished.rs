//! Finished writing: one small red seal, like the one pressed beside a signature. There is no list
//! of statuses; whatever has no seal is still in progress.
//!
//! Finishing a note presses the seal below its last line. The sidebar shows a tiny one beside the
//! title and can be narrowed to finished notes or to those in progress. Pressing the seal takes it
//! off again. Kept with the workspace on this device, never in the Markdown, and not synced yet.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Local};
use rune::{
    Align, Color, Cursor, Curve, Cx, El, ElementShader, Live, ShaderSpec, ShaderUniforms, Side, Tx, WakeKey, el, icon,
    row, text,
};

use crate::gaps;
use crate::icons;
use crate::model::{Note, Screen, State};
use crate::theme::{Paper, serif, ui_font};
use crate::ui;
use crate::windows::Change;
use crate::workspace::{Workspace, now_seconds};

pub const FINISH: &str = "Mark as Finished";
pub const REOPEN: &str = "Reopen";
const STORED: &str = "finished:";
const FILTER_BUTTON: &str = "sidebar-filter";

const WAKE: WakeKey = WakeKey::new(28);
/// The page comes to rest first, then the seal comes down.
const PAUSE: f64 = 0.30;
const PRESS_SECONDS: f32 = 1.2;

/// The picture is larger than the seal, which comes down from above it.
const PICTURE: f32 = 140.0;
const SEAL: f32 = 46.0;
const LINE: f32 = 84.0;
const FLOURISH: f32 = 36.0;

/// Which notes the sidebar lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    InProgress,
    Finished,
}

impl Filter {
    pub const ALL: [Filter; 3] = [Filter::All, Filter::InProgress, Filter::Finished];

    fn title(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::InProgress => "In progress",
            Filter::Finished => "Finished",
        }
    }

    /// The sidebar's heading above the notes.
    pub fn heading(self) -> &'static str {
        if self == Filter::All { "Documents" } else { self.title() }
    }

    pub fn command(self) -> &'static str {
        match self {
            Filter::All => "Show All Notes",
            Filter::InProgress => "Show Notes in Progress",
            Filter::Finished => "Show Finished Notes",
        }
    }
}

pub struct Finished {
    /// When each finished draft got its seal.
    sealed: HashMap<String, f64>,
    pub filter: Filter,
    pub menu_open: bool,
    /// The note whose seal just changed stays listed until another one is opened.
    keep: Option<String>,
    /// The draft that was to be finished while it still has placeholders.
    asking: Option<String>,
    /// How far down the seal has come. 1 at rest.
    press: Live<f32>,
    /// Waiting to come down: whether it was drawn, and since when.
    waiting: Option<(Cell<bool>, Option<f64>)>,
}

impl Default for Finished {
    fn default() -> Self {
        Self {
            sealed: HashMap::new(),
            filter: Filter::All,
            menu_open: false,
            keep: None,
            asking: None,
            press: Live::new(1.0),
            waiting: None,
        }
    }
}

fn name(note: &Note) -> String {
    if note.draft_id.is_empty() { format!("note-{}", note.id) } else { note.draft_id.clone() }
}

impl Finished {
    /// What is stored; another window may have pressed or lifted a seal since.
    pub fn load(&mut self, workspace: &Workspace) {
        let Ok(stored) = workspace.states_starting_with(STORED) else { return };
        self.sealed =
            stored.into_iter().filter_map(|(draft, at)| Some((draft, at.parse::<f64>().ok()?))).collect();
    }

    pub fn is_sealed(&self, note: &Note) -> bool {
        self.sealed.contains_key(&name(note))
    }

    /// Another note was opened, or none is.
    pub fn moved_on(&mut self, family: Option<&str>) {
        self.asking = None;
        self.rest();
        if self.keep.as_deref() != family {
            self.keep = None;
        }
    }

    pub fn show(&mut self, filter: Filter) {
        self.filter = filter;
        self.menu_open = false;
        self.keep = None;
    }

    fn rest(&mut self) {
        self.waiting = None;
        self.press.snap(1.0);
    }
}

impl State {
    /// The finished draft of a note's family.
    pub fn sealed_draft(&self, index: usize) -> Option<usize> {
        let family = self.notes.get(index)?.family_key();
        self.family_indices(&family).into_iter().find(|&index| self.finished.is_sealed(&self.notes[index]))
    }

    fn finished_families(&self) -> HashSet<String> {
        self.notes.iter().filter(|note| self.finished.is_sealed(note)).map(Note::family_key).collect()
    }

    /// The notes Home lays out: the latest ones still in progress.
    pub fn home_notes(&self, unborn: Option<usize>) -> Vec<usize> {
        let finished = self.finished_families();
        (0..self.notes.len())
            .filter(|&index| {
                let note = &self.notes[index];
                Some(note.id) != unborn && !finished.contains(&note.family_key())
            })
            .take(3)
            .collect()
    }

    /// The families the sidebar's filter lists, or none when it lists everything.
    pub fn listed_families(&self) -> Option<HashSet<String>> {
        let wanted = match self.finished.filter {
            Filter::All => return None,
            Filter::Finished => true,
            Filter::InProgress => false,
        };
        let finished = self.finished_families();
        Some(
            self.notes
                .iter()
                .map(Note::family_key)
                .filter(|family| finished.contains(family) == wanted || self.finished.keep.as_ref() == Some(family))
                .collect(),
        )
    }

    pub fn write_seal(&mut self, index: usize, at: Option<f64>) {
        let draft = name(&self.notes[index]);
        match at {
            Some(at) => self.finished.sealed.insert(draft.clone(), at),
            None => self.finished.sealed.remove(&draft),
        };
        if let Some(workspace) = &self.workspace {
            let value = at.map(|at| at.to_string()).unwrap_or_default();
            if let Err(error) = workspace.set_state(&format!("{STORED}{draft}"), &value) {
                eprintln!("Matilde: could not keep the seal: {error}");
            }
            self.post_change(Change::Note(draft));
        }
    }
}

pub fn can_finish(note: &Note) -> bool {
    !note.body.text.trim().is_empty()
}

/// What finishing does to the open note right now.
pub fn menu_title(s: &State) -> &'static str {
    if s.notes.get(s.active).is_some_and(|note| s.finished.is_sealed(note)) { REOPEN } else { FINISH }
}

/// Finish the open note, or reopen it.
pub fn toggle(s: &mut State, tx: &mut Tx) {
    s.palette_open = false;
    s.more_menu_open = false;
    if s.screen != Screen::Editor {
        return;
    }
    toggle_note(s, s.active, tx);
}

/// Finish a note, or reopen it. A note that still has placeholders says so first.
pub fn toggle_note(s: &mut State, index: usize, tx: &mut Tx) {
    let Some(note) = s.notes.get(index) else { return };
    if s.finished.is_sealed(note) {
        reopen(s, index);
        return;
    }
    let open = s.screen == Screen::Editor && index == s.active;
    if gaps::gaps_in(&note.body.text).is_empty() {
        seal(s, index, open, tx);
        return;
    }
    let id = note.id;
    if !open {
        s.open_note(index);
        tx.instant();
    }
    // Opening saves, which sorts the notes again; and it does nothing when another window has it.
    let Some(note) = s.notes.get(s.active).filter(|note| note.id == id && s.screen == Screen::Editor) else { return };
    s.finished.asking = Some(name(note));
    tx.animated();
    tx.scroll_center(row_key(note));
}

pub fn reopen(s: &mut State, index: usize) {
    if s.notes.get(index).is_none() {
        return;
    }
    s.finished.keep = Some(s.notes[index].family_key());
    s.finished.rest();
    s.write_seal(index, None);
}

fn seal(s: &mut State, index: usize, open: bool, tx: &mut Tx) {
    // Of several drafts, one is the finished one.
    let family = s.notes[index].family_key();
    for other in s.family_indices(&family) {
        if other != index && s.finished.is_sealed(&s.notes[other]) {
            s.write_seal(other, None);
        }
    }
    // Reopening keeps an empty entry, so finishing a writing again doesn't count twice.
    let first = s.workspace.as_ref().is_some_and(|workspace| {
        s.family_indices(&family)
            .into_iter()
            .all(|other| matches!(workspace.state(&format!("{STORED}{}", name(&s.notes[other]))), Ok(None)))
    });
    s.finished.asking = None;
    s.finished.keep = Some(family);
    s.finished.rest();
    s.write_seal(index, Some(now_seconds()));
    if first {
        s.count_usage(crate::usage::Counted::Finished);
    }
    if !open {
        return;
    }
    if !s.paper_motion.is_still() {
        s.finished.press.snap(0.0);
        s.finished.waiting = Some((Cell::new(false), None));
    }
    // Done writing: the caret leaves the page.
    tx.blur();
    tx.animated();
    tx.scroll_center(row_key(&s.notes[index]));
}

/// Bring the seal down once the page under it has been drawn and come to rest.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    let Some((seen, since)) = s.finished.waiting.as_mut() else { return };
    if since.is_none() && seen.get() {
        *since = Some(now);
    }
    match *since {
        Some(since) if now >= since + PAUSE => {
            s.finished.waiting = None;
            s.finished.press.set(1.0);
        }
        Some(since) => tx.wake_at_key(WAKE, since + PAUSE),
        None => tx.wake_at_key(WAKE, now + 0.008),
    }
}

fn color(dark: bool) -> Color {
    if dark { Color::srgb_u8(188, 78, 62) } else { Color::srgb_u8(180, 56, 42) }
}

fn is_dark(p: Paper) -> bool {
    crate::ribbon::is_dark(p)
}

/// The tiny seal beside a finished note's title.
pub fn mark(p: Paper) -> El {
    el().size(8.0, 8.0).radius(2.2).fill(color(is_dark(p)).alpha(0.9)).rotate(-0.09).label("Finished")
}

fn row_key(note: &Note) -> String {
    format!("finish-{}", note.id)
}

fn finished_on(at: f64, now: DateTime<Local>) -> String {
    let Some(day) = DateTime::from_timestamp(at as i64, 0).map(|day| day.with_timezone(&Local)) else {
        return "Finished".into();
    };
    let format = if day.year() == now.year() { "Finished %B %-d" } else { "Finished %B %-d, %Y" };
    day.format(format).to_string()
}

/// What stands below the last line: the seal, or what is still open before it can come down.
pub fn below(s: &State, note: &Note, p: Paper) -> Option<El> {
    let id = note.id;
    let index = s.active;
    // The empty page below still puts the caret at the end of the writing.
    let foot = |content: El| {
        el().key(row_key(note))
            .w_full()
            .min_h(320.0)
            .cursor(Cursor::Text)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if let Some(note) = s.notes.get_mut(index).filter(|note| note.id == id) {
                    let end = note.body.text.len();
                    note.body.set_selection(end, end);
                    tx.focus(format!("body-{id}"), false);
                }
            })
            .child(content)
    };
    if let Some(at) = s.finished.sealed.get(&name(note)) {
        if let Some((seen, _)) = &s.finished.waiting {
            seen.set(true);
        }
        let when = finished_on(*at, Local::now());
        let line = row()
            .w_full()
            .h(LINE)
            .justify_end()
            .center_y()
            .gap(21.0 - (PICTURE - SEAL) / 2.0)
            .child(flourish(&s.finished.press, id, p))
            .child(text(when.clone()).font(serif(15.0, 400.0, 21.0).italic()).color(p.muted))
            .child(
                el().size(PICTURE, PICTURE)
                    // Its paper margin hangs past the writing, so the red ends on the text's edge.
                    .mr(-(PICTURE - SEAL) / 2.0 + 4.0)
                    .center()
                    .child(stamp(&s.finished.press, id, is_dark(p)).absolute(0.0, 0.0))
                    // Only the seal itself is pressed, not the air around it.
                    .child(
                        el().key(format!("seal-{id}"))
                            .size(SEAL + 6.0, SEAL + 6.0)
                            .cursor(Cursor::Pointer)
                            .role("button")
                            .label(format!("{when}. {REOPEN}"))
                            .help(REOPEN)
                            .on_press(move |s: &mut State, _tx: &mut Tx| reopen(s, index)),
                    ),
            );
        return Some(foot(line));
    }
    let open = (s.finished.asking.as_ref() == Some(&name(note))).then(|| gaps::reminder(&note.body.text)).flatten();
    let open = open?;
    Some(foot(
        row()
            .key("finish-anyway")
            .w_full()
            .h(64.0)
            .center_y()
            .gap(6.0)
            .child(text(open).font(serif(15.0, 400.0, 21.0).italic()).color(p.muted).grow(1.0))
            .child(ui::link_button("Show me", p, |s: &mut State, tx| {
                s.finished.asking = None;
                gaps::take(s, 0, tx);
            }))
            .child(ui::link_button("Finish anyway", p, move |s: &mut State, tx| seal(s, index, true, tx))),
    ))
}

/// A pen stroke that waves from the edge of the writing to the date, drawn just before the seal
/// comes down.
fn flourish(press: &Live<f32>, seed: usize, p: Paper) -> El {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(FLOURISH_WGSL));
    let ink = p.muted.alpha(0.72);
    let uniforms = ShaderUniforms::new()
        .live_f32(press.smooth_with(Curve::linear(PRESS_SECONDS)))
        .f32((seed % 97) as f32)
        .vec4(crate::ink::srgb(ink));
    // The row's gap reaches into the seal's own margin; this one leaves a breath before the date.
    el().key(format!("flourish-{seed}"))
        .grow(1.0)
        .min_w(0.0)
        .h(FLOURISH)
        .mr(7.0 + (PICTURE - SEAL) / 2.0 - 21.0)
        .inert()
        .shader(ElementShader::new((*SPEC).clone()).uniforms(uniforms))
}

const FLOURISH_WGSL: &str = r#"
// How far the pen is from the middle, by the distance left to the date.
fn wave(x: f32, width: f32, seed: f32) -> f32 {
    let along = x / width;
    // It starts almost still, swells, and settles again to meet the words.
    let swell = smoothstep(0.0, 0.22, along) * smoothstep(0.0, 74.0, width - x);
    let turn = (width - x) / 12.5 + 0.7 * sin(x / 71.0 + seed) + 0.35 * sin(x / 37.0 + seed * 1.7);
    return swell * (7.4 + 1.8 * sin(x / 53.0 + seed * 2.3)) * sin(turn) + 1.6 * sin(x / 96.0 + seed) * smoothstep(0.0, 60.0, width - x);
}

@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let t = clamp(rune_param(0u), 0.0, 1.0);
    let seed = rune_param(1u);
    let ink = vec4<f32>(rune_param(2u), rune_param(3u), rune_param(4u), rune_param(5u));
    let size = u_rune.size;
    if (t <= 0.0 || size.x < 24.0) { return vec4<f32>(0.0); }
    let at = in.uv * size;
    let y = at.y - size.y * 0.5 - 1.0;

    // Across a stroke this thin, the slope gives the true distance to it.
    let here = wave(at.x, size.x, seed);
    let slope = wave(at.x + 0.5, size.x, seed) - wave(at.x - 0.5, size.x, seed);
    let away = abs(y - here) / sqrt(1.0 + slope * slope);

    // A pen presses harder on the way down and lifts at both ends.
    let ends = smoothstep(0.0, 46.0, at.x) * (0.55 + 0.45 * smoothstep(0.0, 30.0, size.x - at.x));
    let half_width = mix(0.28, 0.62 + 0.26 * clamp(slope, -1.0, 1.0), ends);
    let line = clamp(half_width + 0.5 - away, 0.0, 1.0);

    let gone = clamp(t / 0.42, 0.0, 1.0);
    let pen = (1.0 - (1.0 - gone) * (1.0 - gone)) * (size.x + 12.0);
    let drawn = 1.0 - smoothstep(pen - 12.0, pen, at.x);
    let alpha = line * drawn * ink.a;
    if (alpha <= 0.002) { return vec4<f32>(0.0); }
    return rune_from_srgb(vec4<f32>(ink.rgb, alpha));
}
"#;

/// The seal: an M cut into a red square, pressed a little unevenly.
fn stamp(press: &Live<f32>, seed: usize, dark: bool) -> El {
    static SPEC: LazyLock<ShaderSpec> = LazyLock::new(|| ShaderSpec::new(SEAL_WGSL));
    let red = color(dark);
    let paper = if dark { Color::srgb_u8(33, 34, 34) } else { Color::srgb_u8(249, 246, 239) };
    let uniforms = ShaderUniforms::new()
        .live_f32(press.smooth_with(Curve::linear(PRESS_SECONDS)))
        .f32(if dark { 1.0 } else { 0.0 })
        .f32((seed % 97) as f32);
    el().size(PICTURE, PICTURE)
        .center()
        .inert()
        .shader(ElementShader::new((*SPEC).clone()).uniforms(uniforms))
        .child(
            el().size(SEAL, SEAL)
                .radius(8.0)
                .fill(red)
                .center()
                .child(
                    el().size(SEAL - 7.0, SEAL - 7.0)
                        .radius(5.5)
                        .border(1.2, paper.alpha(0.85))
                        .center()
                        // A capital sits high in its line.
                        .pt(5.0)
                        .child(text("M").font(serif(29.0, 600.0, 30.0)).color(paper)),
                ),
        )
}

const SEAL_WGSL: &str = r#"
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
    let dark = rune_param(1u);
    let seed = rune_param(2u);
    let size = u_rune.size;
    let at = in.uv * size - size * 0.5;

    // It is held above the page for a moment, comes down hard, is leaned on, and let go slowly.
    let held = smoothstep(0.0, 0.26, t);
    let fall = clamp((t - 0.28) / 0.14, 0.0, 1.0);
    let down = fall * fall * fall;
    let landed = step(1.0, fall);
    let lean_on = smoothstep(0.42, 0.50, t) * (1.0 - smoothstep(0.66, 0.90, t));
    let scale = mix(mix(1.46, 1.58, held), 1.0, down) * (1.0 - 0.075 * lean_on);

    let a = -0.075 + 0.03 * sin(seed * 2.4);
    let turned = vec2<f32>(cos(a) * at.x + sin(a) * at.y, cos(a) * at.y - sin(a) * at.x);
    var p = turned / scale;
    // Ink creeps along the paper's fibres, so no edge is quite straight.
    let creep = vec2<f32>(noise(p * 0.55 + seed), noise(p * 0.55 + seed + 31.0)) - 0.5;
    p += creep * 1.3;
    let c = rune_sample_srgb(p / size + 0.5);

    // Some of the paper stays bare: grain all over, and a corner that was pressed less.
    let grain = noise(p * 1.9 + seed * 3.0) * 0.6 + noise(p * 0.8 + seed) * 0.4;
    let lean = clamp(0.5 + dot(p, vec2<f32>(0.70, -0.55)) / 52.0, 0.0, 1.0);
    let bare = smoothstep(0.60 - 0.13 * lean, 0.86, grain);
    let cover = mix(0.95, 1.0 - 0.62 * bare - 0.10 * lean, landed);

    // Wet ink is darker, and dries while the stamp lifts.
    let wet = landed * (1.0 - smoothstep(0.64, 1.0, t));
    let ink = c.rgb * (1.0 - 0.24 * wet);
    let seen = smoothstep(0.0, 0.16, t) * mix(0.88, 1.0, down);
    let alpha = c.a * cover * seen;

    // Its shadow draws in under it.
    let lift = 1.0 - down;
    let q = abs(turned / scale - vec2<f32>(-3.5, 8.0) * lift) - vec2<f32>(16.0);
    let edge = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - 7.0;
    let cast = (1.0 - smoothstep(-8.0 * lift, 3.0 + 12.0 * lift, edge)) * lift * smoothstep(0.0, 0.2, t)
        * mix(0.17, 0.40, dark);
    // The paper gives around it while it is leaned on.
    let dent = (1.0 - smoothstep(0.0, 9.0, edge)) * lean_on * mix(0.15, 0.36, dark);
    let shade = max(cast, dent);

    let out_a = alpha + shade * (1.0 - alpha);
    if (out_a <= 0.001) { return vec4<f32>(0.0); }
    return rune_from_srgb(vec4<f32>(ink * alpha / out_a, out_a));
}
"#;

/// The quiet button beside "Documents".
pub fn filter_button(s: &State, p: Paper) -> El {
    let on = s.finished.filter != Filter::All || s.finished.menu_open;
    crate::quiet_icon_button(
        &icons::FILTER,
        "Filter Notes",
        if on { p.accent } else { p.muted },
        s.finished.menu_open,
        p,
        |s, _tx| {
            s.sidebar_context_menu = None;
            s.library.folder_menu = None;
            s.finished.menu_open = !s.finished.menu_open;
        },
    )
    .size(24.0, 24.0)
    .key(FILTER_BUTTON)
}

pub fn filter_menu(s: &State, cx: &Cx<State>, p: Paper) -> Option<El> {
    if !s.finished.menu_open {
        return None;
    }
    let button = cx.layout(FILTER_BUTTON)?;
    let finished = s.finished_families().len();
    let all = s.notes.iter().map(Note::family_key).collect::<HashSet<_>>().len();
    let mut card = ui::popover_card(176.0, p).key("filter-menu").on_press(|_s: &mut State, _tx: &mut Tx| {});
    for filter in Filter::ALL {
        let count = match filter {
            Filter::All => all,
            Filter::InProgress => all - finished,
            Filter::Finished => finished,
        };
        let chosen = filter == s.finished.filter;
        let tick = el().size(14.0, 14.0).center().children(chosen.then(|| icon(&icons::CHECK, 13.0).color(p.accent)));
        card = card.child(
            ui::menu_row_base(Some(tick), filter.title(), &count.to_string(), false, false, p)
                .key(format!("filter-{filter:?}"))
                .role("button")
                .label(filter.title())
                .on_press(move |s: &mut State| s.finished.show(filter)),
        );
    }
    Some(
        ui::floating(el())
            .key("filter-backdrop")
            .w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .on_press(|s: &mut State, _tx: &mut Tx| s.finished.menu_open = false)
            .child(
                card.anchored_rect(button, Side::Bottom, Align::Start, 4.0).anchored_in("root").anchored_margin(8.0),
            ),
    )
}

fn finished_in(s: &State, year: i32) -> usize {
    let in_year = |at: &f64| {
        DateTime::from_timestamp(*at as i64, 0).is_some_and(|day| day.with_timezone(&Local).year() == year)
    };
    s.notes.iter().filter(|note| s.finished.sealed.get(&name(note)).is_some_and(in_year)).count()
}

/// The quiet line on Home; pressing it lists the finished notes. Nothing before the first one.
pub fn this_year(s: &State, p: Paper) -> Option<El> {
    let count = finished_in(s, Local::now().year());
    (count > 0).then(|| {
        row()
            .key("home-finished")
            .center_y()
            .gap(8.0)
            .px(10.0)
            .py(5.0)
            .radius(999.0)
            .hover(p.ink.alpha(0.05))
            .cursor(Cursor::Pointer)
            .role("button")
            .on_press(|s: &mut State, _tx: &mut Tx| {
                s.sidebar_open = true;
                s.finished.show(Filter::Finished);
            })
            .child(mark(p))
            .child(text(format!("{count} finished this year")).font(ui_font(12.5, 400.0)).color(p.muted))
    })
}

/// What the sidebar says when a filter leaves nothing to list.
pub fn nothing_listed(s: &State, p: Paper) -> Option<El> {
    let words = match s.finished.filter {
        Filter::All => return None,
        Filter::Finished => "Nothing finished yet",
        Filter::InProgress => "Nothing in progress",
    };
    s.listed_families()?.is_empty().then(|| {
        text(words).font(ui_font(12.0, 400.0)).color(p.muted.alpha(0.8)).px(8.0).py(6.0)
    })
}

/// For pictures: a finished essay among others in progress.
pub fn scene(dark: bool, filter: Filter) -> State {
    let mut s = crate::long_sidebar_scene(dark);
    s.notes.truncate(9);
    s.notes[0].title = rune::TextEdit::new("Winter in Berlin");
    s.notes[0].body = crate::model::body_edit(
        "Nobody moves to Berlin for the winter. You arrive in June, when the canals are full of swimmers and the light refuses to leave, and you assume this is what it will always be like.\n\nThen the first cold morning comes, and the city shows you its other face. The light goes at four, the trams glow, and nobody is performing summer for you.\n\nI know how this one ends: with the windows open, and the whole house listening to the same song.",
    );
    let now = now_seconds();
    for index in [0, 3, 6] {
        let draft = name(&s.notes[index]);
        s.finished.sealed.insert(draft, now - index as f64 * 86_400.0);
    }
    s.finished.filter = filter;
    s
}

/// For pictures: Home, with the finished notes set aside.
pub fn home_scene(dark: bool) -> State {
    let mut s = scene(dark, Filter::All);
    s.screen = Screen::Home;
    s
}

/// For pictures: finishing a note that still has placeholders.
pub fn asking_scene(dark: bool) -> State {
    let mut s = crate::placeholders_scene(dark);
    s.notes[0].body = crate::model::body_edit(
        "Then comes [TK the morning the heating broke], and the city shows you its other face. The light goes at four, the trams glow, and nobody is performing summer for you.\n\nMy grandmother used to say that you only know a street once you have walked it [TK].",
    );
    s.finished.asking = Some(name(&s.notes[0]));
    s
}

/// For pictures: the seal on its way down.
pub fn pressing_scene(dark: bool, at: f32) -> State {
    let s = scene(dark, Filter::All);
    s.finished.press.snap(at);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use rune::{Env, Runtime};

    fn frames(runtime: &mut Runtime<State>, count: usize) {
        for _ in 0..count {
            runtime.frame(1.0 / 60.0);
        }
    }

    fn opened(root: &std::path::Path, store: &std::path::Path) -> State {
        let mut state = State::loaded(Workspace::open(root, store).unwrap()).unwrap();
        state.active = state.notes.iter().position(|note| note.title.text == "Essay").unwrap();
        state.screen = Screen::Editor;
        state
    }

    fn folder() -> (tempfile::TempDir, tempfile::TempDir) {
        let (root, store) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(root.path().join("Letters")).unwrap();
        std::fs::write(root.path().join("Essay.md"), "Written to the end.").unwrap();
        std::fs::write(root.path().join("Draft.md"), "Then came [TK the storm].").unwrap();
        std::fs::write(root.path().join("Letters/Mira.md"), "Dear Mira").unwrap();
        (root, store)
    }

    fn titles(s: &State) -> Vec<String> {
        let mut titles: Vec<String> = s
            .sidebar_folders()
            .iter()
            .flat_map(|folder| s.families_in_folder(folder))
            .map(|(index, _)| s.notes[index].title.text.to_string())
            .collect();
        titles.sort();
        titles
    }

    #[test]
    fn a_seal_is_pressed_kept_outside_the_file_and_lifted_again() {
        let (root, store) = folder();
        let mut runtime = Runtime::new(opened(root.path(), store.path()), crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        runtime.poll = Some(crate::model::poll_state);
        frames(&mut runtime, 10);
        runtime.update(toggle);
        frames(&mut runtime, 120);
        let s = &runtime.state;
        assert_eq!(menu_title(s), REOPEN);
        assert!(s.finished.waiting.is_none());
        assert_eq!(s.finished.press.get(), 1.0);
        let id = s.notes[s.active].id;
        let seal = runtime.presented(&format!("seal-{id}")).expect("the seal is on the page").0;
        let body = runtime.presented(&format!("body-{id}")).unwrap().0;
        assert!(seal[1] > body[1] && seal[1] < body[1] + 120.0, "just below the last line: {seal:?} {body:?}");
        assert_eq!(std::fs::read_to_string(root.path().join("Essay.md")).unwrap(), "Written to the end.");

        let again = opened(root.path(), store.path());
        assert!(again.finished.is_sealed(&again.notes[again.active]), "it is there after a restart");

        let (x, y) = (seal[0] + seal[2] / 2.0, seal[1] + seal[3] / 2.0);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        frames(&mut runtime, 4);
        runtime.pointer_up(x, y);
        frames(&mut runtime, 20);
        assert_eq!(menu_title(&runtime.state), FINISH);
        let again = opened(root.path(), store.path());
        assert!(!again.finished.is_sealed(&again.notes[again.active]));
    }

    #[test]
    fn a_writing_counts_as_finished_once() {
        let (root, store) = folder();
        let mut state = opened(root.path(), store.path());
        state.prefs_path = Some(store.path().join(crate::prefs::PREFERENCES_FILE));
        state.share_usage(true);
        let mut runtime = Runtime::new(state, crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        for _ in 0..3 {
            runtime.update(toggle);
        }
        assert_eq!(menu_title(&runtime.state), REOPEN);
        let kept = std::fs::read(store.path().join(crate::usage::USAGE_FILE)).unwrap();
        let kept: serde_json::Value = serde_json::from_slice(&kept).unwrap();
        assert_eq!(kept["notes"]["finished"], 1);
        assert_eq!(kept["notes"]["created"], 0);
    }

    #[test]
    fn open_placeholders_are_mentioned_before_the_seal() {
        let (root, store) = folder();
        let mut runtime = Runtime::new(opened(root.path(), store.path()), crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        frames(&mut runtime, 10);
        let draft = runtime.state.notes.iter().position(|note| note.title.text == "Draft").unwrap();
        runtime.update(move |s, tx| toggle_note(s, draft, tx));
        frames(&mut runtime, 40);
        assert_eq!(runtime.state.notes[runtime.state.active].title.text, "Draft");
        assert_eq!(menu_title(&runtime.state), FINISH);
        let sure = runtime.find_by_role_in("finish-anyway", "button", "Finish anyway").unwrap().rect;
        let (x, y) = (sure[0] + sure[2] / 2.0, sure[1] + sure[3] / 2.0);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        frames(&mut runtime, 4);
        runtime.pointer_up(x, y);
        frames(&mut runtime, 80);
        assert_eq!(menu_title(&runtime.state), REOPEN);
        assert!(runtime.presented("finish-anyway").is_none());
    }

    #[test]
    fn the_sidebar_lists_what_is_finished_or_in_progress() {
        let (root, store) = folder();
        let mut runtime = Runtime::new(opened(root.path(), store.path()), crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        frames(&mut runtime, 4);
        let everything = titles(&runtime.state);
        assert!(everything.len() >= 3);
        runtime.update(|s, _tx| s.finished.show(Filter::Finished));
        assert!(titles(&runtime.state).is_empty());
        assert_eq!(runtime.state.sidebar_folders(), [""], "folders with nothing to list step aside");
        runtime.update(toggle);
        assert_eq!(titles(&runtime.state), ["Essay"]);

        runtime.update(|s, _tx| s.finished.show(Filter::InProgress));
        assert!(!titles(&runtime.state).contains(&"Essay".to_string()));
        assert!(runtime.state.sidebar_folders().contains(&"Letters".to_string()));
        // Reopened and finished again while this list shows, the open note stays until you move on.
        runtime.update(toggle);
        runtime.update(toggle);
        assert!(titles(&runtime.state).contains(&"Essay".to_string()));
        let other = runtime.state.notes.iter().position(|note| note.title.text == "Mira").unwrap();
        runtime.update(move |s, _tx| s.open_note(other));
        assert!(!titles(&runtime.state).contains(&"Essay".to_string()));

        // A new note is never hidden from the list it was made in.
        runtime.update(|s, _tx| s.finished.show(Filter::Finished));
        runtime.update(|s, tx| s.create_note(tx));
        assert_eq!(runtime.state.finished.filter, Filter::All);
    }

    #[test]
    fn one_draft_of_a_note_is_the_finished_one() {
        let (root, store) = folder();
        let mut runtime = Runtime::new(opened(root.path(), store.path()), crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        frames(&mut runtime, 4);
        runtime.update(toggle);
        runtime.update(|s, _tx| {
            s.branch_active();
        });
        let s = &runtime.state;
        assert_eq!(menu_title(s), FINISH, "a new draft starts without the seal");
        assert!(s.sealed_draft(s.active).is_some_and(|sealed| sealed != s.active));
        runtime.update(toggle);
        let s = &runtime.state;
        assert_eq!(s.sealed_draft(s.active), Some(s.active));
        assert_eq!(s.notes.iter().filter(|note| s.finished.is_sealed(note)).count(), 1);
    }

    #[test]
    fn home_lays_out_what_is_in_progress_and_counts_the_rest() {
        let (root, store) = folder();
        let mut runtime = Runtime::new(opened(root.path(), store.path()), crate::view, (1240.0, 820.0), Env::new(true, 1.0));
        frames(&mut runtime, 4);
        let id = runtime.state.notes[runtime.state.active].id;
        runtime.update(|s, _tx| s.go_home());
        frames(&mut runtime, 40);
        assert!(runtime.presented(&format!("card-{id}")).is_some());
        assert!(runtime.presented("home-finished").is_none(), "nothing to count yet");

        let essay = runtime.state.notes.iter().position(|note| note.id == id).unwrap();
        runtime.update(move |s, tx| toggle_note(s, essay, tx));
        frames(&mut runtime, 40);
        assert!(runtime.presented(&format!("card-{id}")).is_none());
        let year = Local::now().year();
        assert_eq!((finished_in(&runtime.state, year), finished_in(&runtime.state, year + 1)), (1, 0));
        let line = runtime.presented("home-finished").unwrap().0;
        let (x, y) = (line[0] + line[2] / 2.0, line[1] + line[3] / 2.0);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        frames(&mut runtime, 2);
        runtime.pointer_up(x, y);
        frames(&mut runtime, 4);
        assert_eq!(titles(&runtime.state), ["Essay"]);
    }

    #[test]
    fn the_date_names_the_year_once_it_has_passed() {
        let day = |year, month| Local.with_ymd_and_hms(year, month, 3, 12, 0, 0).unwrap();
        assert_eq!(finished_on(day(2026, 12).timestamp() as f64, day(2026, 12)), "Finished December 3");
        assert_eq!(finished_on(day(2026, 12).timestamp() as f64, day(2027, 1)), "Finished December 3, 2026");
    }
}

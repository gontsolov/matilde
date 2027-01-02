//! Anonymous usage counts, for people who said yes: at most one tiny report for each UTC day on
//! which Matilde was used. What it can say is all in Report, and the server refuses anything
//! else (server/src/usage/validate.ts). No text, titles, file names, email, time of day or ID.
//!
//! The day's first use sends the report, so the notes counted in it are those of the last day
//! Matilde was used before. Whether it is the first report of a week or month is worked out here,
//! which is what lets the server count people without recognising anyone.
//!
//! rune-usage.json beside the preferences keeps the little this needs. Before a yes it holds only
//! the day Matilde was first opened, which never leaves the device.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate, Utc};
use rune::{Align, El, col, row, text};
use serde::{Deserialize, Serialize};

use crate::model::{Screen, State};
use crate::sync::settings::PRODUCTION_SERVER;
use crate::theme::{Paper, ui_font};
use crate::ui;
use crate::windows::Change;

pub const USAGE_FILE: &str = "rune-usage.json";
/// "since" for someone who was already here before Matilde kept the day.
const BEFORE: &str = "before";
/// The server takes reports up to 14 days old.
const KEEP_DAYS: i64 = 13;
/// Notes counted longer ago than this are let go.
const NOTES_DAYS: i64 = 60;
const MOST_NOTES: u32 = 200;
const RETRY: Duration = Duration::from_secs(60 * 60);

const ASK: &str = "Share anonymous usage once a day? That Matilde was opened, how many notes you started and finished, and basics like its version. Never your writing or who you are.";
pub const SETTING: &str = "Anonymous usage";
pub const SETTING_BODY: &str = "At most once a day: that Matilde was used, how many notes you started and finished, roughly how long you\u{2019}ve had it, its version and your system.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notes {
    day: String,
    created: u32,
    finished: u32,
}

/// Everything that is ever sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    app: String,
    day: String,
    first_of_week: bool,
    first_of_month: bool,
    age: String,
    version: String,
    system: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<Notes>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counted {
    Created,
    Finished,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    /// The day Matilde was first opened here, or "before".
    since: String,
    /// The last day there is a report for.
    last: Option<String>,
    /// Counted on that day so far.
    notes: Option<Notes>,
    waiting: VecDeque<Report>,
    sent: Option<Report>,
}

/// What a window remembers, so a key press costs nothing.
#[derive(Default)]
pub struct Usage {
    launched: bool,
    seen: Option<NaiveDate>,
    next_try: Option<Instant>,
    /// The last report that went out, for Settings.
    sent: Option<Report>,
}

fn day(value: &str) -> Option<NaiveDate> {
    value.parse().ok()
}

fn today() -> NaiveDate {
    Utc::now().date_naive()
}

fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        serde_json::from_str::<serde_json::Value>(include_str!("../Config/release.json"))
            .ok()
            .and_then(|release| release["version"].as_str().map(str::to_string))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    })
}

/// The version people know this app by. Cargo's own stays at 0.1.0.
pub fn app_version() -> &'static str {
    version()
}

fn system_named(mac_version: Option<&str>) -> String {
    if cfg!(windows) {
        return "windows".into();
    }
    let major = mac_version.and_then(|version| version.trim().split('.').next()?.parse::<u8>().ok());
    match major.filter(|major| (1..100).contains(major)) {
        Some(major) => format!("macos {major}"),
        None => "macos".into(),
    }
}

fn system() -> &'static str {
    static SYSTEM: OnceLock<String> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        let version = (!cfg!(windows))
            .then(|| std::process::Command::new("sw_vers").arg("-productVersion").output().ok())
            .flatten()
            .and_then(|output| String::from_utf8(output.stdout).ok());
        system_named(version.as_deref())
    })
}

impl Book {
    /// A day on which Matilde is used. The first time on a day, its report is made.
    fn used(&mut self, today: NaiveDate, system: &str) {
        self.waiting.retain(|report| {
            day(&report.day).is_some_and(|day| (-1..=KEEP_DAYS).contains(&(today - day).num_days()))
        });
        // A day well ahead of now comes from a clock that was wrong.
        let last = self.last.as_deref().and_then(day).filter(|last| (*last - today).num_days() <= 1);
        if last.is_some_and(|last| last >= today) {
            return;
        }
        let notes = self.notes.take().filter(|notes| {
            notes.created + notes.finished > 0
                && day(&notes.day).is_some_and(|day| (1..=NOTES_DAYS).contains(&(today - day).num_days()))
        });
        self.waiting.push_back(Report {
            app: "beta".into(),
            day: today.to_string(),
            first_of_week: last.is_none_or(|last| last.iso_week() != today.iso_week()),
            first_of_month: last.is_none_or(|last| (last.year(), last.month()) != (today.year(), today.month())),
            age: self.age(today, last.is_none()).into(),
            version: version().into(),
            system: system.into(),
            notes,
        });
        self.last = Some(today.to_string());
    }

    fn age(&self, today: NaiveDate, first: bool) -> &'static str {
        let Some(since) = day(&self.since) else { return BEFORE };
        match (today - since).num_days() {
            ..7 if first => "new",
            ..7 => "days",
            7..30 => "weeks",
            _ => "months",
        }
    }

    fn count(&mut self, what: Counted, today: NaiveDate) {
        let today = today.to_string();
        let notes = match self.notes.take() {
            Some(notes) if notes.day == today => notes,
            _ => Notes { day: today, created: 0, finished: 0 },
        };
        let notes = self.notes.insert(notes);
        let counter = match what {
            Counted::Created => &mut notes.created,
            Counted::Finished => &mut notes.finished,
        };
        *counter = (*counter + 1).min(MOST_NOTES);
    }

    /// Nothing counted so far goes out any more.
    fn stop(&mut self) {
        self.notes = None;
        self.waiting.clear();
    }
}

/// Every window and the sending thread share the one file.
static FILE: Mutex<()> = Mutex::new(());

fn read(path: &Path) -> Book {
    fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn with_book<T>(path: &Path, change: impl FnOnce(&mut Book) -> T) -> T {
    let _guard = FILE.lock().unwrap_or_else(PoisonError::into_inner);
    let before = read(path);
    let mut book = before.clone();
    let result = change(&mut book);
    if book != before {
        let temporary = path.with_extension("json.tmp");
        let written = serde_json::to_vec_pretty(&book)
            .map_err(std::io::Error::other)
            .and_then(|bytes| fs::write(&temporary, bytes))
            .and_then(|()| fs::rename(&temporary, path));
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            eprintln!("Matilde: could not keep the usage counts: {error}");
        }
    }
    result
}

/// Keep the day of the first launch, on this device only.
pub fn note_first_launch(store: &Path, was_here_before: bool) {
    let path = store.join(USAGE_FILE);
    if path.exists() || fs::create_dir_all(store).is_err() {
        return;
    }
    with_book(&path, |book| {
        book.since = if was_here_before { BEFORE.into() } else { today().to_string() };
    });
}

// ---------------------------------------------------------------------------
// Sending
// ---------------------------------------------------------------------------

/// Only the app people install reports; tests, cargo run and pictures never do.
fn sends() -> bool {
    !cfg!(any(test, feature = "tooling"))
        && (crate::updates::bundled() || cfg!(all(windows, not(debug_assertions))))
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Counted,
    /// The server will never take this one.
    Refused,
    Later,
}

fn post(server: &str, report: &Report) -> Answer {
    let Ok(body) = serde_json::to_string(report) else { return Answer::Refused };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).redirects(0).build();
    match agent.post(&format!("{server}/usage")).set("Content-Type", "application/json").send_string(&body) {
        Ok(response) if (200..300).contains(&response.status()) => Answer::Counted,
        Err(ureq::Error::Status(400 | 413, _)) => Answer::Refused,
        _ => Answer::Later,
    }
}

/// Send what is waiting, oldest first, until it is all gone or the server can't be reached.
fn send_waiting(path: &Path, server: &str) {
    while let Some(report) = with_book(path, |book| book.waiting.front().cloned()) {
        let answer = post(server, &report);
        if answer == Answer::Later {
            return;
        }
        with_book(path, |book| {
            // Switched off meanwhile, it is already gone.
            book.waiting.retain(|waiting| *waiting != report);
            if answer == Answer::Counted {
                book.sent = Some(report);
            }
        });
    }
}

fn send_in_background(path: PathBuf) {
    static SENDING: AtomicBool = AtomicBool::new(false);
    if !sends() || SENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        send_waiting(&path, PRODUCTION_SERVER);
        SENDING.store(false, Ordering::SeqCst);
    });
}

// ---------------------------------------------------------------------------
// The app
// ---------------------------------------------------------------------------

impl State {
    fn usage_path(&self) -> Option<PathBuf> {
        self.prefs_path.as_ref().map(|_| self.store_base().join(USAGE_FILE))
    }

    fn usage_shared(&self) -> Option<PathBuf> {
        (self.prefs.share_usage == Some(true)).then(|| self.usage_path()).flatten()
    }

    /// Matilde is being used right now.
    pub fn used(&mut self) {
        let Some(path) = self.usage_shared() else { return };
        let today = today();
        let now = Instant::now();
        if self.usage.seen == Some(today) && self.usage.next_try.is_some_and(|at| now < at) {
            return;
        }
        self.usage.seen = Some(today);
        self.usage.next_try = Some(now + RETRY);
        let waiting = with_book(&path, |book| {
            book.used(today, system());
            !book.waiting.is_empty()
        });
        if waiting {
            send_in_background(path);
        }
    }

    pub fn used_at_launch(&mut self) {
        if !self.usage.launched {
            self.usage.launched = true;
            self.used();
        }
    }

    pub fn count_usage(&mut self, what: Counted) {
        // The report of a new day takes the last one's counts with it first.
        self.used();
        if let Some(path) = self.usage_shared() {
            with_book(&path, |book| book.count(what, today()));
        }
    }

    /// The answer to the question on Home, or the switch in Settings.
    pub fn share_usage(&mut self, yes: bool) {
        if self.prefs.share_usage == Some(yes) {
            return;
        }
        self.prefs.share_usage = Some(yes);
        self.save_prefs();
        self.post_change(Change::Preferences(self.prefs.clone()));
        if yes {
            self.usage.seen = None;
            self.used();
        } else if let Some(path) = self.usage_path() {
            with_book(&path, Book::stop);
        }
    }

    pub fn load_sent_usage(&mut self) {
        self.usage.sent = self.usage_path().and_then(|path| with_book(&path, |book| book.sent.clone()));
    }

    fn asks_about_usage(&self) -> bool {
        self.prefs.share_usage.is_none()
            && self.prefs_path.is_some()
            && self.screen == Screen::Home
    }
}

/// One question on Home, until it is answered either way.
pub fn ask(s: &State, p: Paper) -> Option<El> {
    if !s.asks_about_usage() {
        return None;
    }
    Some(
        col()
            .key("usage-ask")
            .max_w(430.0)
            .center()
            .gap(10.0)
            .pt(10.0)
            .child(
                text(ASK)
                    .font(ui_font(12.5, 400.0))
                    .color(p.muted)
                    .max_w(430.0)
                    .wrap()
                    .align(Align::Center),
            )
            .child(
                row()
                    .gap(ui::SPACE_SM)
                    .child(ui::row_button("Share", p, |s, _tx| s.share_usage(true)).key("usage-yes"))
                    .child(ui::row_button("No thanks", p, |s, _tx| s.share_usage(false)).key("usage-no")),
            ),
    )
}

fn notes_in_words(count: u32) -> String {
    if count == 1 { "1 note".into() } else { format!("{count} notes") }
}

/// The last report, all of it, as a sentence.
fn in_words(report: &Report) -> String {
    let date = |value: &str| day(value).map(|day| day.format("%B %-d").to_string()).unwrap_or_default();
    let first = match (report.first_of_week, report.first_of_month) {
        (true, true) => ", for the first time this week and month",
        (true, false) => ", for the first time this week",
        (false, true) => ", for the first time this month",
        (false, false) => "",
    };
    let age = match report.age.as_str() {
        "new" => "new here",
        "days" => "here for days",
        "weeks" => "here for weeks",
        "months" => "here for months",
        _ => "here since before counting began",
    };
    let system = report.system.replace("macos", "macOS").replace("windows", "Windows");
    let notes = report.notes.as_ref().map_or(String::new(), |notes| {
        format!(" On {}: {} started, {} finished.", date(&notes.day), notes_in_words(notes.created), notes.finished)
    });
    format!(
        "Last report: used on {}{first}; {age}; Matilde Beta {} on {system}.{notes}",
        date(&report.day),
        report.version,
    )
}

/// The last report word for word, while sharing is on.
pub fn last_report(s: &State) -> Option<String> {
    s.usage.sent.as_ref().filter(|_| s.prefs.share_usage == Some(true)).map(in_words)
}

/// For pictures: Home asking, or Settings after a yes.
pub fn scene(dark: bool, settings: bool) -> State {
    let mut s = State::default();
    s.theme_override = Some(dark);
    s.screen = Screen::Home;
    s.prefs_path = Some(std::env::temp_dir().join("matilde-usage-scene").join(crate::prefs::PREFERENCES_FILE));
    if settings {
        s.prefs.share_usage = Some(true);
        s.open_settings();
        s.usage.sent = Some(Report {
            app: "beta".into(),
            day: "2027-01-02".into(),
            first_of_week: false,
            first_of_month: true,
            age: "weeks".into(),
            version: version().into(),
            system: "macos 15".into(),
            notes: Some(Notes { day: "2026-12-31".into(), created: 3, finished: 1 }),
        });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use tempfile::{TempDir, tempdir};

    fn on(value: &str) -> NaiveDate {
        day(value).unwrap()
    }

    fn home() -> (TempDir, TempDir, State) {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let mut s = State::loaded(Workspace::open(root.path(), store.path()).unwrap()).unwrap();
        s.screen = Screen::Home;
        s.prefs_path = Some(store.path().join(crate::prefs::PREFERENCES_FILE));
        (root, store, s)
    }

    fn book(s: &State) -> Book {
        read(&s.usage_path().unwrap())
    }

    #[test]
    fn one_report_a_day_that_knows_its_week_and_month() {
        let mut book = Book { since: "2026-12-30".into(), ..Book::default() };
        for day in ["2026-12-30", "2026-12-30", "2026-12-31", "2027-01-01", "2027-01-04", "2027-02-01"] {
            book.used(on(day), "macos 15");
        }
        // February's report pushes out what is too old to be taken.
        assert_eq!(book.waiting.len(), 1);
        assert_eq!(book.waiting[0].age, "months");

        let mut book = Book { since: "2026-12-30".into(), ..Book::default() };
        let mut seen = Vec::new();
        for day in ["2026-12-30", "2026-12-30", "2026-12-31", "2027-01-01", "2027-01-04", "2027-01-06"] {
            book.used(on(day), "macos 15");
            seen.extend(book.waiting.drain(..).map(|r| (r.day, r.first_of_week, r.first_of_month, r.age)));
        }
        let want = [
            ("2026-12-30", true, true, "new"),
            ("2026-12-31", false, false, "days"),
            ("2027-01-01", false, true, "days"),
            ("2027-01-04", true, false, "days"),
            ("2027-01-06", false, false, "weeks"),
        ];
        let want: Vec<_> = want.into_iter().map(|(d, w, m, a)| (d.to_string(), w, m, a.to_string())).collect();
        assert_eq!(seen, want);
    }

    #[test]
    fn counts_travel_with_the_next_day_and_old_ones_are_let_go() {
        let mut book = Book { since: BEFORE.into(), ..Book::default() };
        book.used(on("2027-01-02"), "windows");
        assert_eq!(book.waiting[0].notes, None);
        assert_eq!(book.waiting[0].age, BEFORE);
        book.count(Counted::Created, on("2027-01-02"));
        book.count(Counted::Created, on("2027-01-02"));
        book.count(Counted::Finished, on("2027-01-02"));
        book.used(on("2027-01-05"), "windows");
        assert_eq!(book.waiting[1].notes, Some(Notes { day: "2027-01-02".into(), created: 2, finished: 1 }));
        book.count(Counted::Created, on("2027-01-05"));
        book.used(on("2027-06-01"), "windows");
        assert_eq!(book.waiting.len(), 1);
        assert_eq!(book.waiting[0].notes, None);
    }

    #[test]
    fn a_clock_that_was_wrong_does_not_silence_it() {
        let mut book = Book { since: BEFORE.into(), last: Some("2031-01-01".into()), ..Book::default() };
        book.used(on("2027-01-02"), "macos 15");
        assert_eq!(book.waiting.len(), 1);
        // Yesterday again, after crossing a border of days, is not another day.
        book.used(on("2027-01-01"), "macos 15");
        assert_eq!(book.waiting.len(), 1);
    }

    #[test]
    fn the_report_holds_exactly_what_the_server_takes() {
        let mut book = Book { since: "2026-12-01".into(), ..Book::default() };
        book.used(on("2027-01-01"), "macos 15");
        book.count(Counted::Finished, on("2027-01-01"));
        book.used(on("2027-01-02"), "macos 15");
        let json = serde_json::to_value(&book.waiting[1]).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "app": "beta", "day": "2027-01-02", "firstOfWeek": false, "firstOfMonth": false,
                "age": "months", "version": version(), "system": "macos 15",
                "notes": { "day": "2027-01-01", "created": 0, "finished": 1 },
            })
        );
        assert_eq!(system_named(Some("15.7.2\n")), if cfg!(windows) { "windows" } else { "macos 15" });
        assert!(version().split('.').count() == 3);
    }

    #[test]
    fn without_a_yes_nothing_is_counted() {
        let (_root, store, mut s) = home();
        note_first_launch(store.path(), false);
        s.used_at_launch();
        s.count_usage(Counted::Created);
        let kept = book(&s);
        assert_eq!(kept, Book { since: today().to_string(), ..Book::default() });
        s.share_usage(false);
        s.used();
        s.count_usage(Counted::Created);
        assert_eq!(book(&s), kept);
        assert!(!s.asks_about_usage());
    }

    #[test]
    fn a_yes_reports_today_and_off_clears_what_waits() {
        let (_root, _store, mut s) = home();
        assert!(s.asks_about_usage());
        s.share_usage(true);
        assert!(!s.asks_about_usage());
        assert_eq!(book(&s).waiting.len(), 1);
        s.used();
        s.count_usage(Counted::Created);
        assert_eq!(book(&s).waiting.len(), 1);
        assert_eq!(book(&s).notes.unwrap().created, 1);
        s.share_usage(false);
        assert_eq!(book(&s).waiting.len(), 0);
        assert_eq!(book(&s).notes, None);
        // On again the same day, the day still counts once.
        s.share_usage(true);
        assert_eq!(book(&s).waiting.len(), 0);
        let saved = crate::prefs::Preferences::load(s.prefs_path.as_ref().unwrap());
        assert_eq!(saved.share_usage, Some(true));
    }

    /// A server that gives these answers, one after the other, and hands back what it was sent.
    fn server(answers: &'static [&'static str]) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            answers
                .iter()
                .map(|answer| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap();
                        }
                        if line.trim().is_empty() {
                            break;
                        }
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    write!(stream, "HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                    String::from_utf8(body).unwrap()
                })
                .collect()
        });
        (address, handle)
    }

    #[test]
    fn reports_wait_until_the_server_has_them() {
        let folder = tempdir().unwrap();
        let path = folder.path().join(USAGE_FILE);
        with_book(&path, |book| {
            for day in ["2027-01-01", "2027-01-02", "2027-01-03"] {
                book.used(on(day), "macos 15");
            }
        });
        let (address, handle) = server(&["204 No Content", "400 Bad Request", "503 Service Unavailable"]);
        send_waiting(&path, &address);
        assert_eq!(handle.join().unwrap().len(), 3);
        let kept = read(&path);
        assert_eq!(kept.sent.as_ref().unwrap().day, "2027-01-01");
        assert_eq!(kept.waiting.iter().map(|report| report.day.as_str()).collect::<Vec<_>>(), ["2027-01-03"]);
        send_waiting(&path, "http://127.0.0.1:1");
        assert_eq!(read(&path).waiting.len(), 1);
    }

    #[test]
    fn the_last_report_reads_as_a_sentence() {
        let s = scene(false, true);
        let words = last_report(&s).unwrap();
        assert!(words.contains("used on January 2, for the first time this month; here for weeks"), "{words}");
        assert!(words.contains("on macOS 15. On December 31: 3 notes started, 1 finished."), "{words}");
    }
}

//! Writing sessions (UI-32), matching packages/MatildeKit/Sources/MatildeKit/Sessions/:
//! word counting, a timed or word-goal focus session, the progress ring, the session summary
//! card and the weekly view. History lives in the local writing_sessions SQLite table
//! (never synced, never written into the Markdown files).

use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone, Weekday};
use rune::canvas;
use rune::shape::Shape;
use rune::{
    Color, Curve, Cursor, Easing, El, Key, TextEdit, Transition, col, el, icon, row, text,
    text_input,
};

use crate::icons;
use crate::shaders;
use crate::theme::{BUTTON_MOTION, Paper, serif, ui_font};
use crate::workspace::{Result, Workspace};

// MARK: - Word counting

/// Counts the words a writer sees, not the Markdown around them.
///
/// - Markup is not a word: headings, emphasis, list markers and numbers, task boxes, quotes
///   and backticks never count.
/// - Link and image targets ([text](target)) and bare URLs count as nothing and one word.
/// - Apostrophes and hyphens inside a word keep it whole ("don't", "well-known"); so do
///   points and commas between digits ("3.14", "1,000").
/// - Chinese and Japanese characters count one each.
pub fn word_count(text: &str) -> usize {
    let stripped = strip_markdown(text);
    let scalars: Vec<char> = stripped.chars().collect();
    let mut count = 0usize;
    let mut in_word = false;
    for index in 0..scalars.len() {
        let scalar = scalars[index];
        if is_ideograph(scalar) {
            count += 1;
            in_word = false;
        } else if is_word_character(scalar) {
            if !in_word {
                count += 1;
                in_word = true;
            }
        } else if in_word && joins_word(&scalars, index) {
            continue;
        } else {
            in_word = false;
        }
    }
    count
}

fn is_word_character(c: char) -> bool {
    c.is_alphanumeric()
}

fn joins_word(scalars: &[char], index: usize) -> bool {
    if index == 0 || index + 1 >= scalars.len() {
        return false;
    }
    let scalar = scalars[index];
    let before = scalars[index - 1];
    let after = scalars[index + 1];
    match scalar {
        '\'' | '\u{2019}' | '-' | '\u{2010}' | '\u{2011}' => {
            is_word_character(before) && is_word_character(after) && !is_ideograph(after)
        }
        '.' | ',' => before.is_ascii_digit() && after.is_ascii_digit(),
        _ => false,
    }
}

/// Han, Hiragana, Katakana and CJK extensions: written without spaces between words.
fn is_ideograph(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// Removes link targets and reduces each bare URL to a single word ("link").
fn strip_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (line_index, line) in text.split('\n').enumerate() {
        if line_index > 0 {
            out.push('\n');
        }
        let rest = strip_list_marker(line);
        out.push_str(&strip_link_targets_and_urls(rest));
    }
    out
}

/// Removes a leading list marker, ordered-list number and optional task box.
fn strip_list_marker(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    let marker_end = if i < bytes.len() && matches!(bytes[i], b'-' | b'*' | b'+') {
        Some(i + 1)
    } else {
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > i && j < bytes.len() && matches!(bytes[j], b'.' | b')') {
            Some(j + 1)
        } else {
            None
        }
    };
    let Some(marker_end) = marker_end else { return line };
    let mut after = marker_end;
    while after < bytes.len() && (bytes[after] == b' ' || bytes[after] == b'\t') {
        after += 1;
    }
    if after == marker_end {
        return line;
    }
    let mut k = after;
    if k + 3 <= bytes.len()
        && bytes[k] == b'['
        && matches!(bytes[k + 1], b' ' | b'x' | b'X')
        && bytes[k + 2] == b']'
    {
        let mut box_end = k + 3;
        let mut next = box_end;
        while next < bytes.len() && (bytes[next] == b' ' || bytes[next] == b'\t') {
            next += 1;
        }
        if next > box_end {
            box_end = next;
        }
        k = box_end;
    }
    &line[k..]
}

fn strip_link_targets_and_urls(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        // [label](target) and ![alt](target): keep the label, drop the target.
        if chars[i] == ']' && i + 1 < chars.len() && chars[i + 1] == '(' {
            out.push(']');
            let mut j = i + 2;
            while j < chars.len() && chars[j] != ')' && chars[j] != '\n' {
                j += 1;
            }
            i = if j < chars.len() && chars[j] == ')' { j + 1 } else { j };
            continue;
        }
        // A bare URL (http://, https://, www.) becomes a single word.
        let rest: String = chars[i..].iter().take(8).collect();
        let is_url = rest.starts_with("http://") || rest.starts_with("https://") || rest.starts_with("www.");
        if is_url {
            out.push_str("link");
            let mut j = i;
            while j < chars.len() && !chars[j].is_whitespace() && !matches!(chars[j], ')' | '>' | ']') {
                j += 1;
            }
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

// MARK: - Goals and sessions

/// What a writing session aims for: a stretch of time, a number of new words, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionGoal {
    None,
    Minutes(u32),
    Words(u32),
}

impl SessionGoal {
    pub const MINUTE_PRESETS: [u32; 3] = [15, 25, 45];
    pub const WORD_PRESETS: [u32; 3] = [100, 300, 500];
    pub const MINUTE_RANGE: (u32, u32) = (1, 240);
    pub const WORD_RANGE: (u32, u32) = (10, 10_000);

    pub fn kind(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minutes(_) => "minutes",
            Self::Words(_) => "words",
        }
    }

    pub fn value(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Minutes(minutes) => minutes,
            Self::Words(words) => words,
        }
    }

    pub fn from_kind_value(kind: &str, value: u32) -> Self {
        match (kind, value) {
            ("minutes", value) if value > 0 => Self::Minutes(value),
            ("words", value) if value > 0 => Self::Words(value),
            _ => Self::None,
        }
    }

    pub fn custom_minutes(minutes: u32) -> Self {
        Self::Minutes(minutes.clamp(Self::MINUTE_RANGE.0, Self::MINUTE_RANGE.1))
    }

    pub fn custom_words(words: u32) -> Self {
        Self::Words(words.clamp(Self::WORD_RANGE.0, Self::WORD_RANGE.1))
    }
}

/// A note the session touched: words now minus when the session first saw it, never below zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteTally {
    pub draft_id: String,
    pub title: String,
    pub start_words: usize,
    pub current_words: usize,
}

impl NoteTally {
    pub fn words_added(&self) -> usize {
        self.current_words.saturating_sub(self.start_words)
    }
}

/// A running writing session: the clock and the words added to each note it touched.
#[derive(Clone, Debug, PartialEq)]
pub struct WritingSession {
    pub id: String,
    pub goal: SessionGoal,
    pub started_at: f64,
    pub paused_seconds: f64,
    pub paused_at: Option<f64>,
    /// Notes in the order the session first saw them.
    pub notes: Vec<NoteTally>,
}

impl WritingSession {
    pub fn new(goal: SessionGoal, started_at: f64, draft_id: &str, title: &str, words: usize) -> Self {
        Self {
            id: uuid::Uuid::new_v4().hyphenated().to_string(),
            goal,
            started_at,
            paused_seconds: 0.0,
            paused_at: None,
            notes: vec![NoteTally {
                draft_id: draft_id.to_string(),
                title: title.to_string(),
                start_words: words,
                current_words: words,
            }],
        }
    }

    /// The open note's current word count. A note seen for the first time starts its tally here.
    pub fn record(&mut self, draft_id: &str, title: &str, words: usize) {
        if let Some(note) = self.notes.iter_mut().find(|note| note.draft_id == draft_id) {
            note.current_words = words;
            if !title.is_empty() {
                note.title = title.to_string();
            }
        } else {
            self.notes.push(NoteTally {
                draft_id: draft_id.to_string(),
                title: title.to_string(),
                start_words: words,
                current_words: words,
            });
        }
    }

    pub fn pause(&mut self, at: f64) {
        if self.paused_at.is_none() {
            self.paused_at = Some(at);
        }
    }

    pub fn resume(&mut self, at: f64) {
        if let Some(paused_at) = self.paused_at.take() {
            self.paused_seconds += (at - paused_at).max(0.0);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// Writing time so far, without pauses.
    pub fn elapsed(&self, at: f64) -> f64 {
        let end = self.paused_at.unwrap_or(at);
        (end - self.started_at - self.paused_seconds).max(0.0)
    }

    pub fn words_added(&self) -> usize {
        self.notes.iter().map(NoteTally::words_added).sum()
    }

    /// Seconds left of a time goal, None without one.
    pub fn remaining(&self, at: f64) -> Option<f64> {
        match self.goal {
            SessionGoal::Minutes(minutes) => Some((minutes as f64 * 60.0 - self.elapsed(at)).max(0.0)),
            _ => None,
        }
    }

    /// 0...1 toward the goal, None without one.
    pub fn progress(&self, at: f64) -> Option<f64> {
        match self.goal {
            SessionGoal::None => None,
            SessionGoal::Minutes(minutes) => {
                Some((self.elapsed(at) / (minutes.max(1) as f64 * 60.0)).min(1.0))
            }
            SessionGoal::Words(words) => {
                Some((self.words_added() as f64 / words.max(1) as f64).min(1.0))
            }
        }
    }

    pub fn goal_reached(&self, at: f64) -> bool {
        self.progress(at).map(|value| value >= 1.0).unwrap_or(false)
    }

    /// The note the summary names: the one with the most words added; the first note on a tie.
    pub fn main_note(&self) -> &NoteTally {
        self.notes
            .iter()
            .enumerate()
            .max_by(|(left_index, left), (right_index, right)| {
                left.words_added()
                    .cmp(&right.words_added())
                    .then(right_index.cmp(left_index))
            })
            .map(|(_, note)| note)
            .expect("a session has at least one note")
    }

    /// The finished session, ready to keep in the history.
    pub fn finish(&self, at: f64) -> WritingSessionRecord {
        let note = self.main_note();
        WritingSessionRecord {
            id: self.id.clone(),
            draft_id: note.draft_id.clone(),
            note_title: note.title.clone(),
            started_at: self.started_at,
            ended_at: self.paused_at.unwrap_or(at),
            seconds: self.elapsed(at).round() as i64,
            words_added: self.words_added() as i64,
            goal: self.goal,
            goal_reached: self.goal_reached(at),
        }
    }
}

/// A finished session, as kept in writing_sessions (workspace SQLite, never the Markdown).
#[derive(Clone, Debug, PartialEq)]
pub struct WritingSessionRecord {
    pub id: String,
    pub draft_id: String,
    pub note_title: String,
    pub started_at: f64,
    pub ended_at: f64,
    pub seconds: i64,
    pub words_added: i64,
    pub goal: SessionGoal,
    pub goal_reached: bool,
}

impl WritingSessionRecord {
    /// Whole minutes, rounded.
    #[allow(dead_code)]
    pub fn minutes(&self) -> i64 {
        (self.seconds as f64 / 60.0).round() as i64
    }

    /// A session opened and closed straight away isn't history.
    pub fn is_worth_keeping(&self) -> bool {
        self.seconds >= 60 || self.words_added > 0
    }
}

// MARK: - Week

#[derive(Clone, Debug, PartialEq)]
pub struct WritingWeekDay {
    /// Start of the day (seconds since the epoch).
    pub date: f64,
    pub seconds: i64,
    pub words: i64,
    pub sessions: i64,
}

impl WritingWeekDay {
    pub fn wrote(&self) -> bool {
        self.sessions > 0
    }

    #[allow(dead_code)]
    pub fn minutes(&self) -> i64 {
        (self.seconds as f64 / 60.0).round() as i64
    }
}

/// This week's writing: one entry per day for the mini chart, plus the totals. Weeks follow
/// the given first weekday; a session belongs to the day it started.
#[derive(Clone, Debug, PartialEq)]
pub struct WritingWeek {
    pub interval_start: f64,
    pub interval_end: f64,
    /// Seven days, first weekday first.
    pub days: Vec<WritingWeekDay>,
}

impl WritingWeek {
    pub fn days_written(&self) -> usize {
        self.days.iter().filter(|day| day.wrote()).count()
    }

    pub fn total_seconds(&self) -> i64 {
        self.days.iter().map(|day| day.seconds).sum()
    }

    #[allow(dead_code)]
    pub fn total_minutes(&self) -> i64 {
        (self.total_seconds() as f64 / 60.0).round() as i64
    }

    pub fn total_words(&self) -> i64 {
        self.days.iter().map(|day| day.words).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.days_written() == 0
    }

    /// Each day's share of the busiest day's seconds (0...1), for bar heights.
    pub fn levels(&self) -> Vec<f64> {
        let most = self.days.iter().map(|day| day.seconds).max().unwrap_or(0);
        if most <= 0 {
            return self.days.iter().map(|_| 0.0).collect();
        }
        self.days.iter().map(|day| day.seconds as f64 / most as f64).collect()
    }

    pub fn interval_containing(date: f64, first_weekday: Weekday) -> (f64, f64) {
        let day = local_date(date);
        let start = week_start_date(day, first_weekday);
        let end = start + Duration::days(7);
        (local_midnight(start), local_midnight(end))
    }

    pub fn containing(
        date: f64,
        sessions: &[WritingSessionRecord],
        first_weekday: Weekday,
    ) -> Self {
        let day = local_date(date);
        let week_start = week_start_date(day, first_weekday);
        let start_secs = local_midnight(week_start);
        let end_secs = local_midnight(week_start + Duration::days(7));
        let mut days: Vec<WritingWeekDay> = (0..7)
            .map(|offset| WritingWeekDay {
                date: local_midnight(week_start + Duration::days(offset)),
                seconds: 0,
                words: 0,
                sessions: 0,
            })
            .collect();
        for session in sessions {
            if session.started_at < start_secs || session.started_at >= end_secs {
                continue;
            }
            let session_day = local_date(session.started_at);
            let Ok(index) = usize::try_from((session_day - week_start).num_days()) else {
                continue;
            };
            if let Some(day) = days.get_mut(index) {
                day.seconds += session.seconds.max(0);
                day.words += session.words_added.max(0);
                day.sessions += 1;
            }
        }
        Self { interval_start: start_secs, interval_end: end_secs, days }
    }

    /// Index of date in days, None outside this week.
    #[allow(dead_code)]
    pub fn index_of(&self, date: f64) -> Option<usize> {
        let day_start = local_midnight(local_date(date));
        self.days.iter().position(|day| (day.date - day_start).abs() < 1.0)
    }
}

fn local_date(timestamp: f64) -> NaiveDate {
    let seconds = timestamp.floor() as i64;
    Local
        .timestamp_opt(seconds, 0)
        .single()
        .map(|date| date.date_naive())
        .unwrap_or_else(|| Local::now().date_naive())
}

fn local_midnight(date: NaiveDate) -> f64 {
    let naive = date.and_hms_opt(0, 0, 0).unwrap_or_default();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|datetime| datetime.timestamp() as f64)
        .unwrap_or_else(|| naive.and_utc().timestamp() as f64)
}

fn week_start_date(day: NaiveDate, first_weekday: Weekday) -> NaiveDate {
    let first = first_weekday.num_days_from_monday() as i64;
    let current = day.weekday().num_days_from_monday() as i64;
    let back = (current - first).rem_euclid(7);
    day - Duration::days(back)
}

// MARK: - Persistence

impl Workspace {
    pub fn ensure_writing_sessions(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS writing_sessions (
                id TEXT PRIMARY KEY, draft_id TEXT NOT NULL, note_title TEXT NOT NULL,
                started REAL NOT NULL, ended REAL NOT NULL, seconds INTEGER NOT NULL, words INTEGER NOT NULL,
                goal_kind TEXT NOT NULL DEFAULT 'none', goal_value INTEGER NOT NULL DEFAULT 0,
                goal_reached INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS writing_sessions_started ON writing_sessions (started);",
        )?;
        Ok(())
    }

    pub fn save_writing_session(&self, record: &WritingSessionRecord) -> Result<()> {
        self.ensure_writing_sessions()?;
        self.db.execute(
            "INSERT INTO writing_sessions (id, draft_id, note_title, started, ended, seconds, words, goal_kind, goal_value, goal_reached)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET draft_id = excluded.draft_id, note_title = excluded.note_title,
                started = excluded.started, ended = excluded.ended, seconds = excluded.seconds, words = excluded.words,
                goal_kind = excluded.goal_kind, goal_value = excluded.goal_value, goal_reached = excluded.goal_reached",
            rusqlite::params![
                record.id,
                record.draft_id,
                record.note_title,
                record.started_at,
                record.ended_at,
                record.seconds,
                record.words_added,
                record.goal.kind(),
                record.goal.value() as i64,
                record.goal_reached as i64
            ],
        )?;
        Ok(())
    }

    /// Sessions that started in [start, end), oldest first.
    pub fn writing_sessions_in(&self, start: f64, end: f64) -> Result<Vec<WritingSessionRecord>> {
        self.ensure_writing_sessions()?;
        let mut statement = self.db.prepare(
            "SELECT id, draft_id, note_title, started, ended, seconds, words, goal_kind, goal_value, goal_reached
             FROM writing_sessions WHERE started >= ?1 AND started < ?2 ORDER BY started",
        )?;
        let rows = statement.query_map(rusqlite::params![start, end], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, f64>(3)?,
                row.get::<_, f64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, draft_id, note_title, started, ended, seconds, words, goal_kind, goal_value, goal_reached) = row?;
            out.push(WritingSessionRecord {
                id,
                draft_id,
                note_title,
                started_at: started,
                ended_at: ended,
                seconds,
                words_added: words,
                goal: SessionGoal::from_kind_value(&goal_kind, goal_value.max(0) as u32),
                goal_reached: goal_reached != 0,
            });
        }
        Ok(out)
    }

    pub fn writing_week(&self, containing: f64, first_weekday: Weekday) -> Result<WritingWeek> {
        let (start, end) = WritingWeek::interval_containing(containing, first_weekday);
        let sessions = self.writing_sessions_in(start, end)?;
        Ok(WritingWeek::containing(containing, &sessions, first_weekday))
    }
}

// MARK: - Copy

/// Words for writing sessions: warm and about the writing; no streaks, scores or guilt.
pub mod copy {
    use super::*;

    pub const START_TITLE: &str = "Start Writing Session…";
    pub const WEEK_TITLE: &str = "Your Week";
    pub const SETUP_TITLE: &str = "Writing session";
    pub const SETUP_PROMISE: &str = "Comments step aside, and Matilde stays quiet until you ask.";
    pub const NO_GOAL: &str = "Just write";
    pub const TIME_GOAL: &str = "Time";
    pub const WORD_GOAL: &str = "Words";
    pub const CUSTOM: &str = "Custom";
    pub const END_SESSION: &str = "End Session";
    pub const DONE: &str = "Done";
    pub const SEE_WEEK: &str = "See Your Week";
    pub const EMPTY_WEEK: &str = "Your week starts whenever you do.";

    pub fn goal_label(goal: SessionGoal) -> String {
        match goal {
            SessionGoal::None => NO_GOAL.to_string(),
            SessionGoal::Minutes(minutes) => format!("{minutes} min"),
            SessionGoal::Words(words) => format!("+{} words", format_count(words as i64)),
        }
    }

    /// The small label beside the progress ring.
    pub fn progress(session: &WritingSession, at: f64) -> String {
        match session.goal {
            SessionGoal::Minutes(_) => {
                let left = session.remaining(at).unwrap_or(0.0);
                if left <= 0.0 {
                    "Time's up".to_string()
                } else if left < 60.0 {
                    "Under a minute left".to_string()
                } else {
                    format!("{} min left", (left / 60.0).ceil() as i64)
                }
            }
            SessionGoal::Words(target) => {
                format!("{} of {} words", format_count(session.words_added() as i64), format_count(target as i64))
            }
            SessionGoal::None => {
                let minutes = (session.elapsed(at) / 60.0).floor() as i64;
                format!("{minutes} min · {}", words(session.words_added() as i64))
            }
        }
    }

    pub fn summary_headline(record: &WritingSessionRecord) -> &'static str {
        if record.goal_reached {
            "You reached your goal."
        } else if record.words_added > 0 {
            "More words on the page."
        } else {
            "Thinking time counts too."
        }
    }

    /// "25 minutes · 412 words added"
    pub fn summary_detail(record: &WritingSessionRecord) -> String {
        format!("{} · {} added", duration(record.seconds), words(record.words_added))
    }

    /// "In “Letter”"
    pub fn summary_note(record: &WritingSessionRecord) -> String {
        let title = record.note_title.trim();
        format!("In “{}”", if title.is_empty() { "Untitled" } else { title })
    }

    pub fn week_days(week: &WritingWeek) -> String {
        if week.days_written() == 1 {
            "1 day of writing".to_string()
        } else {
            format!("{} days of writing", week.days_written())
        }
    }

    pub fn week_summary(week: &WritingWeek) -> String {
        if week.is_empty() {
            EMPTY_WEEK.to_string()
        } else {
            format!(
                "{} · {} · {}",
                week_days(week),
                duration(week.total_seconds()),
                words(week.total_words())
            )
        }
    }

    pub fn duration(seconds: i64) -> String {
        if seconds < 60 {
            return "Under a minute".to_string();
        }
        let minutes = (seconds as f64 / 60.0).round() as i64;
        if minutes < 60 {
            return if minutes == 1 { "1 minute".to_string() } else { format!("{minutes} minutes") };
        }
        let hours = minutes / 60;
        let rest = minutes % 60;
        let hour_text = if hours == 1 { "1 hour".to_string() } else { format!("{hours} hours") };
        if rest == 0 {
            hour_text
        } else {
            format!("{hour_text} {rest} min")
        }
    }

    pub fn words(count: i64) -> String {
        if count == 1 {
            "1 word".to_string()
        } else {
            format!("{} words", format_count(count))
        }
    }

    pub fn format_count(count: i64) -> String {
        let digits = count.unsigned_abs().to_string();
        let mut out = String::new();
        for (index, character) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index) % 3 == 0 {
                out.push(',');
            }
            out.push(character);
        }
        if count < 0 {
            format!("-{out}")
        } else {
            out
        }
    }
}

// MARK: - Controller

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionModal {
    None,
    Setup,
    Summary,
    Week,
}

/// The focus-session controller and its modal state. The words of the open note are fed in
/// from the UI on each poll.
pub struct SessionController {
    pub modal: SessionModal,
    pub active: Option<WritingSession>,
    pub last_record: Option<WritingSessionRecord>,
    pub week: Option<WritingWeek>,
    pub goal: SessionGoal,
    pub show_custom: bool,
    pub custom_minutes: TextEdit,
    pub custom_words: TextEdit,
}

impl Default for SessionController {
    fn default() -> Self {
        Self {
            modal: SessionModal::None,
            active: None,
            last_record: None,
            week: None,
            goal: SessionGoal::None,
            show_custom: false,
            custom_minutes: TextEdit::new(""),
            custom_words: TextEdit::new(""),
        }
    }
}

impl SessionController {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn open_setup(&mut self) {
        if self.active.is_some() {
            return;
        }
        self.modal = SessionModal::Setup;
        self.show_custom = false;
    }

    pub fn close_modal(&mut self) {
        self.modal = SessionModal::None;
    }

    pub fn start(&mut self, now: f64, draft_id: &str, title: &str, words: usize) {
        self.active = Some(WritingSession::new(self.goal, now, draft_id, title, words));
        self.modal = SessionModal::None;
    }

    /// Record the open note's word count. Returns the finished record when the goal is
    /// reached (the session ends itself).
    pub fn tick(&mut self, now: f64, draft_id: &str, title: &str, words: usize) -> Option<WritingSessionRecord> {
        let session = self.active.as_mut()?;
        if session.is_paused() {
            return None;
        }
        session.record(draft_id, title, words);
        if session.goal_reached(now) {
            let record = session.finish(now);
            self.active = None;
            self.finish_with(record);
            return self.last_record.clone();
        }
        None
    }

    /// End the session now. Returns the record when it is worth keeping.
    pub fn finish(&mut self, now: f64) -> Option<WritingSessionRecord> {
        let session = self.active.take()?;
        let record = session.finish(now);
        self.finish_with(record);
        self.active = None;
        self.last_record.clone()
    }

    fn finish_with(&mut self, record: WritingSessionRecord) {
        if record.is_worth_keeping() {
            self.modal = SessionModal::Summary;
            self.last_record = Some(record);
        } else {
            self.last_record = None;
        }
    }

    pub fn open_week(&mut self) {
        self.modal = SessionModal::Week;
    }

    pub fn close_summary(&mut self) {
        self.modal = SessionModal::None;
    }

    pub fn apply_custom(&mut self) {
        if let Ok(minutes) = self.custom_minutes.text.trim().parse::<u32>() {
            if minutes > 0 {
                self.goal = SessionGoal::custom_minutes(minutes);
                self.show_custom = false;
                return;
            }
        }
        if let Ok(words) = self.custom_words.text.trim().parse::<u32>() {
            if words > 0 {
                self.goal = SessionGoal::custom_words(words);
                self.show_custom = false;
            }
        }
    }
}

// MARK: - Views

/// The setup, summary and week modals. Callers place it above the editor when open.
pub fn session_overlay(s: &SessionController, p: Paper, dark: bool) -> El {
    let dim = if dark { Color::srgba_u8(0, 0, 0, 40) } else { Color::srgba_u8(56, 36, 18, 28) };
    let panel = col()
        .key(format!("session-panel-{:?}", s.modal))
        .w(440.0)
        .radius(16.0)
        .fill(p.frost_fill)
        .backdrop_blur(shaders::frosted_blur())
        .border_gradient(1.0, p.frost_border_top, p.frost_border_bottom)
        .box_shadow(shaders::inner_highlight(p.frost_highlight))
        .box_shadow(shaders::inner_depth(p.frost_depth))
        .shadow(1.0, 3.0, p.shadow.alpha(if dark { 0.45 } else { 0.14 }))
        .shadow(14.0, 52.0, p.shadow.alpha(if dark { 0.50 } else { 0.22 }))
        .clip_rounded(16.0)
        .padding(26.0)
        .gap(14.0)
        .transition(Transition::scale(0.97))
        .transition_motion(
            Curve::tween(0.18, Easing::EASE_OUT),
            Curve::tween(0.12, Easing::EASE_IN),
        )
        .child(match s.modal {
            SessionModal::Setup => setup_content(s, p),
            SessionModal::Summary => summary_content(s, p),
            SessionModal::Week => week_content(s, p),
            SessionModal::None => el(),
        });

    col()
        .key("session-backdrop")
        .w_full()
        .h_full()
        .fill(dim)
        .items_center()
        .pt(96.0)
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.16, Easing::EASE_OUT),
            Curve::tween(0.10, Easing::EASE_IN),
        )
        .modal(true, |s: &mut crate::model::State| s.session.close_modal())
        .on_key_preview(handle_session_key)
        .child(panel)
        .absolute(0.0, 0.0)
}

fn setup_content(s: &SessionController, p: Paper) -> El {
    let choice = |goal: SessionGoal, label: String, current: bool, p: Paper| -> El {
        el()
            .key(format!("session-goal-{label}"))
            .px(14.0)
            .py(8.0)
            .radius(999.0)
            .fill(if current { p.button_bg } else { p.ink.alpha(0.05) })
            .hover(if current { p.button_bg } else { p.ink.alpha(0.10) })
            .press_scale(0.97)
            .motion(BUTTON_MOTION)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut crate::model::State, _tx: &mut rune::Tx| s.session.goal = goal)
            .child(
                text(label)
                    .font(ui_font(12.5, 500.0))
                    .color(if current { p.button_ink } else { p.ink.alpha(0.85) }),
            )
    };

    let mut time_row = row().w_full().gap(8.0).center_y().child(
        text(copy::TIME_GOAL)
            .font(ui_font(11.5, 600.0))
            .color(p.muted)
            .w(56.0),
    );
    for minutes in SessionGoal::MINUTE_PRESETS {
        let goal = SessionGoal::Minutes(minutes);
        time_row = time_row.child(choice(goal, format!("{minutes} min"), s.goal == goal, p));
    }
    let mut word_row = row().w_full().gap(8.0).center_y().child(
        text(copy::WORD_GOAL)
            .font(ui_font(11.5, 600.0))
            .color(p.muted)
            .w(56.0),
    );
    for words in SessionGoal::WORD_PRESETS {
        let goal = SessionGoal::Words(words);
        word_row = word_row.child(choice(goal, format!("+{words} words"), s.goal == goal, p));
    }

    let mut content = col()
        .key("session-setup")
        .w_full()
        .gap(14.0)
        .transition(Transition::opacity())
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(icon(&icons::HOURGLASS, 22.0).color(p.ink.alpha(0.8)))
                .child(text(copy::SETUP_TITLE).font(serif(23.0, 600.0, 28.0)).color(p.ink).grow(1.0)),
        )
        .child(
            text(copy::SETUP_PROMISE)
                .font(serif(14.5, 400.0, 21.0).italic())
                .color(p.muted)
                .w_full()
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(choice(SessionGoal::None, copy::NO_GOAL.to_string(), s.goal == SessionGoal::None, p))
                .child(
                    el()
                        .key("session-goal-custom")
                        .px(14.0)
                        .py(8.0)
                        .radius(999.0)
                        .fill(if s.show_custom { p.button_bg } else { p.ink.alpha(0.05) })
                        .hover(p.ink.alpha(0.10))
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut crate::model::State, _tx: &mut rune::Tx| {
                            s.session.show_custom = !s.session.show_custom;
                        })
                        .child(
                            text(copy::CUSTOM)
                                .font(ui_font(12.5, 500.0))
                                .color(if s.show_custom { p.button_ink } else { p.ink.alpha(0.85) }),
                        ),
                ),
        )
        .child(time_row)
        .child(word_row);

    if s.show_custom {
        let minutes_input = text_input(&s.custom_minutes, ui_font(13.0, 400.0))
            .key("session-custom-minutes")
            .label("Custom minutes")
            .placeholder("minutes", p.muted.alpha(0.6))
            .single_line()
            .w(110.0)
            .color(p.ink)
            .caret(p.accent, p.accent.alpha(0.2))
            .on_edit(|s: &mut crate::model::State| &mut s.session.custom_minutes);
        let words_input = text_input(&s.custom_words, ui_font(13.0, 400.0))
            .key("session-custom-words")
            .label("Custom words")
            .placeholder("words", p.muted.alpha(0.6))
            .single_line()
            .w(110.0)
            .color(p.ink)
            .caret(p.accent, p.accent.alpha(0.2))
            .on_edit(|s: &mut crate::model::State| &mut s.session.custom_words);
        content = content.child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().px(10.0).py(6.0).radius(9.0).fill(p.card).border(1.0, p.hairline).child(minutes_input),
                )
                .child(
                    el().px(10.0).py(6.0).radius(9.0).fill(p.card).border(1.0, p.hairline).child(words_input),
                )
                .child(session_primary_button("Use", p, |s: &mut crate::model::State, _tx: &mut rune::Tx| {
                    s.session.apply_custom();
                })),
        );
    }

    let label = format!("Start · {}", copy::goal_label(s.goal));
    content.child(session_primary_button(&label, p, |s: &mut crate::model::State, tx| {
        s.start_writing_session(tx);
    }))
}

fn summary_content(s: &SessionController, p: Paper) -> El {
    let Some(record) = &s.last_record else { return el() };
    col()
        .key("session-summary")
        .w_full()
        .gap(12.0)
        .transition(Transition::opacity())
        .child(
            text(copy::summary_headline(record))
                .font(serif(24.0, 600.0, 30.0))
                .color(p.ink)
                .w_full()
                .wrap(),
        )
        .child(
            text(copy::summary_detail(record))
                .font(ui_font(14.0, 500.0))
                .color(p.ink.alpha(0.85))
                .w_full()
                .wrap(),
        )
        .child(
            text(copy::summary_note(record))
                .font(serif(14.5, 400.0, 20.0).italic())
                .color(p.muted)
                .w_full()
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(session_primary_button(copy::DONE, p, |s: &mut crate::model::State, _tx: &mut rune::Tx| {
                    s.session.close_summary();
                }))
                .child(session_link_button(copy::SEE_WEEK, p, |s: &mut crate::model::State, _tx: &mut rune::Tx| {
                    s.open_writing_week();
                })),
        )
}

fn week_content(s: &SessionController, p: Paper) -> El {
    let mut content = col()
        .key("session-week")
        .w_full()
        .gap(14.0)
        .transition(Transition::opacity())
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(icon(&icons::CLOCK, 22.0).color(p.ink.alpha(0.8)))
                .child(text(copy::WEEK_TITLE).font(serif(23.0, 600.0, 28.0)).color(p.ink).grow(1.0)),
        );

    let Some(week) = &s.week else {
        return content.child(
            text(copy::EMPTY_WEEK)
                .font(serif(14.5, 400.0, 21.0).italic())
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    };

    content = content.child(
        text(copy::week_summary(week))
            .font(ui_font(13.5, 500.0))
            .color(p.ink.alpha(0.85))
            .w_full()
            .wrap(),
    );
    let levels = week.levels();
    let day_names = ["M", "T", "W", "T", "F", "S", "S"];
    let mut chart = row().w_full().gap(10.0).items_end().h(110.0);
    for (index, day) in week.days.iter().enumerate() {
        let level = levels.get(index).copied().unwrap_or(0.0) as f32;
        let bar_height = 12.0 + level * 60.0;
        chart = chart.child(
            col()
                .key(format!("session-week-day-{index}"))
                .grow(1.0)
                .items_center()
                .gap(6.0)
                .child(
                    el()
                        .w(26.0)
                        .h(bar_height)
                        .radius(6.0)
                        .fill(if day.wrote() { p.accent.alpha(0.55 + level * 0.35) } else { p.ink.alpha(0.08) }),
                )
                .child(
                    text(day_names[index % 7])
                        .font(ui_font(11.0, 500.0))
                        .color(p.muted),
                ),
        );
    }
    content = content.child(chart);

    if let Some(record) = &s.last_record {
        content = content.child(
            text(copy::summary_note(record))
                .font(serif(13.5, 400.0, 19.0).italic())
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    }
    content.child(session_primary_button(copy::DONE, p, |s: &mut crate::model::State, _tx: &mut rune::Tx| {
        s.session.close_modal();
    }))
}

/// Esc closes a session modal.
pub fn handle_session_key(s: &mut crate::model::State, ev: &rune::KeyEvent, _tx: &mut rune::Tx) -> bool {
    if ev.key == Key::Escape {
        s.session.close_modal();
        true
    } else {
        false
    }
}

/// The small progress ring shown while a session is running (in the writing page's top bar).
pub fn session_chip(s: &SessionController, p: Paper, now: f64) -> El {
    let Some(session) = &s.active else { return el() };
    let progress = session.progress(now).unwrap_or(0.0) as f32;
    let label = copy::progress(session, now);
    row()
        .key("session-chip")
        .center_y()
        .gap(10.0)
        .px(12.0)
        .py(7.0)
        .radius(999.0)
        .fill(p.frost_fill)
        .backdrop_blur(shaders::frosted_blur())
        .border_gradient(1.0, p.frost_border_top, p.frost_border_bottom)
        .shadow(1.0, 3.0, p.shadow.alpha(0.12))
        .shadow(9.0, 28.0, p.shadow.alpha(0.20))
        .child(progress_ring(progress, 26.0, p))
        .child(text(label).font(ui_font(12.0, 500.0)).color(p.ink.alpha(0.85)))
        .child(
            el()
                .key("session-chip-end")
                .px(9.0)
                .py(4.0)
                .radius(999.0)
                .fill(p.ink.alpha(0.07))
                .hover(p.ink.alpha(0.12))
                .press_scale(0.97)
                .motion(BUTTON_MOTION)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut crate::model::State, tx: &mut rune::Tx| {
                    s.end_writing_session(tx);
                })
                .child(text(copy::END_SESSION).font(ui_font(12.0, 500.0)).color(p.ink.alpha(0.8))),
        )
}

/// A ring painted as a stroked arc with a quiet track underneath.
fn progress_ring(progress: f32, size: f32, p: Paper) -> El {
    let progress = progress.clamp(0.0, 1.0);
    let stroke = 3.0;
    let radius = size / 2.0 - stroke;
    let points = |fraction: f32| -> Vec<[f32; 2]> {
        let steps = 48;
        let end = ((fraction * steps as f32).ceil() as usize).max(1);
        (0..=end.min(steps))
            .map(|step| {
                let angle = -std::f32::consts::FRAC_PI_2
                    + 2.0 * std::f32::consts::PI * fraction * (step as f32 / end as f32);
                [size / 2.0 + radius * angle.cos(), size / 2.0 + radius * angle.sin()]
            })
            .collect()
    };
    let track = Shape::new().stroke_with(points(1.0), false, stroke, rune::shape::LineCap::Round, p.ink.alpha(0.12));
    let shape = if progress > 0.005 {
        track.stroke_with(points(progress), false, stroke, rune::shape::LineCap::Round, p.accent)
    } else {
        track
    };
    canvas(shape).w(size).h(size)
}

fn session_primary_button(
    label: &str,
    p: Paper,
    on_press: impl Fn(&mut crate::model::State, &mut rune::Tx) + 'static,
) -> El {
    el()
        .key(format!("session-button-{label}"))
        .px(18.0)
        .py(9.0)
        .radius(999.0)
        .fill(p.button_bg)
        .hover(p.button_bg.alpha(0.88))
        .press_scale(0.97)
        .motion(BUTTON_MOTION)
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(text(label).font(ui_font(13.5, 500.0)).color(p.button_ink))
}

fn session_link_button(
    label: &str,
    p: Paper,
    on_press: impl Fn(&mut crate::model::State, &mut rune::Tx) + 'static,
) -> El {
    el()
        .key(format!("session-link-{label}"))
        .px(6.0)
        .py(4.0)
        .radius(6.0)
        .hover(p.ink.alpha(0.06))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(text(label).font(ui_font(12.5, 500.0)).color(p.muted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::tempdir;

    #[test]
    fn word_count_ignores_markup_and_keeps_word_punctuation() {
        assert_eq!(word_count(""), 0);
        assert_eq!(word_count("Hello world"), 2);
        assert_eq!(word_count("# Heading one\n\nSome **bold** and *italic* words."), 7);
        assert_eq!(word_count("- one\n- two\n1. three\n2) four"), 4);
        assert_eq!(word_count("- [ ] task one\n- [x] task two"), 4);
        assert_eq!(word_count("See [the docs](https://matilde.page/docs) now"), 4);
        assert_eq!(word_count("Visit https://example.com/path?q=1 today"), 3);
        assert_eq!(word_count("Don't stop; it's well-known — 3.14 and 1,000"), 7);
        assert_eq!(word_count("inline **code** stays two"), 4);
        assert_eq!(word_count("> quoted words here"), 3);
        assert_eq!(word_count("你好世界"), 4);
        assert_eq!(
            word_count("Most people tell you to visit Berlin in June.\n\n## When the light leaves at four"),
            15
        );
    }

    #[test]
    fn session_accounting_counts_added_words_per_note_and_pauses() {
        let mut session = WritingSession::new(SessionGoal::Minutes(25), 1_000.0, "draft-a", "Letter", 100);
        assert_eq!(session.elapsed(1_060.0), 60.0);
        // Writing adds words, tidying never takes away words written in another note.
        session.record("draft-a", "Letter", 140);
        session.record("draft-b", "Notes", 50);
        session.record("draft-b", "Notes", 20);
        assert_eq!(session.words_added(), 40);
        assert_eq!(session.notes.len(), 2);
        assert_eq!(session.main_note().draft_id, "draft-a");
        assert_eq!(session.remaining(1_060.0), Some(25.0 * 60.0 - 60.0));
        assert!((session.progress(1_060.0).unwrap() - 60.0 / 1500.0).abs() < 1e-9);
        assert!(!session.goal_reached(1_060.0));
        // Pausing stops the clock until resumed.
        session.pause(1_060.0);
        assert!(session.is_paused());
        assert_eq!(session.elapsed(5_000.0), 60.0);
        session.resume(1_120.0);
        assert_eq!(session.elapsed(1_180.0), 120.0);
        let record = session.finish(1_180.0);
        assert_eq!(record.seconds, 120);
        assert_eq!(record.words_added, 40);
        assert_eq!(record.note_title, "Letter");
        assert_eq!(record.goal, SessionGoal::Minutes(25));
        assert!(!record.goal_reached);
        assert_eq!(record.minutes(), 2);
        assert!(record.is_worth_keeping());
    }

    #[test]
    fn word_goal_sessions_finish_when_the_goal_is_reached() {
        let mut controller = SessionController::default();
        controller.goal = SessionGoal::Words(100);
        controller.start(0.0, "d", "Draft", 0);
        assert!(controller.tick(10.0, "d", "Draft", 40).is_none());
        let record = controller.tick(20.0, "d", "Draft", 100).unwrap();
        assert_eq!(record.words_added, 100);
        assert!(record.goal_reached);
        assert_eq!(controller.modal, SessionModal::Summary);
        assert!(!controller.is_active());
        // A zero-length, zero-word session is not worth keeping.
        controller.start(0.0, "d", "Draft", 5);
        assert!(controller.finish(1.0).is_none());
        assert_eq!(controller.modal, SessionModal::None);
    }

    #[test]
    fn goal_labels_and_durations_match_the_copy() {
        assert_eq!(copy::goal_label(SessionGoal::None), "Just write");
        assert_eq!(copy::goal_label(SessionGoal::Minutes(25)), "25 min");
        assert_eq!(copy::goal_label(SessionGoal::Words(300)), "+300 words");
        assert_eq!(SessionGoal::custom_minutes(0), SessionGoal::Minutes(1));
        assert_eq!(SessionGoal::custom_words(99_999), SessionGoal::Words(10_000));
        assert_eq!(copy::duration(30), "Under a minute");
        assert_eq!(copy::duration(60), "1 minute");
        assert_eq!(copy::duration(1500), "25 minutes");
        assert_eq!(copy::duration(3600), "1 hour");
        assert_eq!(copy::duration(5_400), "1 hour 30 min");
        assert_eq!(copy::words(1), "1 word");
        assert_eq!(copy::words(1_234), "1,234 words");
        let session = WritingSession::new(SessionGoal::Minutes(15), 0.0, "d", "Letter", 0);
        assert_eq!(copy::progress(&session, 0.0), "15 min left");
        assert_eq!(copy::progress(&session, 14.5 * 60.0), "Under a minute left");
        assert_eq!(copy::progress(&session, 16.0 * 60.0), "Time's up");
        let word_session = WritingSession::new(SessionGoal::Words(300), 0.0, "d", "Letter", 10);
        assert_eq!(copy::progress(&word_session, 0.0), "0 of 300 words");
    }

    #[test]
    fn weekly_aggregation_buckets_sessions_by_start_day() {
        let monday = Local.with_ymd_and_hms(2026, 12, 28, 9, 0, 0).single().unwrap();
        let monday_ts = monday.timestamp() as f64;
        let tuesday_ts = monday_ts + 86_400.0;
        let next_monday_ts = monday_ts + 7.0 * 86_400.0;
        let sessions = vec![
            WritingSessionRecord { id: "1".into(), draft_id: "a".into(), note_title: "A".into(), started_at: monday_ts, ended_at: monday_ts + 600.0, seconds: 600, words_added: 120, goal: SessionGoal::Minutes(10), goal_reached: true },
            WritingSessionRecord { id: "2".into(), draft_id: "b".into(), note_title: "B".into(), started_at: monday_ts + 3600.0, ended_at: monday_ts + 3900.0, seconds: 300, words_added: 40, goal: SessionGoal::None, goal_reached: false },
            WritingSessionRecord { id: "3".into(), draft_id: "a".into(), note_title: "A".into(), started_at: tuesday_ts, ended_at: tuesday_ts + 1200.0, seconds: 1200, words_added: 250, goal: SessionGoal::Words(250), goal_reached: true },
            WritingSessionRecord { id: "4".into(), draft_id: "a".into(), note_title: "A".into(), started_at: next_monday_ts, ended_at: next_monday_ts + 60.0, seconds: 60, words_added: 0, goal: SessionGoal::None, goal_reached: false },
        ];
        let week = WritingWeek::containing(monday_ts + 86_400.0, &sessions, Weekday::Mon);
        assert_eq!(week.days.len(), 7);
        assert_eq!(week.days_written(), 2);
        assert_eq!(week.total_seconds(), 2100);
        assert_eq!(week.total_words(), 410);
        assert_eq!(week.total_minutes(), 35);
        assert_eq!(week.days[0].seconds, 900);
        assert_eq!(week.days[0].words, 160);
        assert_eq!(week.days[0].sessions, 2);
        assert_eq!(week.days[1].seconds, 1200);
        assert_eq!(week.days[1].words, 250);
        assert!(!week.is_empty());
        let levels = week.levels();
        assert!((levels[0] - 900.0 / 1200.0).abs() < 1e-9);
        assert_eq!(levels[1], 1.0);
        assert_eq!(levels[2], 0.0);
        assert_eq!(copy::week_summary(&week), "2 days of writing · 35 minutes · 410 words");
        assert_eq!(copy::week_days(&week), "2 days of writing");
        assert_eq!(week.index_of(monday_ts), Some(0));
        assert_eq!(week.index_of(monday_ts + 86_400.0), Some(1));
        assert_eq!(week.index_of(next_monday_ts), None);
        let empty = WritingWeek::containing(monday_ts, &[], Weekday::Mon);
        assert!(empty.is_empty());
        assert_eq!(copy::week_summary(&empty), copy::EMPTY_WEEK);
    }

    #[test]
    fn sessions_persist_in_the_workspace_database_only() {
        let root = tempdir().unwrap();
        let store = tempdir().unwrap();
        let workspace = Workspace::open(root.path(), store.path()).unwrap();
        let draft = workspace.create("Draft", "", "", "hello").unwrap();
        let record = WritingSessionRecord {
            id: "11111111-1111-4111-8111-111111111111".into(),
            draft_id: draft.id.clone(),
            note_title: "Draft".into(),
            started_at: 100.0,
            ended_at: 160.5,
            seconds: 60,
            words_added: 12,
            goal: SessionGoal::Minutes(15),
            goal_reached: false,
        };
        workspace.save_writing_session(&record).unwrap();
        // Saving the same id again updates in place.
        workspace.save_writing_session(&record).unwrap();
        let sessions = workspace.writing_sessions_in(0.0, 1000.0).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0], record);
        // Sessions are not sync records and never touch the Markdown.
        assert!(workspace.sync_ledger_entries(None).unwrap_or_default().is_empty());
        assert_eq!(std::fs::read_to_string(root.path().join("Draft.md")).unwrap(), "hello");
        // Round-trip through the week helper.
        let week = workspace.writing_week(100.0, Weekday::Mon).unwrap();
        assert_eq!(week.total_words(), 12);
    }
}

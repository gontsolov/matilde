//! A headless-only scene for the changelog video pipeline (`scripts/changelog-videos.py`).
//! The video script passes the sample notes in `MATILDE_FILM_STATE`; normal launches never read it.
//! Nothing here changes how Matilde looks or behaves for someone writing.

use std::sync::OnceLock;

use chrono::{DateTime, Local, TimeZone};
use serde::Deserialize;

use crate::model::{Screen, State, film_note};

#[derive(Deserialize)]
struct Film {
    #[serde(default)]
    notes: Vec<FilmNote>,
    #[serde(default)]
    active: usize,
    screen: Option<String>,
    theme: Option<String>,
    /// Seeds the focus that a scene opens with: "body-end", "body-start" or "title".
    focus: Option<String>,
    /// Blank lines above the writing, so a short note sits in the film's house margins.
    lead: Option<u8>,
}

#[derive(Deserialize)]
struct FilmNote {
    title: String,
    #[serde(default)]
    goal: String,
    body: String,
    #[serde(default)]
    folder: String,
    #[serde(default)]
    edited: Option<String>,
}

/// The sample state for `--scene film`, or an empty one when no film script is given.
pub(crate) fn scene() -> State {
    let Some(path) = std::env::var_os("MATILDE_FILM_STATE") else { return State::default() };
    let Ok(text) = std::fs::read_to_string(&path) else { return State::default() };
    let Ok(film) = serde_json::from_str::<Film>(&text) else { return State::default() };
    let mut s = State::default();
    s.screen = match film.screen.as_deref() {
        Some("home") => Screen::Home,
        Some("welcome") => Screen::Welcome,
        _ => Screen::Editor,
    };
    s.theme_override = Some(film.theme.as_deref() == Some("dark"));
    let active = film.active.min(film.notes.len().saturating_sub(1));
    let lead = film.lead.unwrap_or(0).min(6) as usize;
    s.notes = film
        .notes
        .into_iter()
        .enumerate()
        .map(|(id, note)| {
            let body = if id == active && lead > 0 {
                format!("{}{}", "\n".repeat(lead * 2), note.body)
            } else {
                note.body
            };
            let mut made = film_note(id, &note.title, &note.goal, &body, &note.folder);
            if let Some(edited) = note.edited {
                made.edited = edited;
            }
            made
        })
        .collect();
    s.active = active;
    s.next_id = s.notes.len();
    s.folders = vec![String::new()];
    for folder in s.notes.iter().map(|note| note.folder.clone()) {
        if !folder.is_empty() && !s.folders.contains(&folder) {
            s.folders.push(folder);
        }
    }
    if let Some(note) = s.notes.get_mut(s.active) {
        match film.focus.as_deref() {
            Some("body-end") => {
                let end = note.body.text.len();
                note.body.focused = true;
                note.body.set_selection(end, end);
            }
            Some("body-start") => {
                note.body.focused = true;
                note.body.set_selection(0, 0);
            }
            Some("title") => {
                note.title.focused = true;
            }
            _ => {}
        }
    }
    s
}

/// A fixed second for film renders so the seal's date and relative timestamps never change the
/// output from one day to the next. `None` for every ordinary run.
pub(crate) fn fixed_now() -> Option<i64> {
    static FIXED: OnceLock<Option<i64>> = OnceLock::new();
    *FIXED.get_or_init(|| std::env::var("MATILDE_FILM_NOW").ok()?.trim().parse::<i64>().ok())
}

/// The wall clock `finished` uses for the year in the seal; the film script may pin it.
pub(crate) fn local_now() -> DateTime<Local> {
    match fixed_now() {
        Some(seconds) => Local.timestamp_opt(seconds, 0).single().unwrap_or_else(Local::now),
        None => Local::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_script_gives_the_ordinary_default_state() {
        // Env is process-wide; only assert the parser helpers when unset.
        if std::env::var_os("MATILDE_FILM_STATE").is_none() {
            assert_eq!(scene().screen, Screen::Home);
        }
    }

    #[test]
    fn film_notes_keep_their_title_goal_body_and_folder() {
        let note = film_note(0, "Winter in Berlin", "A quiet essay", "Nobody moves to Berlin for the winter.", "Essays");
        assert_eq!(note.title.text, "Winter in Berlin");
        assert_eq!(note.goal.text, "A quiet essay");
        assert_eq!(note.body.text, "Nobody moves to Berlin for the winter.");
        assert_eq!(note.folder, "Essays");
        assert_eq!(note.id, 0);
    }
}

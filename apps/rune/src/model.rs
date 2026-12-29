//! In-memory note and app state for the Rune app.
//! Milestone 2 will back this with real `.md` workspace files and the Application Support SQLite store.

use rune::TextEdit;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Editor,
}

pub struct Comment {
    #[allow(dead_code)]
    pub author: String,
    pub is_matilde: bool,
    pub quote: String,
    pub messages: Vec<(String, String)>, // (speaker, text)
}

pub struct Note {
    pub id: usize,
    pub title: TextEdit,
    pub goal: TextEdit,
    pub body: TextEdit,
    pub edited: String,
    pub comments: Vec<Comment>,
}

pub struct State {
    pub screen: Screen,
    pub active: usize,
    pub notes: Vec<Note>,
    pub sidebar_open: bool,
    pub margin_open: bool,
    pub palette_open: bool,
    pub palette_query: TextEdit,
    pub reply_draft: TextEdit,
    pub next_id: usize,
    pub theme_override: Option<bool>,
}

fn body_edit(text: &str) -> TextEdit {
    TextEdit::new(text).with_return_inserts_newline(true)
}

impl Default for State {
    fn default() -> Self {
        let notes = vec![
            Note {
                id: 0,
                title: TextEdit::new("Why I Love Berlin in November"),
                goal: TextEdit::new(
                    "Capture the quiet shift in the city without sounding nostalgic",
                ),
                body: body_edit(
                    "Most people tell you to visit Berlin in June, when the canals smell like sunscreen and every park turns into a living room. They aren't wrong, exactly — they just miss the version of the city that feels *most honest*.\n\n## When the light leaves at four\n\nIn November the streets stop performing. Cafés fog up from the inside. You can walk from Kreuzberg to Mitte without hearing a single Bluetooth speaker, and the **yellow U-Bahn trains** look like warm lanterns cutting across the canal.\n\n> Writing gets easier when the weather stops asking you to be somewhere else.\n\nA few small rituals that keep the month bright:\n\n- Walk along the Landwehrkanal before the streetlights click on\n- Keep a real notebook beside the mug\n- [x] Draft the opening without editing\n- [ ] Tighten the closing paragraph",
                ),
                edited: "5 minutes ago".into(),
                comments: vec![
                    Comment {
                        author: "Matilde".into(),
                        is_matilde: true,
                        quote: "the streets stop performing".into(),
                        messages: vec![(
                            "Matilde".into(),
                            "Strong turn of phrase — it earns the contrast with June. Do you want one concrete sensory detail in the café sentence to anchor it?".into(),
                        )],
                    },
                    Comment {
                        author: "Note to self".into(),
                        is_matilde: false,
                        quote: "yellow U-Bahn trains look like warm lanterns".into(),
                        messages: vec![(
                            "You".into(),
                            "Keep this image — maybe tie it back to the closing line.".into(),
                        )],
                    },
                ],
            },
            Note {
                id: 1,
                title: TextEdit::new("On Writing Without Slop"),
                goal: TextEdit::new(
                    "Explain why AI should challenge a draft, never replace the writer",
                ),
                body: body_edit(
                    "A good editor never grabs the pen out of your hand. They sit across the table, tap a paragraph in the margin, and ask what you *actually* meant.\n\n## The cost of smooth sentences\n\nWhen a machine writes three smooth paragraphs for you, **the draft gets longer while your thinking gets thinner**. The sentences look finished before the idea has even survived a single honest question.\n\n1. Start from a messy paragraph in your own voice\n2. Ask for pushback, not replacement prose\n3. Keep every rewrite behind an explicit choice",
                ),
                edited: "2 hours ago".into(),
                comments: vec![Comment {
                    author: "Matilde".into(),
                    is_matilde: true,
                    quote: "the draft gets longer while your thinking gets thinner".into(),
                    messages: vec![(
                        "Matilde".into(),
                        "Clear thesis. Consider leading with this sentence or echoing it at the end so the piece lands on a single beat.".into(),
                    )],
                }],
            },
            Note {
                id: 2,
                title: TextEdit::new("Notes on Quiet Tools"),
                goal: TextEdit::new("Sketch design principles for software that respects attention"),
                body: body_edit(
                    "Software rarely trusts silence. Every toolbar wants a badge, every empty space wants a prompt, and every save wants a toast.\n\nA notebook doesn't congratulate you for opening it. It just lies flat on the desk with good paper and waits. Even plain `Markdown` files stay readable twenty years later — see [matilde.page](https://matilde.page) for the full philosophy.",
                ),
                edited: "Yesterday".into(),
                comments: vec![],
            },
        ];

        Self {
            screen: Screen::Home,
            active: 0,
            notes,
            sidebar_open: true,
            margin_open: true,
            palette_open: false,
            palette_query: TextEdit::new(""),
            reply_draft: TextEdit::new(""),
            next_id: 3,
            theme_override: None,
        }
    }
}

impl State {
    pub fn open_note(&mut self, index: usize) {
        if index < self.notes.len() {
            self.active = index;
            self.screen = Screen::Editor;
            self.palette_open = false;
        }
    }

    pub fn create_note(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        self.notes.insert(
            0,
            Note {
                id,
                title: TextEdit::new("Untitled"),
                goal: TextEdit::new(""),
                body: body_edit(""),
                edited: "Just now".into(),
                comments: vec![],
            },
        );
        self.active = 0;
        self.screen = Screen::Editor;
        self.palette_open = false;
    }

    pub fn submit_reply(&mut self) {
        let msg = self.reply_draft.text.trim().to_string();
        if msg.is_empty() {
            return;
        }
        if let Some(note) = self.notes.get_mut(self.active) {
            if let Some(first) = note.comments.first_mut() {
                first.messages.push(("You".into(), msg));
            } else {
                note.comments.push(Comment {
                    author: "Note to self".into(),
                    is_matilde: false,
                    quote: "Draft margin".into(),
                    messages: vec![("You".into(), msg)],
                });
            }
        }
        self.reply_draft = TextEdit::new("");
    }
}

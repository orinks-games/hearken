//! A game's help document read out a section at a time. The document is
//! compiled into the game, so help works before any data folder exists.

use crate::ctx::Ctx;
use crate::game::Game;
use crate::menu::{Menu, MenuCore, MenuItem};

/// One `## ` heading and the prose under it, joined into one line.
pub struct Section {
    pub title: String,
    pub body: String,
}

/// Split a Markdown document on `## ` headings. Anything before the first
/// one (the document's own title) is not a section. Other headings inside
/// a section keep their words and lose their `#` marks.
pub fn sections(doc: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for line in doc.lines() {
        match line.strip_prefix("## ") {
            Some(title) => out.push(Section {
                title: title.trim().to_string(),
                body: String::new(),
            }),
            None => {
                let Some(current) = out.last_mut() else {
                    continue;
                };
                let line = line.trim().trim_start_matches('#').trim_start();
                if line.is_empty() {
                    continue;
                }
                if !current.body.is_empty() {
                    current.body.push(' ');
                }
                current.body.push_str(line);
            }
        }
    }
    out
}

pub struct HelpScreen<G: Game> {
    menu: MenuCore<Self, G>,
    doc: &'static str,
    /// The document read while the player is on the touch screen.
    touch_doc: Option<&'static str>,
}

impl<G: Game> HelpScreen<G> {
    pub fn new(doc: &'static str) -> Self {
        HelpScreen {
            menu: MenuCore::new("Help").with_intro_help(
                "Up and Down move between help topics, Enter reads one, Escape goes back.",
            ),
            doc,
            touch_doc: None,
        }
    }

    /// A second document for the touch screen, naming gestures where
    /// `doc` names keys. Read in its place while the player is on the
    /// touch screen (`Ctx::uses_touch`).
    pub fn with_touch(mut self, doc: &'static str) -> Self {
        self.touch_doc = Some(doc);
        self
    }
}

impl<G: Game> Menu for HelpScreen<G> {
    type Game = G;

    fn name(&self) -> &'static str {
        "help"
    }

    fn menu(&self) -> &MenuCore<Self, G> {
        &self.menu
    }

    fn menu_mut(&mut self) -> &mut MenuCore<Self, G> {
        &mut self.menu
    }

    fn build_items(&mut self, ctx: &mut Ctx<G>) -> Vec<MenuItem<Self, G>> {
        let doc = match self.touch_doc {
            Some(touch) if ctx.uses_touch() => touch,
            _ => self.doc,
        };
        sections(doc)
            .into_iter()
            .map(|section| {
                let body = section.body;
                MenuItem::new(section.title, move |_s: &mut Self, ctx: &mut Ctx<G>| {
                    ctx.say(body.clone())
                })
                .help("Press Enter to hear this topic.")
            })
            .collect()
    }
}

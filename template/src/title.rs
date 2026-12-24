use hearken::menu::{Menu, MenuCore, MenuItem};
use hearken::screens::{HelpScreen, SettingsScreen};
use hearken::{platform, Ctx};

use crate::{HelloGame, Practice, HELP, HELP_TOUCH};

pub struct Title {
    menu: MenuCore<Self, HelloGame>,
}

impl Title {
    pub fn new() -> Self {
        Title {
            menu: MenuCore::new("Hello Hearken"),
        }
    }
}

impl Default for Title {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu for Title {
    type Game = HelloGame;

    fn name(&self) -> &'static str {
        "title"
    }

    fn menu(&self) -> &MenuCore<Self, HelloGame> {
        &self.menu
    }

    fn menu_mut(&mut self) -> &mut MenuCore<Self, HelloGame> {
        &mut self.menu
    }

    fn build_items(&mut self, _ctx: &mut Ctx<HelloGame>) -> Vec<MenuItem<Self, HelloGame>> {
        let mut items = vec![
            MenuItem::new("Play", |_s: &mut Self, ctx: &mut Ctx<HelloGame>| {
                ctx.push(Practice::new())
            })
            .help("Go to the practice room."),
        ];
        #[cfg(feature = "online")]
        if _ctx.online.offers_rooms() {
            items.push(
                MenuItem::new("Play online", |_s: &mut Self, ctx: &mut Ctx<HelloGame>| {
                    ctx.push(crate::online::online_play())
                })
                .help("Pebbles against another player, by invite code or with anyone waiting."),
            );
        }
        #[cfg(feature = "live")]
        if _ctx.online.is_offered() {
            items.push(
                MenuItem::new("Harbor relay", |_s: &mut Self, ctx: &mut Ctx<HelloGame>| {
                    crate::harbor::join(ctx);
                })
                .help(
                    "Share a delivery route with other players. Sign in with a connected account.",
                ),
            );
        }
        #[cfg(feature = "lobby")]
        if _ctx.online.offers_rooms() {
            items.push(
                MenuItem::new(
                    "Lobby and friends",
                    |_s: &mut Self, ctx: &mut Ctx<HelloGame>| {
                        ctx.push(hearken::screens::PlayOnlineScreen::<HelloGame>::new());
                    },
                )
                .help("Find players, manage friends, invite someone to Pebbles or review notices."),
            );
        }
        items.extend([
            MenuItem::new("Settings", |_s: &mut Self, ctx: &mut Ctx<HelloGame>| {
                ctx.push(SettingsScreen::<HelloGame>::new())
            })
            .help("Speech, the controls, and the controller."),
            MenuItem::new("Help", |_s: &mut Self, ctx: &mut Ctx<HelloGame>| {
                ctx.push(HelpScreen::<HelloGame>::new(HELP).with_touch(HELP_TOUCH))
            })
            .help("How to play."),
        ]);
        // A phone app is left with the Home gesture, not a Quit row.
        if !platform::MOBILE {
            items.push(
                MenuItem::new("Quit", |_s: &mut Self, ctx: &mut Ctx<HelloGame>| ctx.quit())
                    .help("Close the game."),
            );
        }
        items
    }

    /// The root of the stack never pops: that would end the run with no
    /// warning.
    fn on_escape(&mut self, ctx: &mut Ctx<HelloGame>) {
        if !platform::MOBILE {
            ctx.say("Press Enter on Quit to leave.");
        }
    }
}

use super::{toggle_row, Ctx, Game, Label, MenuItem, SettingsRow, SettingsScreen};

impl<G: Game> SettingsScreen<G> {
    pub(super) fn voice_volume_row() -> SettingsRow<G> {
        fn step_voice<G: Game>(ctx: &mut Ctx<G>, delta: i32) {
            let current = i32::from(ctx.settings.online.voice_volume());
            ctx.settings.online.live_volume = Some((current + delta * 10).clamp(0, 100) as u8);
            ctx.save_settings();
        }
        SettingsRow::new(
            "live_volume",
            MenuItem::new(
                Label::dynamic(|_s: &Self, ctx: &Ctx<G>| {
                    format!("Voice chat volume: {} percent", ctx.settings.online.voice_volume())
                }),
                |s: &mut Self, ctx: &mut Ctx<G>| toggle_row(s, ctx, |ctx| {
                    ctx.settings.online.live_volume = None;
                    ctx.save_settings();
                }),
            )
            .help("Left and Right adjust other players' voices. Enter restores 80 percent. This does not turn on the microphone.")
            .adjustable(|_s: &mut Self, ctx: &mut Ctx<G>, delta| step_voice(ctx, delta)),
        )
    }
}

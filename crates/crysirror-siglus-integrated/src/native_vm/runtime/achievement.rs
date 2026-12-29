//! Best-effort local presentation of a script achievement. No Steam account is involved.
use super::CommandContext;

pub(super) fn announce(ctx: &mut CommandContext, id: &str) {
    let title =
        super::game_title::resolve_game_title(ctx.tables.gameexe.as_ref(), &ctx.project_dir);
    let body = format!("Achievement unlocked · {id}");
    // The integrated VM owns no OS window or notification helper process.
    log::info!(target: "siglus::achievement", "{title} | {body}");
    #[cfg(test)]
    EVENTS.with(|events| events.borrow_mut().push((title, body)));
}

#[cfg(test)]
thread_local! {
    pub(super) static EVENTS: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

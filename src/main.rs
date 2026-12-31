#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod browser;
mod files;
mod guard;
mod pages;
mod pane;
mod preview;
mod prompt;
mod work;

#[cfg(test)]
mod tests;

fn main() {
    pulse_ui::run("Commander", |cc, shell| {
        app::Commander::new(&cc.egui_ctx, shell)
    });
}

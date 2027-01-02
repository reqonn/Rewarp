//! An empty window made with egui, as Rewarp's is.
#![windows_subsystem = "windows"]

struct App;

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| ui.label("Hello"));
    }
}

fn main() -> eframe::Result {
    eframe::run_native("Empty window", eframe::NativeOptions::default(), Box::new(|_| Ok(Box::new(App))))
}

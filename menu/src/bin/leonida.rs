#[path = "../call.rs"] mod call;
#[path = "../engine.rs"] mod engine;
#[path = "../features/mod.rs"] mod features;
#[path = "../trampoline.rs"] mod trampoline;
#[path = "../patches.rs"] mod patches;
#[path = "../game.rs"] mod game;
#[path = "../mem.rs"] mod mem;
#[path = "../native.rs"] mod native;
#[path = "../spots.rs"] mod spots;
#[path = "../ui.rs"] mod ui;

fn main() {
    ui::run();
}

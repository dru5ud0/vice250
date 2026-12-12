//! Vice250 phone menu process: owns the real feature list, reads the DualSense
//! (and the keyboard, for search) and publishes state to /dev/shm/vice250-state
//! for the in-frame Vulkan layer to draw.
//!
//! Search: '/' (or F1) enters search mode; typed characters build a query that
//! case-insensitively substring-matches the labels of the current category; a
//! leading '*' searches all 13 categories and publishes rows as "CAT: label".
//! Esc clears/exits, Backspace deletes.  The published items list is the
//! filtered one, so the layer needs no renderer change.  A side vector maps each
//! published row back to its real (category, item) pair so Cross still runs the
//! highlighted feature - including a Cross on a global-search result.
//!
//! Help: when no action result is flashing and no search is active, the footer
//! shows help_::describe(cat, selected label) for the highlighted item.
//! Config: cat / sel / visible persist in /dev/shm/vice250-menu.json - written
//! debounced (at most every 500 ms) when they change, loaded at startup and
//! clamped to the lists of this build; --reset-config deletes the file and
//! starts from defaults.

// The engine/native/features modules below are shared #[path] includes also used
// by the full gta6menu binary; this process only exercises the subset the phone
// menu needs, so dead-code lints for the unused half are not actionable here.
#![allow(dead_code)]

#[path = "../call.rs"] mod call;
#[path = "../engine.rs"] mod engine;
#[path = "../features/mod.rs"] mod features;
#[path = "../patches.rs"] mod patches;
#[path = "../game.rs"] mod game;
#[path = "../mem.rs"] mod mem;
#[path = "../native.rs"] mod native;
#[path = "../trampoline.rs"] mod trampoline;
#[path = "../spots.rs"] mod spots;
#[path = "../state_bridge.rs"] mod state_bridge;
#[path = "../../../layer/src/input.rs"] mod input;
#[path = "../kbd.rs"] mod kbd;
#[path = "../help_.rs"] mod help_;

use engine::Ctx;
use input::Event;
use std::time::{Duration, Instant};

/// How long a run result overrides the footer (search line or description).
const RESULT_FLASH: Duration = Duration::from_millis(2500);
/// Guard against a stuck key building an unbounded query.
const MAX_QUERY_CHARS: usize = 48;
/// Persistent menu state (category, selection, visibility) across restarts.
const CONFIG_PATH: &str = "/dev/shm/vice250-menu.json";
/// Config writes are debounced to at most one per this interval.
const CONFIG_SAVE: Duration = Duration::from_millis(500);

struct Menu {
    ctx: Option<Ctx>,
    cat: usize,
    sel: usize,
    scroll: usize,
    visible: bool,
    msg: String,
    ok: bool,
    status: String,
    dirty: bool,
    /// Some(query) while search is active; None is the normal menu.
    /// A leading '*' means "search every category".
    query: Option<String>,
    /// Resolved (category, item index) for every published row.
    rows: Vec<(usize, usize)>,
    /// After a run, keep its result in the footer until this instant instead of
    /// immediately re-publishing the description / search line.
    flash_until: Option<Instant>,
    /// Last (cat, sel, visible) persisted, so unchanged state costs no write.
    saved: (usize, usize, bool),
    /// Some(deadline) while a debounced CONFIG_PATH write is pending.
    save_due: Option<Instant>,
}

impl Menu {
    fn cats() -> Vec<&'static str> {
        features::categories().iter().map(|(n, _)| *n).collect()
    }

    /// Labels to publish plus the (category, item) each row resolves to.
    fn build_rows_scoped(&self, force_global: bool) -> (Vec<String>, Vec<(usize, usize)>) {
        let cats = features::categories();
        let searching = self.query.is_some();
        let (global, needle) = match self.query.as_deref() {
            Some(query) => match query.strip_prefix('*') {
                Some(rest) => (true, rest.to_ascii_lowercase()),
                None => (false, query.to_ascii_lowercase()),
            },
            None => (false, String::new()),
        };
        let global = global || force_global;
        let scope: Vec<usize> = if searching && global {
            (0..cats.len()).collect()
        } else {
            vec![self.cat]
        };
        let mut labels: Vec<String> = Vec::new();
        let mut rows: Vec<(usize, usize)> = Vec::new();
        for cat in scope {
            let items = (cats[cat].1)();
            for (index, item) in items.iter().enumerate() {
                if searching && !item.label.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                labels.push(if global {
                    format!("{}: {}", cats[cat].0, item.label)
                } else {
                    item.label.to_string()
                });
                rows.push((cat, index));
            }
        }
        // The layer ignores an empty "items " line (it would keep drawing the
        // previous list), so a zero-hit search publishes a placeholder row.
        if searching && labels.is_empty() {
            labels.push("No matches".to_string());
        }
        (labels, rows)
    }

    /// Builds the list; if a per-tab search finds nothing it retries across every
    /// category, so a query like repair works from the SELF tab too.
    fn build_rows(&self) -> (Vec<String>, Vec<(usize, usize)>) {
        let (labels, rows) = self.build_rows_scoped(false);
        if self.query.is_some() && rows.is_empty() {
            return self.build_rows_scoped(true);
        }
        (labels, rows)
    }

    /// True when the current query is global (explicit leading star, or the
    /// current tab had no matches and the search fell back to all tabs).
    fn is_global_search(&self) -> bool {
        match self.query.as_deref() {
            Some(q) if q.starts_with('*') => true,
            Some(_) => self.build_rows_scoped(false).1.is_empty(),
            None => false,
        }
    }

    /// Recompute the visible list, clamp the selection and reset scrolling.
    fn refresh_rows(&mut self) -> Vec<String> {
        let (labels, rows) = self.build_rows();
        self.rows = rows;
        if self.query.is_some() {
            self.scroll = 0;
        }
        if self.sel >= labels.len() {
            self.sel = labels.len().saturating_sub(1);
        }
        labels
    }

    fn search_line(&self, hits: usize) -> Option<String> {
        self.query.as_ref().map(|query| {
            if query.starts_with('*') || (hits > 0 && self.is_global_search()) {
                format!("search: {query}  ({hits} hits)  [ALL]")
            } else {
                format!("search: {query}  ({hits} hits)")
            }
        })
    }

    fn flash_active(&self) -> bool {
        self.flash_until
            .map(|until| Instant::now() < until)
            .unwrap_or(false)
    }

    /// One line of help for the highlighted row, looked up with the same label
    /// list that is being published.
    fn selected_help(&self, labels: &[String]) -> Option<&'static str> {
        let &(cat, _) = self.rows.get(self.sel)?;
        let label = labels.get(self.sel)?;
        let cats = Self::cats();
        let cat_name = *cats.get(cat)?;
        help_::describe(cat_name, label)
    }

    /// Clear an expired action-result flash so the description comes back.
    fn tick_flash(&mut self) {
        if self
            .flash_until
            .map(|until| Instant::now() >= until)
            .unwrap_or(false)
        {
            self.flash_until = None;
            self.dirty = true;
        }
    }

    /// Schedule a debounced config write when cat / sel / visible changed.
    fn sync_config(&mut self) {
        if self.query.is_some() {
            return; // a search selection is transient, do not persist it
        }
        if self.saved != (self.cat, self.sel, self.visible) && self.save_due.is_none() {
            self.save_due = Some(Instant::now() + CONFIG_SAVE);
        }
    }

    /// Write the config once the debounce deadline has passed.
    fn tick_config(&mut self) {
        let Some(deadline) = self.save_due else {
            return;
        };
        if Instant::now() < deadline {
            return;
        }
        self.save_due = None;
        if save_config(self.cat, self.sel, self.visible) {
            self.saved = (self.cat, self.sel, self.visible);
        }
    }

    fn publish(&mut self) {
        let cats = Self::cats();
        let items = self.refresh_rows();
        let hits = self.rows.len();
        if !self.flash_active() {
            if let Some(line) = self.search_line(hits) {
                // Search mode: the footer stays the search line.
                self.msg = line;
                self.ok = true;
            } else {
                // Normal mode: describe the highlighted item (blank when it has
                // no entry; the layer then draws its "CATEGORY - N items" line).
                self.msg = self.selected_help(&items).unwrap_or("").to_string();
                self.ok = true;
            }
        }
        let snap = state_bridge::Snapshot {
            visible: self.visible,
            cat: self.cat,
            sel: self.sel,
            scroll: self.scroll,
            cats: &cats,
            items: &items,
            msg: &self.msg,
            ok: self.ok,
            status: &self.status,
            clock: "",
        };
        let _ = state_bridge::write(&snap);
        self.dirty = false;
    }

    fn run_selected(&mut self) {
        let cats = features::categories();
        // Use the rows that are currently displayed. Rebuilding here could point
        // at a different item (lists change when toggles flip), which once ran an
        // unintended vehicle action.
        let Some(&(cat, index)) = self.rows.get(self.sel) else {
            return;
        };
        let Some(ctx) = self.ctx.as_ref() else {
            self.msg = "game not attached".into();
            self.ok = false;
            self.flash_until = Some(Instant::now() + RESULT_FLASH);
            return;
        };
        let items = (cats[cat].1)();
        let Some(item) = items.get(index) else {
            return;
        };
        let global = self
            .query
            .as_ref()
            .map(|query| query.starts_with('*'))
            .unwrap_or(false);
        let label = if global {
            format!("{}: {}", cats[cat].0, item.label)
        } else {
            item.label.to_string()
        };
        self.msg = format!("{label} ...");
        let started = Instant::now();
        match (item.run)(ctx) {
            Ok(result) => {
                self.msg = format!("{label} -> {result} [{} ms]", started.elapsed().as_millis());
                self.ok = true;
            }
            Err(error) => {
                self.msg = format!("{label} -> {error}");
                self.ok = false;
            }
        }
        // Keep the action result in the footer for a few seconds; after that
        // publish() restores the description (or the search line in search mode).
        self.flash_until = Some(Instant::now() + RESULT_FLASH);
    }

    fn refresh_status(&mut self) {
        let mut parts: Vec<String> = Vec::new();
        if let Some(ctx) = self.ctx.as_ref() {
            if let Some((x, y, z)) = ctx.pos() {
                parts.push(format!("{x:.0} {y:.0} {z:.0}"));
            }
            let veh = ctx.veh();
            if veh != 0 {
                parts.push("vehicle".into());
            }
        }
        if parts.is_empty() {
            parts.push("game not attached".into());
        }
        parts.push("Vice250".into());
        self.status = parts.join("  ·  ");
    }

    fn on_event(&mut self, event: Event) {
        let category_count = features::categories().len();
        let global = self
            .query
            .as_ref()
            .map(|query| query.starts_with('*'))
            .unwrap_or(false);
        match event {
            Event::Up => {
                if self.sel > 0 {
                    self.sel -= 1;
                }
                self.dirty = true;
            }
            Event::Down => {
                let count = self.refresh_rows().len();
                if self.sel + 1 < count {
                    self.sel += 1;
                }
                self.dirty = true;
            }
            Event::Right | Event::CategoryNext => {
                // A global search spans every tab; moving the highlight would
                // lie about what the list contains, so leave the tab alone.
                if !global && self.cat + 1 < category_count {
                    self.cat += 1;
                    self.sel = 0;
                    self.scroll = 0;
                }
                self.dirty = true;
            }
            Event::Left | Event::CategoryPrev => {
                if !global && self.cat > 0 {
                    self.cat -= 1;
                    self.sel = 0;
                    self.scroll = 0;
                }
                self.dirty = true;
            }
            Event::Confirm => {
                self.run_selected();
                self.dirty = true;
            }
            Event::Back => {
                // First O/back clears the search; the next one closes the menu.
                if self.query.is_some() {
                    self.clear_search();
                } else {
                    self.visible = false;
                }
                self.dirty = true;
            }
            Event::Toggle => {
                self.visible = !self.visible;
                self.dirty = true;
            }
            Event::None => {}
        }
    }

    fn on_key(&mut self, key: kbd::Key) {
        match key {
            kbd::Key::Char('/') => {
                if self.query.is_none() {
                    self.enter_search();
                } else {
                    self.push_char('/');
                }
            }
            kbd::Key::Char(ch) => {
                if self.query.is_some() {
                    self.push_char(ch);
                }
            }
            kbd::Key::F1 => {
                if self.query.is_none() {
                    self.enter_search();
                }
            }
            kbd::Key::Backspace => {
                if self.query.is_some() {
                    self.pop_char();
                }
            }
            kbd::Key::Escape => {
                if self.query.is_some() {
                    self.clear_search();
                } else {
                    // keyboard close: same as Circle
                    self.on_event(input::Event::Back);
                }
            }
            // keyboard mirrors the controller whenever search is not capturing text
            kbd::Key::Up if self.query.is_none() => self.on_event(input::Event::Up),
            kbd::Key::Down if self.query.is_none() => self.on_event(input::Event::Down),
            kbd::Key::Left if self.query.is_none() => self.on_event(input::Event::CategoryPrev),
            kbd::Key::Right if self.query.is_none() => self.on_event(input::Event::CategoryNext),
            kbd::Key::Enter if self.query.is_none() => self.on_event(input::Event::Confirm),
            kbd::Key::Tab => self.on_event(input::Event::Toggle),
            kbd::Key::Up | kbd::Key::Down | kbd::Key::Left | kbd::Key::Right | kbd::Key::Enter => {}
        }
    }

    fn enter_search(&mut self) {
        self.query = Some(String::new());
        self.flash_until = None;
        self.sel = 0;
        self.scroll = 0;
        self.visible = true;
        self.dirty = true;
    }

    fn push_char(&mut self, ch: char) {
        let Some(query) = self.query.as_mut() else {
            return;
        };
        if query.chars().count() < MAX_QUERY_CHARS {
            query.push(ch);
        }
        self.flash_until = None;
        self.sel = 0;
        self.scroll = 0;
        self.dirty = true;
    }

    fn pop_char(&mut self) {
        let Some(query) = self.query.as_mut() else {
            return;
        };
        if query.pop().is_some() {
            self.flash_until = None;
            self.sel = 0;
            self.scroll = 0;
            self.dirty = true;
        }
    }

    fn clear_search(&mut self) {
        self.sel = 0;
        self.scroll = 0;
        self.query = None;
        self.flash_until = None;
        self.msg.clear();
        self.ok = true;
        self.sel = 0;
        self.scroll = 0;
        self.dirty = true;
    }
}

// ---------------------------------------------------------------- config ---
//
// Persist category + selection + visibility across restarts.  /dev/shm is a
// tmpfs, so the state survives a menu restart but not a reboot - the right scope
// for a session-level UI position.  Minimal hand-rolled JSON (this crate has no
// dependencies) written atomically (tmp file + rename), and read tolerantly so a
// corrupt file just falls back to defaults.

/// Menu state restored at startup.
#[derive(Clone, Copy)]
struct SavedConfig {
    cat: usize,
    sel: usize,
    visible: bool,
}

/// Read a non-negative integer field from the flat JSON object, tolerantly.
fn json_number(text: &str, key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let rest = text[start..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Read a boolean field (accepts 1/0 and true/false), tolerantly.
fn json_flag(text: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let rest = text[start..].trim_start().strip_prefix(':')?.trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        Some(rest.starts_with('1'))
    }
}

/// Load the saved state; None when the file is missing or unreadable.
fn load_config() -> Option<SavedConfig> {
    let text = std::fs::read_to_string(CONFIG_PATH).ok()?;
    Some(SavedConfig {
        cat: json_number(&text, "cat").unwrap_or(0),
        sel: json_number(&text, "sel").unwrap_or(0),
        visible: json_flag(&text, "visible").unwrap_or(true),
    })
}

/// Atomically write {"v":1,"cat":C,"sel":S,"visible":0|1}.
fn save_config(cat: usize, sel: usize, visible: bool) -> bool {
    let body = format!(
        "{{\"v\":1,\"cat\":{cat},\"sel\":{sel},\"visible\":{}}}\n",
        if visible { 1 } else { 0 }
    );
    let tmp = format!("{CONFIG_PATH}.tmp");
    if std::fs::write(&tmp, body.as_bytes()).is_err() {
        return false;
    }
    if std::fs::rename(&tmp, CONFIG_PATH).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// The saved lists change between builds: clamp cat to the category count and
/// sel to that category's current item count.
fn apply_config(menu: &mut Menu, cfg: SavedConfig) {
    menu.visible = cfg.visible;
    let cats = features::categories();
    if cats.is_empty() {
        menu.cat = 0;
        menu.sel = 0;
        println!("Vice250 config: no categories, ignoring saved selection");
        return;
    }
    menu.cat = cfg.cat.min(cats.len() - 1);
    let items = (cats[menu.cat].1)().len();
    menu.sel = cfg.sel.min(items.saturating_sub(1));
    menu.scroll = 0;
    println!(
        "Vice250 config: loaded cat {} sel {} visible {} (saved cat {} sel {})",
        menu.cat, menu.sel, menu.visible, cfg.cat, cfg.sel
    );
}

/// Hidden debug flag for headless validation: --query "text" (or --query=text)
/// starts the process with that filter active.
fn query_arg(args: &[String]) -> Option<String> {
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "--query" && index + 1 < args.len() {
            return Some(args[index + 1].clone());
        }
        if let Some(query) = arg.strip_prefix("--query=") {
            return Some(query.to_string());
        }
        index += 1;
    }
    None
}

/// External control channel: write "toggle", "show", "hide", "up", "down",
/// "left", "right", "enter", "quit" (one per line) into /dev/shm/vice250-cmd and
/// the menu acts on it. Gives a fallback that never depends on the controller.
const CMD_PATH: &str = "/dev/shm/vice250-cmd";

/// If the game was restarted while the menu was running, attach again instead of
/// sitting there with "game not attached" until someone restarts the menu.
fn maybe_reattach(menu: &mut Menu, last: &mut Instant) {
    if menu.ctx.is_some() || last.elapsed() < std::time::Duration::from_secs(2) {
        return;
    }
    *last = Instant::now();
    if let Some(ctx) = Ctx::attach() {
        println!("Vice250: re-attached to the game");
        attach_trampoline(ctx.pid);
        menu.ctx = Some(ctx);
        menu.refresh_status();
        menu.dirty = true;
    }
}

fn poll_commands(menu: &mut Menu) -> bool {
    let text = match std::fs::read_to_string(CMD_PATH) {
        Ok(t) => t,
        Err(_) => return false,
    };
    if text.trim().is_empty() {
        return false;
    }
    let mut quit = false;
    for line in text.lines() {
        match line.trim() {
            "toggle" => menu.on_event(input::Event::Toggle),
            "show" => {
                if !menu.visible { menu.on_event(input::Event::Toggle); }
            }
            "hide" => {
                if menu.visible { menu.on_event(input::Event::Toggle); }
            }
            "up" => menu.on_event(input::Event::Up),
            "down" => menu.on_event(input::Event::Down),
            "left" => menu.on_event(input::Event::CategoryPrev),
            "right" => menu.on_event(input::Event::CategoryNext),
            "enter" | "run" => menu.on_event(input::Event::Confirm),
            "close" => menu.on_event(input::Event::Back),
            "clear" => {
                if menu.query.is_some() {
                    menu.clear_search();
                }
            }
            "quit" => quit = true,
            other => {
                if let Some(q) = other.strip_prefix("search ") {
                    menu.enter_search();
                    for ch in q.chars() {
                        menu.push_char(ch);
                    }
                }
            }
        }
    }
    let _ = std::fs::write(CMD_PATH, "");
    quit
}


/// Put menu native calls on the script-tick trampoline when it can be installed.
/// That path needs no gdb per call and cannot hit the fabricated-holder crash.
fn attach_trampoline(pid: u32) {
    if std::env::var("KYTY_VICE250_NO_TRAMP").is_ok() {
        println!("Vice250: trampoline disabled by KYTY_VICE250_NO_TRAMP (gdb path)");
        return;
    }
    if let Ok(st) = trampoline::status(pid) {
        if st.installed {
            native::install_trampoline_backend(|p, r, a| trampoline::request(p, r, a));
            println!("Vice250: trampoline already installed; native calls run in the script tick");
            return;
        }
    }
    match trampoline::install(pid) {
        Ok(_) => {
            native::install_trampoline_backend(|p, r, a| trampoline::request(p, r, a));
            println!("Vice250: trampoline installed; native calls run in the script tick");
        }
        Err(e) => println!("Vice250: trampoline not installed ({e}); using the gdb path"),
    }
}

fn detach_trampoline(pid: u32) {
    native::disable_trampoline();
    if let Err(e) = trampoline::uninstall(pid) {
        println!("Vice250: trampoline uninstall failed: {e}");
    } else {
        println!("Vice250: trampoline uninstalled");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let debug_query = query_arg(&args);
    let reset_config = args.iter().any(|arg| arg == "--reset-config");
    let ctx = Ctx::attach();
    let mut menu = Menu {
        ctx,
        cat: 0,
        sel: 0,
        scroll: 0,
        visible: true,
        msg: String::new(),
        ok: true,
        status: String::new(),
        dirty: true,
        query: debug_query,
        rows: Vec::new(),
        flash_until: None,
        saved: (0, 0, true),
        save_due: None,
    };
    if reset_config {
        let _ = std::fs::remove_file(CONFIG_PATH);
        println!("Vice250 config: --reset-config, saved state deleted");
        if save_config(menu.cat, menu.sel, menu.visible) {
            println!("Vice250 config: defaults written to {CONFIG_PATH}");
        }
    } else if let Some(cfg) = load_config() {
        apply_config(&mut menu, cfg);
        menu.saved = (menu.cat, menu.sel, menu.visible);
    }
    menu.refresh_status();
    menu.publish();
    println!("Vice250 menu process: attached={}", menu.ctx.is_some());
    if let Some(ctx) = menu.ctx.as_ref() {
        attach_trampoline(ctx.pid);
    }
    if let Some(query) = menu.query.as_deref() {
        println!(
            "Vice250 search (debug --query): {query:?} -> {} hits",
            menu.rows.len()
        );
    }

    let mut pad = input::Pad::open();
    println!("Vice250 input: {} ({})", pad.device_name(), pad.device_path());

    let mut keyboard = kbd::Keyboard::open();
    println!("Vice250 kbd: {}", keyboard.describe());
    if let Some(hint) = keyboard.hint() {
        println!("Vice250 kbd hint: {hint}");
    }

    let _ = std::fs::write(CMD_PATH, "");
    let mut last_status = Instant::now();
    let mut last_attach_try = Instant::now();
    loop {
        maybe_reattach(&mut menu, &mut last_attach_try);
        if poll_commands(&mut menu) {
            // Best-effort last write: a change may still sit inside the debounce.
            if save_config(menu.cat, menu.sel, menu.visible) {
                menu.saved = (menu.cat, menu.sel, menu.visible);
            }
            println!("Vice250: quit via command channel");
            if let Some(ctx) = menu.ctx.as_ref() {
                detach_trampoline(ctx.pid);
            }
            break;
        }
        for event in pad.poll() {
            menu.on_event(event);
        }
        for key in keyboard.poll() {
            menu.on_key(key);
        }
        if last_status.elapsed() >= Duration::from_millis(500) {
            menu.refresh_status();
            menu.dirty = true;
            last_status = Instant::now();
        }
        menu.tick_flash();
        menu.sync_config();
        menu.tick_config();
        if menu.dirty {
            menu.publish();
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

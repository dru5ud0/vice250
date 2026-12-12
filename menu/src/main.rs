mod game;
mod mem;
mod spots;

use game::{Game, Pos};
use std::io::{self, BufRead, Write};

fn usage() {
    println!(
"gta6menu — Rust mod menu for GTA VI on KytyPS5 (BC-250)

Usage:
  gta6menu info                 show pid, player ped and current position
  gta6menu list [filter]        list the 114 tested teleport spots
  gta6menu tp <n>               teleport to spot number n (1-based)
  gta6menu tp <text>            teleport to the single spot matching text
  gta6menu tp <x> <y> <z>       teleport to world coordinates
  gta6menu menu                 interactive menu (recommended)
  gta6menu undo                 restore the position before the last teleport

The game must be running and attachable (ptrace); see README.md for the launcher setup.");
}

fn attach_or_explain() -> Option<Game> {
    let pid = match mem::find_pid() {
        Some(p) => p,
        None => {
            eprintln!("Kyty is not running. Start GTA VI first.");
            return None;
        }
    };
    match Game::attach(pid) {
        Ok(g) => Some(g),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            eprintln!("Kyty (pid {pid}) is running without the ptrace helper.");
            eprintln!("Restart it with native/libptrace_any.so in LD_PRELOAD, or use the");
            eprintln!("“GTA VI (Rust Menu)” desktop entry.");
            None
        }
        Err(e) => {
            eprintln!("cannot attach to Kyty pid {pid}: {e}");
            None
        }
    }
}

fn fmt_pos(p: Pos) -> String {
    format!("{:.3}, {:.3}, {:.3}", p.x, p.y, p.z)
}

fn print_info(g: &Game) {
    println!("pid           {}", g.mem.pid);
    match g.ped_ptr() {
        Ok(ped) => {
            println!("LocalPlayerPed 0x{ped:x}");
            match g.read_pos(ped) {
                Ok(p) => println!("player        {}", fmt_pos(p)),
                Err(e) => println!("player        <{e}>"),
            }
        }
        Err(e) => println!("LocalPlayerPed <read failed: {e}>"),
    }
    match g.vehicle_ptr() {
        Ok(0) => println!("vehicle       none"),
        Ok(v) => match g.read_pos(v) {
            Ok(p) => println!("vehicle       0x{v:x}  {}", fmt_pos(p)),
            Err(e) => println!("vehicle       0x{v:x}  <{e}>"),
        },
        Err(e) => println!("vehicle       <read failed: {e}>"),
    }
}

fn find_spots(query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    spots::SPOTS
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.id.to_lowercase() == q
                || s.label.to_lowercase().contains(&q)
                || s.area.to_lowercase().contains(&q)
        })
        .map(|(i, _)| i)
        .collect()
}

fn print_spots(matches: &[usize]) {
    if matches.is_empty() {
        println!("no matching spots");
        return;
    }
    println!("  #  {:<30} {:<20} {:>10} {:>10} {:>7}", "spot", "area", "x", "y", "z");
    for &i in matches {
        let s = &spots::SPOTS[i];
        println!(
            "{:3}  {:<30} {:<20} {:>10.1} {:>10.1} {:>7.1}",
            i + 1,
            s.label,
            s.area,
            s.x,
            s.y,
            s.z
        );
    }
}

fn do_teleport(g: &Game, index: usize) {
    let s = &spots::SPOTS[index];
    println!("teleport: {} ({}) — game freezes for ~1 s while gdb runs the SetMatrix call", s.label, s.area);
    match g.teleport_gdb(s.x, s.y, s.z) {
        Ok((old, in_vehicle, applied)) => {
            println!(
                "teleport: {} ({}) {} -> {}, {}, {}{}",
                s.label,
                s.area,
                fmt_pos(old),
                s.x,
                s.y,
                s.z,
                if in_vehicle { "  [vehicle]" } else { "" }
            );
            println!("game: {applied}");
            println!("saved undo point; press p in the menu to read the new position");
        }
        Err(e) => eprintln!("teleport failed: {e}"),
    }
}

fn do_teleport_xyz(g: &Game, x: f32, y: f32, z: f32) {
    println!("teleport: game freezes for ~1 s while gdb runs the SetMatrix call");
    match g.teleport_gdb(x, y, z) {
        Ok((old, in_vehicle, applied)) => {
            println!(
                "teleport: {} -> {}, {}, {}{}",
                fmt_pos(old),
                x,
                y,
                z,
                if in_vehicle { "  [vehicle]" } else { "" }
            );
            println!("game: {applied}");
        }
        Err(e) => eprintln!("teleport failed: {e}"),
    }
}

fn cmd_tp(g: &Game, args: &[String]) {
    if args.len() == 3 {
        if let (Ok(x), Ok(y), Ok(z)) = (
            args[0].parse::<f32>(),
            args[1].parse::<f32>(),
            args[2].parse::<f32>(),
        ) {
            do_teleport_xyz(g, x, y, z);
            return;
        }
    }
    if args.len() == 1 {
        if let Ok(n) = args[0].parse::<usize>() {
            if n >= 1 && n <= spots::SPOTS.len() {
                do_teleport(g, n - 1);
                return;
            }
        }
    }
    let q = args.join(" ");
    let m = find_spots(&q);
    match m.len() {
        0 => println!("no spot matches {q:?}; use `gta6menu list`"),
        1 => do_teleport(g, m[0]),
        _ => {
            println!("{} spots match {q:?}; use the number:", m.len());
            print_spots(&m);
        }
    }
}

fn menu() {
    let Some(g) = attach_or_explain() else { return };
    println!("=== GTA VI Rust Menu ===");
    print_info(&g);
    println!();
    let all: Vec<usize> = (0..spots::SPOTS.len()).collect();
    let mut shown = all.clone();
    print_spots(&shown);
    println!();
    println!("Commands: <number> teleport · s <text> search · p position · u undo · q quit");
    println!("Note: an active mission can snap you back; teleport in free-roam.");

    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        print!("menu> ");
        io::stdout().flush().ok();
        line.clear();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t == "q" || t == "quit" || t == "exit" {
            break;
        }
        if t == "p" || t == "pos" {
            print_info(&g);
            continue;
        }
        if t == "u" || t == "undo" {
            match g.undo() {
                Ok(ent) => println!("restored the transform at 0x{ent:x}"),
                Err(e) => eprintln!("undo failed: {e}"),
            }
            continue;
        }
        if let Some(q) = t.strip_prefix("s ").or_else(|| t.strip_prefix("search ")) {
            shown = find_spots(q);
            print_spots(&shown);
            continue;
        }
        if t == "l" || t == "list" {
            shown = all.clone();
            print_spots(&shown);
            continue;
        }
        if let Ok(n) = t.parse::<usize>() {
            if n >= 1 && n <= spots::SPOTS.len() {
                do_teleport(&g, n - 1);
            } else {
                println!("number out of range (1..{})", spots::SPOTS.len());
            }
            continue;
        }
        let m = find_spots(t);
        match m.len() {
            0 => println!("no match; use a number, s <text>, or q"),
            1 => do_teleport(&g, m[0]),
            _ => {
                println!("{} matches:", m.len());
                print_spots(&m);
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        return;
    }
    match args[0].as_str() {
        "help" | "-h" | "--help" => usage(),
        "info" => {
            if let Some(g) = attach_or_explain() {
                print_info(&g);
            }
        }
        "list" => {
            let q = args[1..].join(" ");
            let m = if q.is_empty() { (0..spots::SPOTS.len()).collect() } else { find_spots(&q) };
            print_spots(&m);
        }
        "tp" | "teleport" => {
            if args.len() < 2 {
                eprintln!("usage: gta6menu tp <n|text|x y z>");
                return;
            }
            if let Some(g) = attach_or_explain() {
                cmd_tp(&g, &args[1..]);
            }
        }
        "undo" => {
            if let Some(g) = attach_or_explain() {
                match g.undo() {
                    Ok(ent) => println!("restored the transform at 0x{ent:x}"),
                    Err(e) => eprintln!("undo failed: {e}"),
                }
            }
        }
        "menu" => menu(),
        _ => {
            eprintln!("unknown command {:?}", args[0]);
            usage();
        }
    }
}
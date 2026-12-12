#[path = "../call.rs"] mod call;
#[path = "../mem.rs"] mod mem;
#[path = "../native.rs"] mod native;

use call::Act;

#[path = "../trampoline.rs"] mod trampoline;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: gtavicall heal|wanted <n>|wup|wdown|weather|hour <h>|repair|god|godoff|nofall|vehgod|nat <handler_hex> [args...]");
        return;
    }
    let pid_opt = mem::find_pid();
    let n = |i: usize| args.get(i).and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
    if args[0] == "tramp" {
        let sub = args.get(1).map(|s| s.as_str()).unwrap_or("help");
        let needs_game = !matches!(sub, "selftest" | "stub" | "dumpstub" | "scripts" | "help");
        if needs_game && pid_opt.is_none() { eprintln!("Kyty is not running."); return; }
        let pid = pid_opt.unwrap_or(0);
        let parse_u64 = |s: &str| -> u64 {
            let t = s.trim();
            if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                u64::from_str_radix(h, 16).unwrap_or(0)
            } else {
                t.parse::<u64>().unwrap_or(0)
            }
        };
        match sub {
            "selftest" | "stub" => {
                match trampoline::static_check() {
                    Ok(lines) => { for l in lines { println!("{l}"); } }
                    Err(e) => { eprintln!("static check FAILED: {e}"); std::process::exit(1); }
                }
                for l in trampoline::lint_gdb_scripts() { println!("{l}"); }
            },
            "dumpstub" => {
                let st = trampoline::build_stub();
                let out = args.get(2).cloned().unwrap_or_else(|| "/tmp/tramp_stub.bin".to_string());
                match std::fs::write(&out, &st.bytes) {
                    Ok(()) => println!("TRAMP-STUB-WRITTEN {out} bytes={}", st.bytes.len()),
                    Err(e) => eprintln!("failed to write {out}: {e}"),
                }
                for l in trampoline::static_check().unwrap_or_default() { println!("{l}"); }
            },
            "scripts" => {
                let dir = args.get(2).cloned().unwrap_or_else(|| "/tmp".to_string());
                match trampoline::write_gdb_scripts(&dir) {
                    Ok(paths) => { for p in paths { println!("TRAMP-GDBSCRIPT-WRITTEN {p}"); } }
                    Err(e) => { eprintln!("failed to write gdb scripts: {e}"); std::process::exit(1); }
                }
                for l in trampoline::lint_gdb_scripts() { println!("{l}"); }
            },
            "check" => match trampoline::preflight(pid) {
                Ok(pf) => {
                    for l in pf.lines() { println!("TRAMP-PREFLIGHT {l}"); }
                    if !pf.ready() { eprintln!("preflight: NOT READY to install"); std::process::exit(1); }
                }
                Err(e) => { eprintln!("preflight failed: {e}"); std::process::exit(1); }
            },
            "status" => match trampoline::status(pid) {
                Ok(st) => println!("TRAMP-STATUS {}", st.summary()),
                Err(e) => eprintln!("status failed: {e}"),
            },
            "install" => match trampoline::install(pid) {
                Ok(text) => {
                    for l in text.lines() { if l.trim_start().starts_with("TRAMP-") { println!("{}", l.trim()); } }
                    match trampoline::status(pid) {
                        Ok(st) => println!("TRAMP-STATUS {}", st.summary()),
                        Err(e) => eprintln!("status failed: {e}"),
                    }
                }
                Err(e) => { eprintln!("install FAILED: {e}"); std::process::exit(1); }
            },
            "uninstall" => match trampoline::uninstall(pid) {
                Ok(text) => {
                    for l in text.lines() { if l.trim_start().starts_with("TRAMP-") { println!("{}", l.trim()); } }
                    match trampoline::status(pid) {
                        Ok(st) => println!("TRAMP-STATUS {}", st.summary()),
                        Err(e) => eprintln!("status failed: {e}"),
                    }
                }
                Err(e) => { eprintln!("uninstall FAILED: {e}"); std::process::exit(1); }
            },
            "rva" => {
                // call an arbitrary guest function by RVA (engine functions, not only natives)
                let Some(rs) = args.get(2) else { eprintln!("usage: gtavicall tramp rva <rva> [u64 args...]"); return; };
                let rva = parse_u64(rs) as u32;
                let vals: Vec<u64> = args[3..].iter().map(|s| parse_u64(s)).collect();
                let t = std::time::Instant::now();
                match trampoline::request(pid, rva, &vals) {
                    Ok(v) => println!("TRAMP-RVA rva={rva:#x} argc={} lo={:#x} hi={:#x} elapsed_ms={}", vals.len(), v as u64, (v >> 64) as u64, t.elapsed().as_millis()),
                    Err(e) => { eprintln!("request FAILED: {e}"); std::process::exit(1); }
                }
            },
            "call" => {
                let Some(hs) = args.get(2) else { eprintln!("usage: gtavicall tramp call <hash> [u64 args...]"); return; };
                let hash = parse_u64(hs);
                let vals: Vec<u64> = args[3..].iter().map(|s| parse_u64(s)).collect();
                let Some(rva) = native::handler(hash) else { eprintln!("native {hash:#018x} is not in the handler table"); return; };
                let t = std::time::Instant::now();
                match trampoline::request(pid, rva, &vals) {
                    Ok(v) => println!("TRAMP-RET hash={hash:#018x} handler_rva={rva:#x} argc={} lo={:#x} hi={:#x} u128={v} elapsed_ms={}", vals.len(), v as u64, (v >> 64) as u64, t.elapsed().as_millis()),
                    Err(e) => { eprintln!("request FAILED: {e}"); std::process::exit(1); }
                }
            },
            "ent" => {
                let Some(hs) = args.get(2) else { eprintln!("usage: gtavicall tramp ent <hash> [extra u64 args...]"); return; };
                let hash = parse_u64(hs);
                let extra: Vec<u64> = args[3..].iter().map(|s| parse_u64(s)).collect();
                let Some(rva) = native::handler(hash) else { eprintln!("native {hash:#018x} is not in the handler table"); return; };
                let pref = match trampoline::request_hash(pid, native::PLAYER_PED_ID, &[]) {
                    Ok(v) => v,
                    Err(e) => { eprintln!("PLAYER_PED_ID request FAILED: {e}"); std::process::exit(1); }
                };
                println!("TRAMP-PED lo={:#x} hi={:#x}", pref as u64, (pref >> 64) as u64);
                let mut vals = vec![pref as u64, (pref >> 64) as u64];
                vals.extend_from_slice(&extra);
                let t = std::time::Instant::now();
                match trampoline::request(pid, rva, &vals) {
                    Ok(v) => println!("TRAMP-RET hash={hash:#018x} handler_rva={rva:#x} argc={} lo={:#x} hi={:#x} u128={v} elapsed_ms={}", vals.len(), v as u64, (v >> 64) as u64, t.elapsed().as_millis()),
                    Err(e) => { eprintln!("ent request FAILED: {e}"); std::process::exit(1); }
                }
            },
            "lookup" => {
                let Some(hs) = args.get(2) else { eprintln!("usage: gtavicall tramp lookup <model-hash>"); return; };
                let hash = parse_u64(hs);
                if let Err(e) = trampoline::spawn_cmd_lookup(pid, hash) { eprintln!("lookup FAILED: {e}"); std::process::exit(1); }
            },
            "scratch" => {
                if let Err(e) = trampoline::spawn_cmd_scratch(pid) { eprintln!("scratch FAILED: {e}"); std::process::exit(1); }
            },
            "thunk" => {
                if let Err(e) = trampoline::spawn_cmd_thunk(pid) { eprintln!("thunk FAILED: {e}"); std::process::exit(1); }
            },
            "sysv" => {
                let Some(rs) = args.get(2) else { eprintln!("usage: gtavicall tramp sysv <rva> [u64 args...]"); return; };
                let rva = parse_u64(rs);
                let vals: Vec<u64> = args[3..].iter().map(|s| parse_u64(s)).collect();
                if let Err(e) = trampoline::spawn_cmd_sysv(pid, rva, &vals) { eprintln!("sysv FAILED: {e}"); std::process::exit(1); }
            },
            "spawn" => {
                // Thin wrapper: install the hook if this process has to, run the
                // spawn sequence (all requests, no gdb), optionally uninstall again.
                let Some(hs) = args.get(2) else { eprintln!("usage: gtavicall tramp spawn <model-hash> [--uninstall]"); return; };
                let hash = parse_u64(hs);
                let want_uninstall = args.iter().any(|a| a == "--uninstall");
                let mut opts = trampoline::SpawnOptions::default();
                if args.iter().any(|a| a == "--warp") { opts.warp = true; }
                if args.iter().any(|a| a == "--no-ground") { opts.ground = false; }
                let installed_now = match trampoline::status(pid) {
                    Ok(st) if st.installed => {
                        println!("TRAMP-SPAWN hook already installed site={}", trampoline::hex(&st.site_bytes));
                        false
                    }
                    Ok(_) => {
                        println!("TRAMP-SPAWN installing hook (single gdb pause)");
                        match trampoline::install(pid) {
                            Ok(text) => {
                                for l in text.lines() {
                                    let t = l.trim();
                                    if t.starts_with("TRAMP-") && !t.starts_with("TRAMP-STATUS") { println!("{t}"); }
                                }
                                true
                            }
                            Err(e) => { eprintln!("TRAMP-SPAWN FAIL install: {e}"); std::process::exit(1); }
                        }
                    }
                    Err(e) => { eprintln!("TRAMP-SPAWN FAIL status: {e}"); std::process::exit(1); }
                };
                match trampoline::spawn_vehicle_verbose_with(pid, hash, opts) {
                    Ok(handle) => {
                        println!("TRAMP-SPAWN CLI OK hash={hash:#018x} handle={handle:#x}");
                        if installed_now && want_uninstall {
                            match trampoline::uninstall(pid) {
                                Ok(text) => for l in text.lines() {
                                    let t = l.trim();
                                    if t.starts_with("TRAMP-") && !t.starts_with("TRAMP-STATUS") { println!("{t}"); }
                                },
                                Err(e) => { eprintln!("TRAMP-SPAWN FAIL uninstall: {e}"); std::process::exit(1); }
                            }
                        } else if installed_now {
                            println!("TRAMP-SPAWN note: hook left installed (pass --uninstall to restore the site)");
                        }
                    }
                    Err(e) => {
                        eprintln!("TRAMP-SPAWN FAIL {e}");
                        if installed_now {
                            match trampoline::uninstall(pid) {
                                Ok(_) => println!("TRAMP-SPAWN cleanup uninstalled (we installed it for this call)"),
                                Err(e) => eprintln!("TRAMP-SPAWN cleanup uninstall FAILED: {e}"),
                            }
                        }
                        std::process::exit(1);
                    }
                }
            },
            "model" => {
                // install the hook only if this process has to, then queue the
                // player-model change on the script tick and verify it.
                let Some(hs) = args.get(2) else { eprintln!("usage: gtavicall tramp model <ped-model-hash> [--uninstall]"); return; };
                let hash = parse_u64(hs);
                let want_uninstall = args.iter().any(|a| a == "--uninstall");
                let installed_now = match trampoline::status(pid) {
                    Ok(st) if st.installed => {
                        println!("TRAMP-MODEL hook already installed site={}", trampoline::hex(&st.site_bytes));
                        false
                    }
                    Ok(_) => {
                        println!("TRAMP-MODEL installing hook (single gdb pause)");
                        match trampoline::install(pid) {
                            Ok(text) => {
                                for l in text.lines() {
                                    let t = l.trim();
                                    if t.starts_with("TRAMP-") && !t.starts_with("TRAMP-STATUS") { println!("{t}"); }
                                }
                                true
                            }
                            Err(e) => { eprintln!("TRAMP-MODEL FAIL install: {e}"); std::process::exit(1); }
                        }
                    }
                    Err(e) => { eprintln!("TRAMP-MODEL FAIL status: {e}"); std::process::exit(1); }
                };
                match trampoline::cmd_set_player_model(pid, hash) {
                    Ok(()) => {
                        if installed_now && want_uninstall {
                            match trampoline::uninstall(pid) {
                                Ok(text) => for l in text.lines() {
                                    let t = l.trim();
                                    if t.starts_with("TRAMP-") && !t.starts_with("TRAMP-STATUS") { println!("{t}"); }
                                },
                                Err(e) => { eprintln!("TRAMP-MODEL FAIL uninstall: {e}"); std::process::exit(1); }
                            }
                        } else if installed_now {
                            println!("TRAMP-MODEL note: hook left installed (pass --uninstall to restore the site)");
                        }
                    }
                    Err(e) => {
                        eprintln!("TRAMP-MODEL FAIL {e}");
                        if installed_now {
                            match trampoline::uninstall(pid) {
                                Ok(_) => println!("TRAMP-MODEL cleanup uninstalled (we installed it for this call)"),
                                Err(e) => eprintln!("TRAMP-MODEL cleanup uninstall FAILED: {e}"),
                            }
                        }
                        std::process::exit(1);
                    }
                }
            },
            _ => eprintln!("usage: gtavicall tramp selftest|scripts [dir]|check|status|install|uninstall|call <hash> [args...]|ent <hash> [extra...]|lookup <hash>|scratch|thunk|sysv <rva> [args...]|spawn <hash>|model <ped-hash>"),
        }
        return;
    }
    if args[0] == "patch" {
        let parse = |s: &str| -> u64 {
            let t = s.trim();
            if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                u64::from_str_radix(h, 16).unwrap_or(0)
            } else {
                t.parse::<u64>().unwrap_or(0)
            }
        };
        let Some(pid) = pid_opt else { eprintln!("Kyty is not running."); return; };
        match args.get(1).map(|s| s.as_str()) {
            Some("read") => {
                let Some(a) = args.get(2) else { eprintln!("usage: gtavicall patch read <guest-addr>"); return; };
                let addr = parse(a);
                match trampoline::read_guest_byte(pid, addr) {
                    Ok(b) => println!("TRAMP-PATCH read addr={addr:#x} byte={b:#04x}"),
                    Err(e) => { eprintln!("TRAMP-PATCH FAIL read {e}"); std::process::exit(1); }
                }
            }
            Some("write") => {
                let (Some(a), Some(o), Some(n)) = (args.get(2), args.get(3), args.get(4)) else {
                    eprintln!("usage: gtavicall patch write <guest-addr> <expected-old-hex> <new-hex>");
                    return;
                };
                let (addr, old, new) = (parse(a), parse(o) as u8, parse(n) as u8);
                match trampoline::patch_byte(pid, addr, old, new) {
                    Ok(b) => println!("TRAMP-PATCH write addr={addr:#x} old={old:#04x} new={new:#04x} observed={b:#04x}"),
                    Err(e) => { eprintln!("TRAMP-PATCH FAIL write {e}"); std::process::exit(1); }
                }
            }
            Some("revert") => {
                let (Some(a), Some(p), Some(o)) = (args.get(2), args.get(3), args.get(4)) else {
                    eprintln!("usage: gtavicall patch revert <guest-addr> <expected-patched-hex> <original-hex>");
                    return;
                };
                let (addr, patched, orig) = (parse(a), parse(p) as u8, parse(o) as u8);
                match trampoline::patch_byte_revert(pid, addr, patched, orig) {
                    Ok(b) => println!("TRAMP-PATCH revert addr={addr:#x} patched={patched:#04x} original={orig:#04x} observed={b:#04x}"),
                    Err(e) => { eprintln!("TRAMP-PATCH FAIL revert {e}"); std::process::exit(1); }
                }
            }
            _ => eprintln!("usage: gtavicall patch read <addr> | write <addr> <old> <new> | revert <addr> <patched> <original>"),
        }
        return;
    }
    let Some(pid) = pid_opt else { eprintln!("Kyty is not running."); return; };
    if args[0] == "gs" {
        let h = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).unwrap_or(0);
        let vals: Vec<native::Arg> = args[2..].iter().map(|s| native::Arg::U(s.parse::<u64>().unwrap_or(0))).collect();
        match native::call_hash_gs(pid, h, &vals) {
            Ok(out) => { for l in out.lines() { if l.starts_with("KYTY-") { println!("{l}"); } } }
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    if args[0] == "batchtest" {
        let h = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).unwrap_or(0);
        let mut calls: Vec<native::BatchCall> = Vec::new();
        for _ in 0..12 {
            match native::handler(h) {
                Some(rva) => calls.push(native::BatchCall { rva, args: vec![] }),
                None => { eprintln!("not in table"); return; }
            }
        }
        let t = std::time::Instant::now();
        match native::call_batch(pid, &calls) {
            Ok(v) => println!("batch of {} in {} ms -> {:?}", v.len(), t.elapsed().as_millis(), &v[..v.len().min(6)]),
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    if args[0] == "eng" {
        let rva = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).unwrap_or(0);
        let vals: Vec<u64> = args[2..].iter().map(|s| if let Some(h) = s.strip_prefix("0x") { u64::from_str_radix(h,16).unwrap_or(0) } else { s.parse::<u64>().unwrap_or(0) }).collect();
        match call::run_engine(pid, rva, &vals) {
            Ok(out) => { for l in out.lines() { if l.starts_with("KYTY-") { println!("{l}"); } } println!("ok"); }
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    if args[0] == "ent" {
        let h = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).unwrap_or(0);
        let vals: Vec<u64> = args[2..].iter().map(|s| s.parse::<u64>().unwrap_or(0)).collect();
        match native::call_entity(pid, h, &vals) {
            Ok(out) => { for l in out.lines() { if l.starts_with("KYTY-") { println!("{l}"); } } }
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    if args[0] == "nida" {
        let h = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).unwrap_or(0);
        let mut vals: Vec<native::Arg> = Vec::new();
        for a in &args[2..] {
            if let Some(t) = a.strip_prefix("s:") {
                vals.push(native::Arg::S(Box::leak(t.to_string().into_boxed_str())));
            } else {
                vals.push(native::Arg::U(a.parse::<u64>().unwrap_or(0)));
            }
        }
        match native::call_hash_args(pid, h, &vals) {
            Ok(out) => { for l in out.lines() { if l.starts_with("KYTY-") { println!("{l}"); } } }
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    if args[0] == "nid" {
        let h = u64::from_str_radix(args[1].trim_start_matches("0x"), 16).unwrap_or(0);
        let vals: Vec<u64> = args[2..].iter().map(|s| s.parse::<u64>().unwrap_or(0)).collect();
        match native::call_hash(pid, h, &vals) {
            Ok(out) => { for l in out.lines() { if l.starts_with("KYTY-") { println!("{l}"); } } }
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    if args[0] == "nat" {
        let h = u32::from_str_radix(args[1].trim_start_matches("0x"), 16).unwrap_or(0);
        let vals: Vec<u64> = args[2..].iter().map(|s| s.parse::<u64>().unwrap_or(0)).collect();
        match native::call(pid, h, &vals) {
            Ok(out) => { for l in out.lines() { if l.starts_with("KYTY-") { println!("{l}"); } } }
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    let acts: Vec<Act> = match args[0].as_str() {
        "heal" => vec![Act::HealRepair],
        "repair" => vec![Act::RepairVehicle],
        "wup" => vec![Act::WantedUp],
        "wdown" => vec![Act::WantedDown],
        "wanted" => vec![Act::SetWanted(n(1))],
        "weather" => vec![Act::NextWeather],
        "hour" => vec![Act::SetHour(n(1))],
        "god" => vec![Act::GodPed(true)],
        "godoff" => vec![Act::GodPed(false)],
        "nofall" => vec![Act::NoFall(true)],
        "nofalloff" => vec![Act::NoFall(false)],
        "vehgod" => vec![Act::GodVeh(true)],
        "vehgodoff" => vec![Act::GodVeh(false)],
        other => { eprintln!("unknown action {other}"); return; }
    };
    match call::run(pid, &acts) {
        Ok(out) => { for l in out.lines() { if l.starts_with("KYTY-") { println!("{l}"); } } println!("ok"); }
        Err(e) => eprintln!("failed: {e}"),
    }
}

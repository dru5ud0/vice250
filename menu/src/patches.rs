//! VI-Patch selection ("apply on next game start").
//!
//! Kyty's launcher passes PPSA38500.xml and treats the names listed in
//! PPSA38500.xml.enabled (one Name per line) as the patches that are ON.
//! Writing code bytes into a *running* game crashes it - verified: reverting
//! "No Vignette" live took Kyty down instantly - so this module only edits that
//! selection file. No game memory is ever touched.

use std::sync::OnceLock;

/// Directory where Kyty keeps the patch catalogue.
fn patches_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("KytyPS5-Native").join("patches")
}

fn xml_path() -> std::path::PathBuf { patches_dir().join("PPSA38500.xml") }
fn enabled_path() -> std::path::PathBuf { patches_dir().join("PPSA38500.xml.enabled") }
const HEADER: &str = "# patches of PPSA38500.xml that are on, one Name per line\n";

#[derive(Clone)]
pub struct Patch { pub name: String, pub note: String }

fn catalogue() -> &'static Vec<Patch> {
    static DB: OnceLock<Vec<Patch>> = OnceLock::new();
    DB.get_or_init(|| {
        let xml = std::fs::read_to_string(xml_path()).unwrap_or_default();
        let mut out = Vec::new();
        let mut rest = xml.as_str();
        while let Some(start) = rest.find("<Metadata") {
            let after = &rest[start..];
            let Some(end) = after.find("</Metadata>") else { break };
            let block = &after[..end];
            let head_end = block.find('>').unwrap_or(0);
            let head = &block[..head_end];
            if let Some(name) = attr(head, "Name") {
                out.push(Patch { name: name.to_string(), note: attr(head, "Note").unwrap_or("").to_string() });
            }
            rest = &after[end + 11..];
        }
        out
    })
}

fn attr<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("{key}=\"");
    let i = s.find(&pat)? + pat.len();
    let j = s[i..].find('"')? + i;
    Some(&s[i..j])
}

fn read_enabled() -> Vec<String> {
    std::fs::read_to_string(enabled_path())
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn write_enabled(names: &[String]) -> Result<(), String> {
    let mut out = String::from(HEADER);
    for n in names {
        if !catalogue().iter().any(|p| &p.name == n) {
            return Err(format!("unknown patch '{n}'"));
        }
        out.push_str(n);
        out.push('\n');
    }
    let tmp = format!("{}.tmp", enabled_path().display());
    std::fs::write(&tmp, out).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, enabled_path()).map_err(|e| e.to_string())
}

/// Toggle a patch for the next launch. File edit only, cannot crash the game.
pub fn toggle(name: &str) -> Result<String, String> {
    if !catalogue().iter().any(|p| p.name == name) {
        return Err(format!("unknown patch '{name}'"));
    }
    let mut names = read_enabled();
    let turning_on = !names.iter().any(|n| n == name);
    if turning_on {
        names.push(name.to_string());
    } else {
        names.retain(|n| n != name);
    }
    write_enabled(&names)?;
    Ok(format!(
        "{} {} - takes effect on the next game start",
        if turning_on { "enabled" } else { "disabled" },
        name
    ))
}

/// Every patch with its current selection state, sorted by name.
pub fn list() -> Vec<(String, bool)> {
    let on = read_enabled();
    let mut v: Vec<(String, bool)> = catalogue()
        .iter()
        .map(|p| (p.name.clone(), on.iter().any(|n| n == &p.name)))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

pub fn counts() -> (usize, usize) {
    (read_enabled().len(), catalogue().len())
}

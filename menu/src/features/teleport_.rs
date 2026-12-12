//! Teleport: the 114 tested safe spots.

use crate::engine::{Ctx, Item};
use crate::spots;

pub fn items() -> Vec<Item> {
    spots::SPOTS.iter().map(|s| {
        let sp = *s;
        Item::new(sp.label, move |c: &Ctx| {
            let g = c.game().ok_or("no game")?;
            match g.teleport_gdb(sp.x, sp.y, sp.z) {
                Ok(_) => Ok(format!("teleported to {}", sp.label)),
                Err(e) => Err(format!("teleport failed: {e}")),
            }
        })
    }).collect()
}

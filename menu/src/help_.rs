//! Per-item help text for the Vice250 phone menu footer.
//!
//! The Vulkan layer owns exactly one footer line, so every description is a
//! single short sentence (<= 90 chars) with no '|' or newline: state_bridge's
//! clean() would otherwise rewrite the msg line.
//!
//! Lookup is by (category, label) and the label is normalised by dropping the
//! " ON"/" OFF" suffix that features::merge_toggles() appends, so the live
//! label "God mode OFF" resolves to the "God mode" entry.  PATCHES and TELEPORT
//! have generated labels (49 patches, 114 spots) and derive their text; every
//! other category has an explicit table.  None = no help text: the menu then
//! publishes an empty footer and the layer draws its "CATEGORY / N items" line.

/// The label without the toggle state suffix ("God mode OFF" -> "God mode").
fn base(label: &str) -> &str {
    for suffix in [" ON", " OFF"] {
        if let Some(stripped) = label.strip_suffix(suffix) {
            return stripped;
        }
    }
    label
}

/// One line of help for the highlighted item, or None if it has none.
pub fn describe(cat: &str, label: &str) -> Option<&'static str> {
    let key = base(label);
    match cat.to_ascii_uppercase().as_str() {
        "SELF" => self_help(key),
        "WEAPONS" => weapons_help(key),
        "VEHICLES" => vehicles_help(key),
        "TELEPORT" => Some(spot_help(key)),
        "WORLD" => world_help(key),
        "WEATHER" => weather_help(key),
        "PATCHES" => Some(patch_help(label)),
        "ENTITY" => entity_help(key),
        "CAMERA" => camera_help(key),
        "MODELS" => models_help(key),
        "ANIMS" => anims_help(key),
        "CHAOS" => chaos_help(key),
        "EXTRA" => extra_help(key),
        _ => None,
    }
}

fn self_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "God mode" => "Invincible with all damage proofs on: cannot be damaged.",
        "Infinite health" => "Health regen x1000; re-run after damage to top up.",
        "Infinite stamina" => "Stamina never drains and recharges 100x faster.",
        "Infinite focus" => "Special ability enabled and the focus meter kept full.",
        "Never wanted" => "Police never give you a wanted level.",
        "Invisible" => "Alpha 0: invisible, but still collidable.",
        "Collision" => "Turns collision off; you can fall through the map.",
        "Freeze player" => "Freezes your position in place.",
        "Super jump" => "Unsupported on this build: no super-jump native exists.",
        "No ragdoll" => "Your ped no longer ragdolls when hit.",
        "Heal + refill armour" => "Refills health and every armour slot.",
        "Refill stamina" => "Restores the stamina bar to full.",
        "Refill focus meter" => "Fills the special-ability focus meter.",
        "Clear wanted level" => "Clears your wanted level and the police search.",
        "Wanted level: 0 (clear)" => "Sets the wanted level to 0 and clears the search.",
        "Wanted level: 1" => "Sets the wanted level to 1 star.",
        "Wanted level: 2" => "Sets the wanted level to 2 stars.",
        "Wanted level: 3" => "Sets the wanted level to 3 stars.",
        "Wanted level: 4" => "Sets the wanted level to 4 stars.",
        "Wanted level: 5" => "Sets the wanted level to 5 stars.",
        "Wanted level: 6 (max)" => "Sets the wanted level to 6 stars (the maximum).",
        "Wanted level: +1" => "Raises the wanted level by one star.",
        "Wanted level: -1" => "Lowers the wanted level by one star.",
        "Run speed UP" => "Move rate x1.8: run and walk faster.",
        "Run speed NORMAL" => "Restores the normal move rate (x1.0).",
        "Run speed SLOW" => "Move rate x0.5: slower movement.",
        "Clean player (blood/dirt/wet)" => "Clears blood, dirt and wetness from your character.",
        "Suicide" => "Clears protections and sets health to 0: kills the player.",
        "Ragdoll launch" => "Flings you 15 m/s forward and 30 m/s up.",
        _ => return None,
    })
}

fn weapons_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "Give all weapons: firearms" => "Gives every firearm in the give-table catalogue.",
        "Give all weapons: melee" => "Gives every melee weapon in the give-table catalogue.",
        "Give parachute" => "Adds a parachute to your inventory.",
        "Infinite ammo" => "Ammo never runs out on any weapon.",
        "No reload" => "The clip never empties, so you never reload.",
        "Give max ammo (current weapon)" => "Refills the equipped weapon's ammo to max.",
        "Remove all weapons" => "Empties ammo, zeroes weapon counts, equips unarmed.",
        "Explosive bullets" => "Unsupported on this build: no explosive-ammo native.",
        "One-shot kill" => "Unsupported on this build: no weapon-damage native.",
        "Show current weapon" => "Prints the equipped weapon hash and max clip.",
        _ => return None,
    })
}

fn vehicles_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "Vehicle god mode" => "The vehicle cannot be damaged or destroyed.",
        "Bulletproof tyres" => "Tyres never burst from gunfire or damage.",
        "Repair vehicle" => "Fixes body, engine, tank, wheels and undriveable state.",
        "Flip vehicle upright" => "Puts the current vehicle back on its wheels.",
        "Engine" => "Turns the current vehicle's engine on or off.",
        "Empty vehicle (everyone out)" => "Tells every occupant to leave the vehicle.",
        "Infinite fuel" => "Refills the fuel tank to full.",
        "Speed boost" => "Launches the vehicle forward at about 40 m/s.",
        "Vehicle jump" => "Adds 8 m/s of upward speed to the vehicle.",
        "Warp into nearest vehicle" => "Teleports you into the closest vehicle within 100 m.",
        "Warp into last vehicle" => "Teleports you into the last vehicle you used.",
        "Open all doors" => "Opens every door of the current vehicle.",
        "Close all doors" => "Shuts every door of the current vehicle.",
        "Delete current vehicle" => "Unsupported: DELETE_VEHICLE needs a guest scratch buffer.",
        _ => return None,
    })
}

fn world_help(key: &str) -> Option<&'static str> {
    if key.starts_with("Set hour ") {
        return Some("Sets the world clock to that hour of the day.");
    }
    Some(match key {
        "Time: freeze" => "Pauses the in-game clock.",
        "Time: add 1 hour" => "Advances the in-game clock by one hour.",
        "Game speed: normal (1x)" => "Restores normal game speed.",
        "Game speed: fast (2x)" => "Runs the game at 2x speed.",
        "Game speed: slow (0.25x)" => "Runs the game at 0.25x speed.",
        "Show clock hour (read)" => "Prints the current clock hour.",
        "Weather: next (game's next type)" => "Switches to the game's next queued weather type.",
        "Weather: clear" => "Sets clear weather.",
        "Weather: rain" => "Sets rainy weather.",
        "Weather: fog" => "Sets foggy weather.",
        "Weather: thunder" => "Sets thunderstorm weather.",
        "Weather: freeze" => "Freezes the current weather type.",
        "Weather: rain intensity max" => "Turns rain intensity up to maximum.",
        "Weather: rain intensity zero" => "Turns rain intensity down to zero.",
        "Weather: lightning at player" => "Triggers a lightning strike at your position.",
        "Show next weather type (read)" => "Prints the next weather type hash.",
        "Show rain level (read)" => "Prints the current rain level.",
        "Blackout" => "Turns the city's power off or on.",
        "Reveal map fog: 3x3 around player" => "Reveals map fog in a 3x3 area around you.",
        "Reveal map fog: player only (test)" => "Reveals map fog only around the player (test).",
        "Freeze traffic" => "Freezes all ambient traffic.",
        "Traffic density: up (2x)" => "Doubles ambient traffic density.",
        "Traffic density: normal (1x)" => "Restores normal traffic density.",
        "Traffic density: down (0.5x)" => "Halves ambient traffic density.",
        "Empty city" => "Removes ambient pedestrians and traffic.",
        "Show density globals (read)" => "Prints the game's density multiplier globals.",
        "Clear entities around player" => "Clears entities in a radius around the player.",
        "Show player position (read)" => "Prints your current world position.",
        "Show player ped ref (read)" => "Prints your ped's script reference.",
        "Money: show cash (read)" => "Prints your current cash amount.",
        "Money: read cash stacks (diag)" => "Reads and prints the cash stacks (diagnostic).",
        _ => return None,
    })
}

fn weather_help(key: &str) -> Option<&'static str> {
    if key.starts_with("Clock: ") && !key.starts_with("Clock: freeze") && !key.starts_with("Clock: unfreeze") {
        return Some("Sets the clock to that hour of the day.");
    }
    Some(match key {
        "Weather: extra sunny" => "Sets extra-sunny weather (brightest).",
        "Weather: clear" => "Sets clear weather.",
        "Weather: clouds" => "Sets cloudy weather.",
        "Weather: overcast" => "Sets overcast weather.",
        "Weather: rain" => "Sets rainy weather.",
        "Weather: thunder" => "Sets thunderstorm weather.",
        "Weather: smog" => "Sets smoggy weather.",
        "Weather: foggy" => "Sets foggy weather.",
        "Weather: snow" => "Sets snowy weather (the game's XMAS type).",
        "Weather: blizzard" => "Sets blizzard weather.",
        "Clock: freeze (pause)" => "Pauses the in-game clock.",
        "Clock: unfreeze" => "Resumes the in-game clock.",
        _ => return None,
    })
}

/// PATCHES has 49 generated labels ("<name> ON/OFF"), so the text is derived:
/// it states what pressing the row does, not what the current state is.
fn patch_help(label: &str) -> &'static str {
    if label.ends_with(" ON") {
        "Disables this game patch; takes effect on the next game start."
    } else if label.ends_with(" OFF") {
        "Enables this game patch; takes effect on the next game start."
    } else {
        "No patch catalogue found; check the launcher patch file."
    }
}

/// TELEPORT has 114 generated spot labels: describe the kind of place.
fn spot_help(label: &str) -> &'static str {
    if label.starts_with("Save spot") {
        return "Teleports you to a verified save-spot load-in point.";
    }
    for (prefix, text) in [
        ("Ammu-Nation", "Teleports you to an Ammu-Nation store."),
        ("Apartments", "Teleports you to the Vice City apartments."),
        ("Bank", "Teleports you to a bank."),
        ("Bar", "Teleports you to a bar."),
        ("Clothing store", "Teleports you to a clothing store."),
        ("Convenience store", "Teleports you to a convenience store."),
        ("Diner", "Teleports you to a diner."),
        ("Electronics store", "Teleports you to an electronics store."),
        ("Gang hangout", "Teleports you to a gang hangout."),
        ("Houses", "Teleports you to a house."),
        ("Impound lot", "Teleports you to an impound lot."),
        ("Kiosk", "Teleports you to a kiosk."),
        ("Liquor store", "Teleports you to a liquor store."),
        ("Lock-up", "Teleports you to a lock-up."),
        ("Pawn shop", "Teleports you to a pawn shop."),
        ("Payday loan store", "Teleports you to a payday loan store."),
        ("Police station", "Teleports you to a police station."),
        ("Restaurant", "Teleports you to a restaurant."),
        ("Strip club", "Teleports you to a strip club."),
        ("Warehouse", "Teleports you to a warehouse."),
    ] {
        if label.starts_with(prefix) {
            return text;
        }
    }
    "Teleports you to a named point of interest."
}

fn entity_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "God mode" => "Sets your entity invincibility on or off.",
        "Invisible" => "Hides or shows your entity.",
        "Police ignore" => "Makes the police ignore you (or not).",
        "Refill health" => "Sets your entity health to 200.",
        "Restore stamina" => "Restores the player stamina bar.",
        "Clear wanted level" => "Clears your wanted level.",
        "Show coords (native)" => "Prints your ped coordinates from a native call.",
        "Teleport forward 10 m" => "Moves the player 10 m forward.",
        _ => return None,
    })
}

fn camera_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "Teleport to waypoint" => "Teleports you to the map waypoint.",
        "Show waypoint info (diag)" => "Prints waypoint and blip diagnostics.",
        "Teleport forward 25 m" => "Moves the player 25 m forward.",
        "Save current position" => "Saves your current position in memory.",
        "Return to saved position" => "Teleports back to the saved position.",
        _ => return None,
    })
}

fn models_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "Reset to my character (revert model)" => "Reverts your ped model to the original character.",
        "Remove all weapons" => "Removes all weapons and ammo.",
        "Show my model hash" => "Prints your current model hash.",
        _ => return None,
    })
}

fn anims_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "Player state: ambient/gesture anims" => "Toggles the ambient/gesture animation state.",
        "Anim: hands up (surrender)" => "Plays the hands-up surrender reaction.",
        "Anim: cower" => "Plays the cower reaction.",
        "Anim: duck" => "Plays the duck reaction.",
        "Anim: jump" => "Plays the jump reaction.",
        "Anim: climb" => "Plays the climb reaction.",
        "Anim: sky dive" => "Plays the sky-dive reaction.",
        "Anim: pain reaction" => "Plays the pain reaction.",
        "Anim: knocked out" => "Plays the knocked-out reaction.",
        "Anim: stand still (5 s)" => "Stands still for 5 seconds.",
        "Anim: wander" => "Starts the wander task.",
        "Anim: face north" => "Turns the ped to face north.",
        "Anim: pause task (1 s)" => "Pauses the current task for 1 second.",
        "Anim: use nearest scenario point" => "Uses the nearest scenario point.",
        "Anim: stop current animation" => "Stops the current animation.",
        "Anim: unstick (clear tasks now)" => "Clears all tasks immediately (unstick).",
        "Player state: reset (tasks/anim/look)" => "Resets tasks, animation and look-at state.",
        "Player state: clear look-at + facial idle" => "Clears look-at and the facial idle animation.",
        "Anim dict: request wave/dance/sit/push-ups" => "Requests the wave/dance/sit/push-up dictionary.",
        "Anim dict: unload wave/dance/sit/push-ups" => "Unloads the wave/dance/sit/push-up dictionary.",
        "Anim dict: probe (exists/loaded/playing)" => "Probes dictionary exists/loaded/playing state.",
        "Anim: play wave (TASK_PLAY_ANIM)" => "Plays the wave animation on the player.",
        "Anim: play dance (TASK_PLAY_ANIM)" => "Plays the dance animation on the player.",
        "Anim: play sit (TASK_PLAY_ANIM)" => "Plays the sit animation on the player.",
        "Anim: play push-ups (TASK_PLAY_ANIM)" => "Plays the push-up animation on the player.",
        "Anim: play salute (TASK_PLAY_ANIM)" => "Plays the salute animation on the player.",
        "Anim natives: audit (read-only)" => "Audits the animation natives (read-only).",
        _ => return None,
    })
}

fn chaos_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "Show nearby vehicle count (read)" => "Prints how many vehicles are near you.",
        "Show nearby ped count (read)" => "Prints how many peds are near you.",
        _ => return None,
    })
}

fn extra_help(key: &str) -> Option<&'static str> {
    Some(match key {
        "Safe: player invincible" => "Turns player invincibility off (safe helper).",
        "Status: player and world summary" => "Prints a player and world summary.",
        "Info: position x y z" => "Prints your position.",
        "Info: heading in degrees" => "Prints your heading in degrees.",
        "Info: health and armour" => "Prints health and armour values.",
        "Info: wanted level and score" => "Prints wanted level and score.",
        "Info: speed and in-vehicle flag" => "Prints speed and whether you are in a vehicle.",
        "Info: player model key" => "Prints the player model key.",
        "Info: clock time and date" => "Prints the clock time and date.",
        "Info: current weather hash" => "Prints the current weather hash.",
        "Info: time scale multiplier" => "Prints the time scale multiplier.",
        "Info: density multipliers" => "Prints the density multipliers.",
        "Info: game state and life flags" => "Prints game state and life flags.",
        "Info: nearby vehicles 30/100/300 m" => "Counts nearby vehicles at 30/100/300 m.",
        "Info: nearby peds 30/100/300 m" => "Counts nearby peds at 30/100/300 m.",
        "Info: entity pools occupied" => "Prints entity pool occupancy.",
        "Info: nearest vehicle distance" => "Prints the distance to the nearest vehicle.",
        "Safe: set clock to 12:00" => "Sets the clock to 12:00 (safe helper).",
        "Safe: refill player health" => "Refills player health (safe helper).",
        _ => return None,
    })
}

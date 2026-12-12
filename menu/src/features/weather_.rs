//! Weather and clock, driven by verified natives.

use crate::engine::{joaat, Ctx, Item};

const SET_WEATHER: u64 = 0x01F6A4A5A6E8B0E5;
const SET_CLOCK_TIME: u64 = 0x04D21127C5AD3A60;
const PAUSE_CLOCK: u64 = 0x6D40C881B2E5A6F3;

fn set_weather(c: &Ctx, name: &'static str) -> Result<String, String> {
    let h = joaat(name);
    c.ok(SET_WEATHER, &[h, 1, 1, 1, 0, 0, 0])?;
    Ok(format!("weather {name}"))
}

pub fn items() -> Vec<Item> {
    let mut v: Vec<Item> = vec![
        Item::new("Weather: extra sunny", |c| set_weather(c, "EXTRASUNNY")),
        Item::new("Weather: clear", |c| set_weather(c, "CLEAR")),
        Item::new("Weather: clouds", |c| set_weather(c, "CLOUDS")),
        Item::new("Weather: overcast", |c| set_weather(c, "OVERCAST")),
        Item::new("Weather: rain", |c| set_weather(c, "RAIN")),
        Item::new("Weather: thunder", |c| set_weather(c, "THUNDER")),
        Item::new("Weather: smog", |c| set_weather(c, "SMOG")),
        Item::new("Weather: foggy", |c| set_weather(c, "FOGGY")),
        Item::new("Weather: snow", |c| set_weather(c, "XMAS")),
        Item::new("Weather: blizzard", |c| set_weather(c, "BLIZZARD")),
        Item::new("Clock: freeze (pause)", |c| { c.ok(PAUSE_CLOCK, &[1])?; Ok("clock frozen".into()) }),
        Item::new("Clock: unfreeze", |c| { c.ok(PAUSE_CLOCK, &[0])?; Ok("clock running".into()) }),
    ];
    for h in 0..24u64 {
        v.push(Item::new(HOURS[h as usize], move |c: &Ctx| {
            c.ok(SET_CLOCK_TIME, &[h, 0, 0])?;
            Ok(format!("clock {h:02}:00"))
        }));
    }
    v
}

static HOURS: [&str; 24] = [
    "Clock: 00:00", "Clock: 01:00", "Clock: 02:00", "Clock: 03:00", "Clock: 04:00", "Clock: 05:00",
    "Clock: 06:00", "Clock: 07:00", "Clock: 08:00", "Clock: 09:00", "Clock: 10:00", "Clock: 11:00",
    "Clock: 12:00", "Clock: 13:00", "Clock: 14:00", "Clock: 15:00", "Clock: 16:00", "Clock: 17:00",
    "Clock: 18:00", "Clock: 19:00", "Clock: 20:00", "Clock: 21:00", "Clock: 22:00", "Clock: 23:00",
];

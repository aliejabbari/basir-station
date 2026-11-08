//! Writes the browser preview's ground-control data: a bundled recorded run played through the real
//! core, one view whenever something changed, 90 s of it:
//!   cargo run -p station-core --example demo_ground > src/demo/ground.json

use std::sync::Arc;

use serde_json::{json, Value};
use station_core::ground::replay::{self, Replay};

/// Seven decimals are enough for a position (1 cm) and far more than anything else needs.
fn round(v: &mut Value) {
    match v {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f.fract() != 0.0 {
                    *v = json!((f * 1e7).round() / 1e7);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(round),
        Value::Object(o) => o.values_mut().for_each(round),
        _ => {}
    }
}

fn main() {
    let d = Arc::new(replay::demo::poori_board());
    let mut r = Replay::new(d.clone());
    let info = r.info("demo");
    let mut views = Vec::new();
    let (mut wall, mut run, mut feed, mut marks) = (0.0, Value::Null, Value::Null, Value::Null);
    let mut last: Option<(Option<i64>, Option<i64>, String)> = None;
    loop {
        let mut v = r.tick(wall);
        wall += 0.1;
        let rv = v.replay.take().unwrap();
        if rv.t - d.t0 > 90.0 || !rv.playing {
            break;
        }
        if run.is_null() {
            run = serde_json::to_value(&v.run).unwrap();
            feed = serde_json::to_value(&v.feed).unwrap();
            marks = serde_json::to_value(rv.marks.iter().filter(|m| m.0 - d.t0 <= 90.0).collect::<Vec<_>>()).unwrap();
        }
        let key = (v.frame.as_ref().map(|f| f.index), v.sent.as_ref().and_then(|s| s.frame_index), format!("{:?}", v.state));
        if last.as_ref() == Some(&key) && v.trail.is_empty() && !v.reset {
            continue;
        }
        last = Some(key);
        v.run = None;
        let mut j = serde_json::to_value(&v).unwrap();
        if let Some(o) = j.as_object_mut() {
            o.remove("feed");
            o.remove("run");
        }
        round(&mut j);
        views.push(json!({ "at": ((rv.t - d.t0) * 1000.0).round() / 1000.0, "v": j }));
    }
    let out = json!({ "info": info, "run": run, "feed": feed, "marks": marks, "duration": 90.0, "views": views });
    println!("{}", serde_json::to_string(&out).unwrap());
}

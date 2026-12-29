//! A phone may edit the same two chat limits as GTK. It cannot change
//! account settings, the global stop policy or the desktop display mode.
use crate::{
    Client, Phase,
    usage::{Meter, Reserve},
};
use serde_json::{Value, json};

const STALE: &str = "The task or its limits changed. Reload the budget before applying.";
type Result<T> = std::result::Result<T, &'static str>;

fn allowance(meter: Meter, display: u32) -> Value {
    // The global meter may be configured for a different foreground tab.
    let mut list = Vec::new();
    for (key, w) in meter.ordered(display) {
        if list.iter().any(|row: &Value| row["key"] == key) {
            continue;
        }
        list.push(json!({"key":key,"left":w.left(),"detail":w.detail("Codex")}));
    }
    Value::Array(list)
}

fn parse(req: &Value, state: &Value) -> Result<(Option<u64>, Option<Reserve>)> {
    if req["expected"] != *state || state["editable"] != true {
        return Err(STALE);
    }
    // Zero is the only explicit clear operation. Never treat missing,
    // negative or incorrectly typed fields as permission to clear a cap.
    let n = req["cap"]
        .as_u64()
        .filter(|n| *n <= 100_000_000)
        .ok_or("Invalid token limit")?;
    let left = req["left"]
        .as_u64()
        .filter(|n| *n <= 100)
        .ok_or("Invalid stopper")? as u32;
    let reserve = if left == 0 {
        None
    } else {
        let window = req["window"].as_i64().ok_or("Select a usage window")?;
        let r = Reserve { left, window };
        if r.data() != state["reserve"]
            && !state["windows"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["key"] == window))
        {
            return Err("No reading for that window. Reload the budget.");
        }
        Some(r)
    };
    Ok(((n > 0).then_some(n), reserve))
}

impl Client {
    pub(super) fn phone_allowance(&self) -> Value {
        allowance(self.ui.usage.meter(), self.settings.display)
    }
    pub(super) fn phone_budget(&self) -> Value {
        let c = &self.active;
        let editable = matches!(c.phase, Phase::Idle | Phase::Running)
            && !c.incoming
            && c.handoff.is_none()
            && c.retrying.is_none()
            && !(self.foreground
                && (self.ui.workspaces.editing_settings() || self.ui.usage.dragging()));
        json!({
            "windows":self.phone_allowance(), "reserve":c.budget.reserve.map(Reserve::data),
            "cap":c.budget.limit.unwrap_or(0), "used":c.budget.used, "blocked":self.blocked(),
            "policy":self.settings.mode, "editable":editable, "thread":c.id,
            "turn":c.turn,"running":c.phase==Phase::Running, "wrapping":c.handoff.is_some()
        })
    }
    pub(super) fn phone_set_budget(&mut self, req: &Value) -> Result<Value> {
        let (limit, reserve) = parse(req, &self.phone_budget())?;
        let saved = self.limit(limit, reserve);
        Ok(json!({"budget":self.phone_budget(),"saved":saved}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn current() -> Value {
        json!({"windows":[{"key":10080,"left":67},{"key":300,"left":78}],"reserve":{"window":10080,"left":57},"cap":1000,"used":200,"editable":true,"turn":"t1"})
    }
    #[test]
    fn phone_validates_both_limits_before_any_write() {
        let state = current();
        let mut req = json!({"expected":state,"window":300,"left":50,"cap":100000000});
        assert_eq!(
            parse(&req, &state),
            Ok((
                Some(100000000),
                Some(Reserve {
                    window: 300,
                    left: 50
                })
            ))
        );
        for field in ["cap", "left"] {
            for bad in [
                Value::Null,
                json!("0"),
                json!(-1),
                json!(false),
                json!(100000001),
            ] {
                let mut invalid = req.clone();
                invalid[field] = bad;
                assert!(parse(&invalid, &state).is_err());
            }
        }
        req["left"] = json!(101);
        assert!(parse(&req, &state).is_err());
        req["left"] = json!(0);
        req["cap"] = json!(0);
        assert_eq!(parse(&req, &state), Ok((None, None)));
    }
    #[test]
    fn phone_stale_turn_usage_or_desktop_change_rejected() {
        let state = current();
        let req = json!({"expected":state,"left":0,"cap":0});
        for key in ["windows", "turn", "reserve", "used", "cap", "editable"] {
            let mut changed = state.clone();
            changed[key] = Value::Null;
            assert_eq!(parse(&req, &changed), Err(STALE));
        }
        let mut locked = state;
        locked["editable"] = json!(false);
        assert_eq!(
            parse(&json!({"expected":locked,"left":0,"cap":0}), &locked),
            Err(STALE)
        );
    }
    #[test]
    fn missing_usage_can_keep_or_clear_but_never_move_stopper() {
        let mut state = current();
        state["windows"] = json!([]);
        let mut req = json!({"expected":state,"window":10080,"left":57,"cap":2000});
        assert!(parse(&req, &state).is_ok());
        req["left"] = json!(56);
        assert!(parse(&req, &state).is_err());
        req["window"] = json!(300);
        assert!(parse(&req, &state).is_err());
        req["left"] = json!(0);
        assert_eq!(parse(&req, &state), Ok((Some(2000), None)));
    }
}

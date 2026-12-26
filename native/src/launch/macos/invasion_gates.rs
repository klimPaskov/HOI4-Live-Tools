//! `hoi4_invasion_gates`: what each own naval invasion order still lacks, read from the order itself (no input, no
//! pause), and the console toggle that would skip the dominance check.
//!
//! research-1210 NAVAL-INVASION-GATES, checked against 1.20.1 (B8BF4554). The game's readiness
//! test and its tooltip (0x100912b70, the only callee of the order "ready" switch for kind 3) read, on the
//! COrderInstance of the invasion:
//! * +0x10 the convoys reserved for it ("Reserved Convoys: VAL/NEED"); NEED is summed over the assigned divisions
//!   that are not embarked (0x1001bd890 per division: ceil(convoys / 1e5)), a game computation not repeated here;
//! * +0xd8 the preparation done in hours x 1e5 (the tooltip shows hours / 24 as days); the need (0x1008fc0c0)
//!   carries the defines and the country, target and general modifiers, so it is not repeated here either;
//! * +0x11a the game's cached "can transfer" (0x1009079d0 refreshes it): every assigned division at the source
//!   province (+0xb8) and every sea region of the path controlled by our side (0x100911370), no blocked strait;
//! * +0x218 executing.
//!
//! The console's debug flag block (binding `debug.console_flags`, its byte +0x94, read at 0x100911626) makes the path
//! test skip the dominance check. A campaign never sets it: `hoi4_naval_invasion` refuses while it reads 1.
//!
//! The fields are mapped on the 1.20 code (1.20.0.0 = 1.20.1.0); on another build the read refuses (`not_mapped`).
//! Own orders only, as the battle-plan bar shows them; nothing about the enemy is read.
use super::armies;
use crate::{
    error::{Error, Result},
    memory::Reader,
    platform::Process,
    xlayout::img,
};
use serde_json::{json, Value};

pub(super) const TOOL: &str = "hoi4_invasion_gates";

/// Image key (1.19.4.1) of the console's debug flag block (binding `debug.console_flags`).
const DEBUG_FLAGS: u64 = 0x3717c28;
const DEBUG_SKIP_DOMINANCE: u64 = 0x94;

const KIND_INVASION: i32 = 3;
const CONVOYS_RESERVED: u64 = 0x10;
const SOURCE_PROVINCE: u64 = 0xb8;
const PREP_HOURS_FP: u64 = 0xd8;
const TRANSFER_OK: u64 = 0x11a;
const PATH: u64 = 0x70;
const FP: f64 = 100_000.0;

/// The 1.20 code is where the fields were checked.
fn mapped() -> bool {
    crate::builds::current()
        .is_some_and(|b| b.system == "macos" && b.game_version.starts_with("1.20."))
}

/// The console toggle that makes invasion orders skip the dominance check (true = set).
pub(super) fn skip_dominance_set(r: &Reader<'_>, image: u64) -> Result<bool> {
    let at = image + img(r.string_abi(), DEBUG_FLAGS)? + DEBUG_SKIP_DOMINANCE;
    match r.read(at, 1)?[0] {
        0 => Ok(false),
        1 => Ok(true),
        v => Err(Error::new(
            "torn_read",
            format!("debug flag byte reads {v}, neither 0 nor 1: not the mapped block"),
        )),
    }
}

/// The raw fields of one invasion order as read.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Raw {
    pub id: i32,
    pub executing: bool,
    pub convoys_reserved: i32,
    pub prep_hours_fp: i64,
    pub transfer_ok: u8,
    pub source_province: i32,
    pub landing_province: Option<i32>,
    pub divisions: usize,
}

/// One invasion order's row (pure).
pub(super) fn row(raw: &Raw) -> Result<Value> {
    if raw.transfer_ok > 1 || raw.convoys_reserved < 0 || raw.prep_hours_fp < 0 {
        return Err(Error::new(
            "torn_read",
            format!("invasion order {} outside the mapped shape", raw.id),
        ));
    }
    let days = raw.prep_hours_fp as f64 / FP / 24.0;
    Ok(
        json!({"id": raw.id, "executing": raw.executing, "divisions": raw.divisions,
        "source_province": raw.source_province, "landing_province": raw.landing_province,
        "convoys_reserved": raw.convoys_reserved,
        "preparation_days_done": (days * 10.0).round() / 10.0,
        "can_transfer": raw.transfer_ok == 1,
        "can_transfer_means": "every assigned division at the source province, every sea region of the path controlled by our side, no blocked strait (the game's own cached test)",
        "convoys_needed": null, "preparation_days_needed": null,
        "needs_reason": "the game computes both with modifiers (0x1001bd890, 0x1008fc0c0); the order's tooltip shows them"}),
    )
}

fn read_raw(r: &Reader<'_>, order: u64, id: i32, executing: bool, divisions: usize) -> Result<Raw> {
    const ORDER: crate::xlayout::Class = crate::xlayout::Class::new("COrderInstance", 0x3512bf0);
    let at = |key| crate::xlayout::mac_field(&ORDER, key).map(|offset| order + offset);
    let (_, path, n) = r.array_header(at(PATH)?)?;
    let landing = if n > 0 && n <= 4096 {
        Some(r.i32(path + 4 * (n as u64 - 1))?)
    } else {
        None
    };
    Ok(Raw {
        id,
        executing,
        divisions,
        convoys_reserved: r.i32(order + CONVOYS_RESERVED)?,
        prep_hours_fp: r.u64(at(PREP_HOURS_FP)?)? as i64,
        transfer_ok: r.read(at(TRANSFER_OK)?, 1)?[0],
        source_province: r.i32(at(SOURCE_PROVINCE)?)?,
        landing_province: landing,
    })
}

pub(super) fn call(process: &dyn Process, args: &serde_json::Map<String, Value>) -> Result<Value> {
    if let Some(k) = args.keys().next() {
        return Err(Error::new(
            "invalid_arguments",
            format!("unknown argument {k}"),
        ));
    }
    if !mapped() {
        return Err(Error::new(
            "not_mapped",
            "the invasion order's gate fields are mapped on the 1.20 code only",
        ));
    }
    super::ui::read(process, |r, image| {
        let skip = skip_dominance_set(r, image)?;
        let mut rows = Vec::new();
        for order in armies::own_orders_of_kind(r, image, KIND_INVASION)? {
            let (id, executing, divisions) = order.1;
            rows.push(row(&read_raw(r, order.0, id, executing, divisions)?)?);
        }
        Ok(
            json!({"invasions": rows, "debug_skip_dominance_check": skip,
            "campaign_note": "a campaign never sets the console toggle; hoi4_naval_invasion refuses while it is set",
            "validated": false,
            "source": "research-1210 NAVAL-INVASION-GATES, binary-read on 1.20.1; live comparison with the order tooltip pending (bed 13)"}),
        )
    })
}

pub(super) fn tool() -> Value {
    json!({"name": TOOL, "description": "Read-only: each own naval invasion order (kind 3) with what the game's own readiness test reads: convoys_reserved, preparation_days_done, can_transfer (the game's cached test: every assigned division at the source province, every sea region of the path controlled by our side, no blocked strait), executing, source and landing province; convoys_needed and preparation_days_needed are null (the game computes them with modifiers; the order tooltip shows them). debug_skip_dominance_check is the console toggle that skips the dominance test: false in any campaign (hoi4_naval_invasion refuses while it is true). 1.20 builds only (not_mapped elsewhere); validated:false until compared with the tooltip live.",
        "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invasion_row_reads_the_order_fields() {
        let raw = Raw {
            id: 7,
            executing: false,
            convoys_reserved: 12,
            prep_hours_fp: 24 * 3 * 100_000 + 50_000,
            transfer_ok: 1,
            source_province: 3366,
            landing_province: Some(6402),
            divisions: 4,
        };
        let v = row(&raw).unwrap();
        assert_eq!(v["convoys_reserved"], 12);
        assert_eq!(v["preparation_days_done"], 3.0);
        assert_eq!(v["can_transfer"], true);
        assert_eq!(v["convoys_needed"], Value::Null);
        assert_eq!(
            row(&Raw {
                transfer_ok: 7,
                ..raw.clone()
            })
            .unwrap_err()
            .code,
            "torn_read"
        );
        assert_eq!(
            row(&Raw {
                prep_hours_fp: -1,
                ..raw
            })
            .unwrap_err()
            .code,
            "torn_read"
        );
    }
}

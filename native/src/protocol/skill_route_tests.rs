//! Review REVIEW-TESTMODE-1210 finding 6: a skill's steps pass the server's entry (visibility rule, FAIR guard),
//! never the adapter's own `call`.
use super::*;
use std::cell::RefCell;

struct NoAccess;
impl crate::memory::ReadMemory for NoAccess {
    fn read(&self, _: u64, _: usize) -> Result<Vec<u8>> {
        panic!("no memory read expected")
    }
}
impl Process for NoAccess {
    fn image_base(&self) -> u64 {
        panic!("no image access expected")
    }
    fn check(&self) -> Result<()> {
        Ok(())
    }
}

struct Adapter {
    seen: std::sync::Mutex<Vec<String>>,
}
impl Commands for Adapter {
    fn tools(&self) -> Vec<Value> {
        vec![]
    }
    fn supports(&self, name: &str) -> bool {
        name == "hoi4_skill_run"
    }
    fn call(&self, _: &dyn Process, name: &str, _: &Value) -> Result<Value> {
        panic!("the adapter's own call was reached for {name}")
    }
    fn capabilities(&self) -> Value {
        json!({})
    }
    fn skill_run(
        &self,
        _process: &dyn Process,
        _args: &Value,
        call: &dyn Fn(&str, &Value) -> Result<Value>,
    ) -> Option<Result<Value>> {
        // a step that asks for every battle in the world (hidden enemy data outside testing)
        let out = RefCell::new(None);
        *out.borrow_mut() = Some(call("hoi4_battles", &json!({"all": true})));
        let r = out.into_inner().unwrap();
        self.seen
            .lock()
            .unwrap()
            .push(r.as_ref().err().map(|e| e.code).unwrap_or("ok").into());
        Some(r)
    }
}

#[test]
fn finding6_a_skill_step_passes_the_servers_visibility_rule() {
    if std::env::var_os(crate::session_mode::TEST_MODE_ENV).is_some() {
        return; // a testing session is unrestricted by design
    }
    let server = Server {
        process: Some(Box::new(NoAccess)),
        unavailable: None,
    };
    let adapter = Adapter {
        seen: std::sync::Mutex::new(vec![]),
    };
    let e = server
        .call(
            "hoi4_skill_run",
            &json!({"name": "peek", "request_id": "r", "lease_token": "t"}),
            Some(&adapter),
        )
        .unwrap_err();
    assert_eq!(e.code, "hidden_by_fog");
    assert_eq!(*adapter.seen.lock().unwrap(), vec!["hidden_by_fog"]);
}

/// F80 (live zs c5) gaps: a skill step that names a test tool, and hoi4_save_edit, in a FAIR campaign.
struct CampaignAdapter {
    plan: std::path::PathBuf,
    seen: std::sync::Mutex<Vec<String>>,
}
impl Commands for CampaignAdapter {
    fn tools(&self) -> Vec<Value> {
        vec![]
    }
    fn supports(&self, name: &str) -> bool {
        name == "hoi4_skill_run" || name == "hoi4_eval_effect" || name == "hoi4_console"
    }
    fn call(&self, _: &dyn Process, name: &str, _: &Value) -> Result<Value> {
        panic!("the adapter's own call was reached for {name}: a test tool ran in a campaign")
    }
    fn capabilities(&self) -> Value {
        json!({})
    }
    fn plan_path(&self) -> Option<std::path::PathBuf> {
        Some(self.plan.clone())
    }
    fn skill_run(
        &self,
        _process: &dyn Process,
        _args: &Value,
        call: &dyn Fn(&str, &Value) -> Result<Value>,
    ) -> Option<Result<Value>> {
        // a stored skill whose step names the effect tool (a file written by hand: validate() refuses it on save)
        let r = call(
            "hoi4_eval_effect",
            &json!({"scope": "GER", "effect": "add_political_power = 0"}),
        );
        self.seen
            .lock()
            .unwrap()
            .push(r.as_ref().err().map(|e| e.code).unwrap_or("ok").into());
        Some(r)
    }
}

fn fair_campaign(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "hoi4_f80_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    std::fs::write(&plan, r#"{"_meta":{"mode":"fair"}}"#).unwrap();
    plan
}

#[test]
fn f80_a_skill_step_naming_a_test_tool_is_refused_in_a_campaign() {
    let plan = fair_campaign("skill");
    let server = Server {
        process: Some(Box::new(NoAccess)),
        unavailable: None,
    };
    let adapter = CampaignAdapter {
        plan: plan.clone(),
        seen: std::sync::Mutex::new(vec![]),
    };
    let e = server
        .call(
            "hoi4_skill_run",
            &json!({"name": "probe", "request_id": "r", "lease_token": "t"}),
            Some(&adapter),
        )
        .unwrap_err();
    assert_eq!(e.code, "test_tool_not_in_campaign");
    assert_eq!(
        *adapter.seen.lock().unwrap(),
        vec!["test_tool_not_in_campaign"]
    );
    let dir = plan.parent().unwrap();
    assert!(crate::session_mode::marks(dir).is_empty());
    assert_eq!(
        crate::session_mode::status(Some(dir), Some(&plan))["clean_run"],
        true
    );
}

#[test]
fn f80_test_tools_called_directly_in_a_campaign_are_refused_at_the_server() {
    let plan = fair_campaign("direct");
    let server = Server {
        process: Some(Box::new(NoAccess)),
        unavailable: None,
    };
    let adapter = CampaignAdapter {
        plan: plan.clone(),
        seen: std::sync::Mutex::new(vec![]),
    };
    for (tool, args) in [
        (
            "hoi4_eval_effect",
            json!({"scope": "GER", "effect": "add_political_power = 0"}),
        ),
        ("hoi4_console", json!({"commands": ["time"]})),
        ("hoi4_save_edit", json!({"op": "copy"})),
        ("hoi4_test", json!({"op": "run"})),
    ] {
        let e = server.call(tool, &args, Some(&adapter)).unwrap_err();
        assert_eq!(e.code, "test_tool_not_in_campaign", "{tool}");
    }
    let dir = plan.parent().unwrap();
    assert!(crate::session_mode::marks(dir).is_empty());
    assert!(!dir.join("userdata").exists());
    assert_eq!(
        crate::session_mode::status(Some(dir), Some(&plan))["clean_run"],
        true
    );
}

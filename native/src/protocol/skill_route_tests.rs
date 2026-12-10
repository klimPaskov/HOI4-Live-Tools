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

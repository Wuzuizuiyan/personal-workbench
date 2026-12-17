//! H 侧 RecoveryHost 适配：把 C 的 get_turn_state/recover_tool_results/continue_turn
//! 线格式映射到受管 Node Host。协议实现归 C，本文件只做严格类型化。

use crate::pi::host::Host;
use crate::pi::recovery::{
    ContinueTurnAck, RecoverToolResultsAck, RecoverToolResultsRequest, RecoveryHost, TurnStateAck,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::time::Duration;

pub struct HostRecovery<'a> {
    pub host: &'a Host,
}

fn get_state_params() -> Value {
    json!({})
}

fn recover_params(request: &RecoverToolResultsRequest) -> Value {
    json!({
        "session_id": request.session_id,
        "turn_id": request.turn_id,
        "receipts": request.receipts,
    })
}

fn continue_params(resume: bool) -> Value {
    json!({ "resume": resume })
}

impl HostRecovery<'_> {
    fn ack<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> anyhow::Result<T> {
        let v = self.host.call(
            method,
            Some(params),
            Some(session_id),
            Some(turn_id),
            timeout,
        )?;
        serde_json::from_value(v)
            .map_err(|e| anyhow::anyhow!("{method} 响应字段不合规：{e:#}"))
    }
}

impl RecoveryHost for HostRecovery<'_> {
    fn get_turn_state(&self, session_id: &str, turn_id: &str) -> anyhow::Result<TurnStateAck> {
        self.ack(
            "get_turn_state",
            get_state_params(),
            session_id,
            turn_id,
            Duration::from_secs(20),
        )
    }

    fn recover_tool_results(
        &self,
        request: &RecoverToolResultsRequest,
    ) -> anyhow::Result<RecoverToolResultsAck> {
        self.ack(
            "recover_tool_results",
            recover_params(request),
            &request.session_id,
            &request.turn_id,
            Duration::from_secs(30),
        )
    }

    fn continue_turn(
        &self,
        session_id: &str,
        turn_id: &str,
        resume: bool,
    ) -> anyhow::Result<ContinueTurnAck> {
        self.ack(
            "continue_turn",
            continue_params(resume),
            session_id,
            turn_id,
            Duration::from_secs(45),
        )
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi::protocol;

    #[test]
    fn recovery_wire_params_are_single_level() {
        let cont = protocol::request(
            "r-cont",
            "continue_turn",
            Some(continue_params(true)),
            Some("s"),
            Some("t"),
        );
        assert_eq!(cont["params"]["resume"], true);
        assert!(cont["params"].get("params").is_none());
        assert_eq!(cont["session_id"], "s");
        assert_eq!(cont["turn_id"], "t");

        let state = protocol::request(
            "r-state",
            "get_turn_state",
            Some(get_state_params()),
            Some("s"),
            Some("t"),
        );
        assert!(state["params"].as_object().unwrap().is_empty());

        let req = RecoverToolResultsRequest {
            session_id: "s".into(),
            turn_id: "t".into(),
            receipts: vec![],
        };
        let recover = protocol::request(
            "r-recover",
            "recover_tool_results",
            Some(recover_params(&req)),
            Some("s"),
            Some("t"),
        );
        assert!(recover["params"]["receipts"].as_array().unwrap().is_empty());
    }
}

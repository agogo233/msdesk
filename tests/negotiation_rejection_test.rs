//! 鉴权成功后，桌面准入仍可能失败。验证浏览器能给出明确且不泄露占用者的提示。
//!
//! @author kongweiguang

use nndesk_domain::AccessMode;
use nndesk_protocol::{ControlMessage, FEAT_SAME_ACCOUNT_TAKEOVER, SessionTakeoverConflict};
use nndesk_web::session_auth::{
    WebConnectConfig, negotiation_rejection, takeover_conflict_payload,
};

/// 构造旧版主机在接收首个流配置之后返回的准入结果。
fn result(accepted: bool, reason: Option<&str>) -> ControlMessage {
    ControlMessage::AuthResult {
        accepted,
        reason: reason.map(str::to_owned),
        granted_mode: AccessMode::ViewOnly,
    }
}

/// 结构化冲突由握手主循环优先拦截；本函数仅透传 `AuthResult` 拒绝理由与空值默认文案。
#[test]
fn only_auth_result_failures_end_negotiation() {
    for reason in ["交互桌面已锁定或断开", "资源冲突：显示器不可用"] {
        assert_eq!(
            negotiation_rejection(&result(false, Some(reason))),
            Some(reason)
        );
    }
    for empty in [None, Some("   ")] {
        assert_eq!(
            negotiation_rejection(&result(false, empty)),
            Some("对端拒绝流协商")
        );
    }
    assert_eq!(negotiation_rejection(&result(true, None)), None);
    assert_eq!(
        negotiation_rejection(&ControlMessage::DisplayTopology(vec![])),
        None
    );
    let conflict = ControlMessage::SessionTakeoverConflict(SessionTakeoverConflict {
        holder_name: "private-device".to_owned(),
        takeover_allowed: false,
        reason: "busy".to_owned(),
    });
    assert_eq!(negotiation_rejection(&conflict), None);
}

/// 结构化接管冲突载荷：允许接管时保留占用者名供弹窗展示，禁止接管时隐藏占用者名防泄露。
#[test]
fn takeover_conflict_payload_masks_disallowed_holder_and_sanitizes_internal_reason() {
    let allowed = takeover_conflict_payload(&SessionTakeoverConflict {
        holder_name: "MacBook Pro".to_owned(),
        takeover_allowed: true,
        reason: "   ".to_owned(),
    });
    assert_eq!(allowed.code, "takeover_conflict");
    assert_eq!(allowed.holder_name, "MacBook Pro");
    assert!(allowed.takeover_allowed);
    assert_eq!(allowed.reason, "远端桌面正被其他会话占用，请稍后再试");
    assert!(allowed.message.contains("MacBook Pro"));

    let json = serde_json::to_value(&allowed).expect("payload must serialize");
    assert_eq!(json["code"], "takeover_conflict");
    assert_eq!(json["holderName"], "MacBook Pro");
    assert_eq!(json["takeoverAllowed"], true);

    let denied = takeover_conflict_payload(&SessionTakeoverConflict {
        holder_name: "private-device".to_owned(),
        takeover_allowed: false,
        reason: "internal detail".to_owned(),
    });
    assert_eq!(denied.code, "takeover_conflict");
    assert_eq!(denied.holder_name, "");
    assert!(!denied.takeover_allowed);
    assert_eq!(denied.reason, "远端桌面正被其他会话占用，请稍后再试");
    assert_eq!(denied.message, "远端桌面正被其他会话占用，请稍后再试");
}

/// 浏览器端宣告同账号接管能力位，并支持反序列化可选 `force_takeover` 标志。
#[test]
fn web_config_advertises_takeover_feature_and_builds_force_request() {
    let default_cfg: WebConnectConfig =
        serde_json::from_str(r#"{"endpoint_id":"abc"}"#).expect("default config must deserialize");
    assert!(!default_cfg.force_takeover);

    let force_cfg: WebConnectConfig =
        serde_json::from_str(r#"{"endpoint_id":"abc","force_takeover":true}"#)
            .expect("force_takeover config must deserialize");
    assert!(force_cfg.force_takeover);

    assert_eq!(
        force_cfg.build_takeover_request(),
        ControlMessage::SessionTakeoverRequest {
            force_replace_desktop: true,
        }
    );

    match force_cfg.build_peer_capabilities_ext() {
        ControlMessage::PeerCapabilitiesExt { feature_bits, .. } => {
            assert_ne!(feature_bits & FEAT_SAME_ACCOUNT_TAKEOVER, 0);
        }
        other => panic!("expected PeerCapabilitiesExt, got {other:?}"),
    }
}

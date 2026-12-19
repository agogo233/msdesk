//! 6 位数字凭据的主机鉴权方法协商与单次回退回归测试。
//!
//! @author kongweiguang

use std::sync::{Arc, atomic::Ordering};

use nndesk_mobile_core::MobileAuthKind;
use nndesk_protocol::AuthMethod;
use tempfile::tempdir;

#[allow(dead_code)]
mod common;
#[path = "common/auth_fallback_testkit.rs"]
mod testkit;

use common::NoopSessionListener;
use testkit::{AuthReply, block_on, connect_request, create_runtime, spawn_scripted_host};

/// 验证主机同时提供两种方法时，PIN 失败后仅回退一次密码并保存获胜模式。
#[test]
fn six_digit_unattended_password_retries_once_when_host_offers_both() {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword],
        vec![
            AuthReply::new(false, Some("凭据错误或临时 PIN 已过期")),
            AuthReply::new(true, None),
        ],
        3,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let result = block_on(Arc::clone(&runtime).connect_session(
        connect_request(ticket, "123456"),
        Arc::new(NoopSessionListener),
    ));

    let session = result.expect("6-digit unattended password should succeed after one fallback");
    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 1);
    assert_eq!(
        session.snapshot().auth_kind,
        MobileAuthKind::UnattendedPassword
    );
}

/// 验证主机仅提供密码方法时，第一个真实证明就使用密码而非先尝试 PIN。
#[test]
fn unattended_only_host_uses_password_on_first_proof() {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::UnattendedPassword],
        vec![AuthReply::new(true, None)],
        2,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let session = block_on(Arc::clone(&runtime).connect_session(
        connect_request(ticket, "123456"),
        Arc::new(NoopSessionListener),
    ))
    .expect("unattended-only host should accept the first proof");

    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![AuthMethod::UnattendedPassword]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 1);
    assert_eq!(
        session.snapshot().auth_kind,
        MobileAuthKind::UnattendedPassword
    );
}

/// 验证错误凭据在 PIN 和一次密码回退后停止，不形成重试循环。
#[test]
fn wrong_six_digit_credential_stops_after_one_fallback() {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword],
        vec![
            AuthReply::new(false, Some("凭据错误或临时 PIN 已过期")),
            AuthReply::new(false, Some("凭据错误或临时 PIN 已过期")),
        ],
        4,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let result = block_on(Arc::clone(&runtime).connect_session(
        connect_request(ticket, "123456"),
        Arc::new(NoopSessionListener),
    ));

    assert!(result.is_err(), "wrong credential must not authenticate");
    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 1);
}

/// 验证锁定/限流拒绝不会消耗额外的密码回退机会。
#[test]
fn locked_host_response_does_not_burn_fallback() {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword],
        vec![AuthReply::new(false, Some("认证尝试过多，已锁定 5 秒"))],
        3,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let result = block_on(Arc::clone(&runtime).connect_session(
        connect_request(ticket, "123456"),
        Arc::new(NoopSessionListener),
    ));

    assert!(result.is_err(), "locked host must remain rejected");
    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![AuthMethod::TemporaryPin]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 1);
}

/// 统一验证策略拒绝只产生一次 PIN 证明，绝不消耗密码回退。
fn assert_policy_denial_does_not_retry(reason: &str) {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword],
        vec![AuthReply::new(false, Some(reason))],
        3,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let result = block_on(Arc::clone(&runtime).connect_session(
        connect_request(ticket, "123456"),
        Arc::new(NoopSessionListener),
    ));

    assert!(result.is_err(), "policy denial must remain rejected");
    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![AuthMethod::TemporaryPin]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 1);
}

/// 验证“未启用所选鉴权方式”属于策略拒绝，不得触发密码回退。
#[test]
fn unoffered_method_policy_denial_does_not_retry() {
    assert_policy_denial_does_not_retry("被控端未启用所选鉴权方式");
}

/// 验证“所选鉴权方式已关闭或不可用”属于策略拒绝，不得触发密码回退。
#[test]
fn revoked_method_policy_denial_does_not_retry() {
    assert_policy_denial_does_not_retry("所选鉴权方式已被被控端关闭或当前不可用");
}

/// 验证密码获胜后的内核重连直接使用密码，不再探测或重发 PIN。
#[test]
fn reconnect_after_password_win_skips_pin_and_probe() {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword],
        vec![
            AuthReply::new(false, Some("凭据错误或临时 PIN 已过期")),
            AuthReply::new(true, None),
            AuthReply::new(true, None),
        ],
        4,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let (session, reconnected) = block_on(async {
        let session = Arc::clone(&runtime)
            .connect_session(
                connect_request(ticket, "123456"),
                Arc::new(NoopSessionListener),
            )
            .await
            .expect("initial fallback connect");
        let reconnected = Arc::clone(&session)
            .reconnect()
            .await
            .expect("reconnect with confirmed method");
        (session, reconnected)
    });

    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![
            AuthMethod::TemporaryPin,
            AuthMethod::UnattendedPassword,
            AuthMethod::UnattendedPassword,
        ]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 1);
    assert_eq!(
        session.snapshot().auth_kind,
        MobileAuthKind::UnattendedPassword
    );
    assert_eq!(reconnected.auth_kind, MobileAuthKind::UnattendedPassword);
}

/// 验证分享票据等明确 PIN-only 请求不探测、不回退，原有 PIN 流程保持不变。
#[test]
fn explicit_pin_only_skips_probe_and_fallback() {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword],
        vec![AuthReply::new(true, None)],
        2,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let mut request = connect_request(ticket, "123456");
    request.allow_unattended_fallback = false;
    let session =
        block_on(Arc::clone(&runtime).connect_session(request, Arc::new(NoopSessionListener)))
            .expect("explicit PIN should keep working");

    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![AuthMethod::TemporaryPin]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 0);
    assert_eq!(session.snapshot().auth_kind, MobileAuthKind::TemporaryPin);
}

/// 验证显式保存的 6 位密码模式不被重新推断成 PIN，也不产生额外探测。
#[test]
fn explicit_six_digit_password_skips_inference() {
    let (ticket, observation) = spawn_scripted_host(
        vec![AuthMethod::TemporaryPin, AuthMethod::UnattendedPassword],
        vec![AuthReply::new(true, None)],
        2,
    );
    let dir = tempdir().expect("tempdir");
    let runtime = create_runtime(&dir);
    let mut request = connect_request(ticket, "123456");
    request.auth_kind = MobileAuthKind::UnattendedPassword;
    request.allow_unattended_fallback = false;
    let session =
        block_on(Arc::clone(&runtime).connect_session(request, Arc::new(NoopSessionListener)))
            .expect("explicit unattended password should be preserved");

    assert_eq!(
        *observation.proofs.lock().unwrap(),
        vec![AuthMethod::UnattendedPassword]
    );
    assert_eq!(observation.probes.load(Ordering::SeqCst), 0);
    assert_eq!(
        session.snapshot().auth_kind,
        MobileAuthKind::UnattendedPassword
    );
}

use super::{CoreError, CoreResult, LocalRelayConfig, RelayStatusView, WeiYiClient};
use crate::TempInviteRelayConfig;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use weiyi_protocol::{
    provision::{DeviceProvisionBundle, TempGrant},
    CapabilityClaims, CapabilityScope, WriteGrantKind, CAPABILITY_TOKEN_PREFIX,
    DEFAULT_CLOCK_SKEW_TOLERANCE_MS, PROTOCOL_VERSION,
};

/// Capability claims are inspected locally for scope and binding. Only the issuing
/// relay has the HMAC key and can authenticate a token when it is presented.
pub(super) fn inspect(
    raw: &str,
    relay: &str,
    mb: &str,
    device: &str,
    now: u64,
) -> CoreResult<CapabilityClaims> {
    let invalid = || CoreError::InvalidState("节点授权格式、绑定或有效期不匹配".into());
    if raw.len() > 8192 {
        return Err(invalid());
    }
    let mut parts = raw.split('.');
    if parts.next() != Some(CAPABILITY_TOKEN_PREFIX) {
        return Err(invalid());
    }
    let payload = URL_SAFE_NO_PAD
        .decode(parts.next().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let tag = URL_SAFE_NO_PAD
        .decode(parts.next().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    if parts.next().is_some() || tag.len() != 32 {
        return Err(invalid());
    }
    let c: CapabilityClaims = serde_json::from_slice(&payload).map_err(|_| invalid())?;
    c.validate_structure()?;
    let required_device =
        matches!(c.scope, CapabilityScope::Read | CapabilityScope::Ack).then_some(device);
    if c.relay_id != relay
        || c.mailbox_handle != mb
        || c.device_id.as_deref() != required_device
        || c.expires_at_ms <= now
        || c.issued_at_ms > now.saturating_add(DEFAULT_CLOCK_SKEW_TOLERANCE_MS)
    {
        return Err(invalid());
    }
    Ok(c)
}

impl WeiYiClient {
    pub fn import_device_provision(
        &mut self,
        b: DeviceProvisionBundle,
        priority: u8,
    ) -> CoreResult<RelayStatusView> {
        let invalid = || CoreError::InvalidState("节点配置不适用于本设备或授权范围不正确".into());
        let id = self.get_identity()?.ok_or_else(invalid)?;
        if b.version != PROTOCOL_VERSION
            || b.device_id != id.device_id
            || b.additional_invites.len() > 31
        {
            return Err(invalid());
        }
        let url = reqwest::Url::parse(&b.base_url).map_err(|_| invalid())?;
        if url.scheme() != "https"
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        let now = self.now_ms();
        let check = |token: &str, mb: &str| inspect(token, &b.relay_id, mb, &id.device_id, now);
        let mb = &b.mailbox_handle;
        if check(&b.read_token, mb)?.scope != CapabilityScope::Read
            || check(&b.ack_token, mb)?.scope != CapabilityScope::Ack
            || !matches!(
                check(&b.contact_write_token, mb)?.scope,
                CapabilityScope::Write {
                    grant: WriteGrantKind::Contact
                }
            )
        {
            return Err(invalid());
        }
        match (
            check(&b.group_write_token, mb)?.scope,
            check(&b.group_receipt_write_token, mb)?.scope,
        ) {
            (
                CapabilityScope::Write {
                    grant:
                        WriteGrantKind::Group {
                            group_binding_hash: a,
                        },
                },
                CapabilityScope::Write {
                    grant:
                        WriteGrantKind::GroupReceipt {
                            group_binding_hash: b,
                        },
                },
            ) if a == b => {}
            _ => return Err(invalid()),
        }
        let primary = TempGrant {
            mailbox_handle: b.temp_mailbox_handle,
            read_token: b.temp_read_token,
            ack_token: b.temp_ack_token,
            write_token: b.temp_write_token,
        };
        let mut seen = std::collections::HashSet::new();
        let mut grants = Vec::new();
        for t in std::iter::once(primary).chain(b.additional_invites) {
            if t.mailbox_handle == *mb || !seen.insert(t.mailbox_handle.clone()) {
                return Err(invalid());
            }
            let read = check(&t.read_token, &t.mailbox_handle)?;
            let ack = check(&t.ack_token, &t.mailbox_handle)?;
            let write = check(&t.write_token, &t.mailbox_handle)?;
            if read.scope != CapabilityScope::Read
                || ack.scope != CapabilityScope::Ack
                || !matches!(
                    write.scope,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::TempInvite { max_envelopes: 1 }
                    }
                )
            {
                return Err(invalid());
            }
            grants.push((
                TempInviteRelayConfig {
                    relay_id: b.relay_id.clone(),
                    base_url: b.base_url.clone(),
                    mailbox_handle: t.mailbox_handle,
                    read_token: t.read_token,
                    ack_token: t.ack_token,
                    write_token: t.write_token,
                },
                read.expires_at_ms
                    .min(ack.expires_at_ms)
                    .min(write.expires_at_ms),
            ));
        }
        self.store_provisioned_relay(
            LocalRelayConfig {
                relay_id: b.relay_id,
                base_url: b.base_url,
                mailbox_handle: b.mailbox_handle,
                read_token: b.read_token,
                ack_token: b.ack_token,
                contact_write_token: b.contact_write_token,
                group_write_token: Some(b.group_write_token),
                group_receipt_write_token: Some(b.group_receipt_write_token),
                priority,
                is_default_recommended: false,
                enabled: true,
            },
            grants,
        )
    }
}

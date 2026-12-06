use crate::config::RelayConfig;
use rand::RngCore;
use std::{
    error::Error,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use weiyi_protocol::{
    provision::DeviceProvisionBundle, sign_capability_token, validate_opaque_id,
    validate_relay_base_url, CapabilityClaims, CapabilityScope, WriteGrantKind,
    MAX_ENVELOPE_TTL_MS, PROTOCOL_VERSION,
};

fn id(prefix: &str) -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    format!("{prefix}_{}", hex::encode(bytes))
}

pub fn issue(
    cfg: &RelayConfig,
    url: &str,
    device: &str,
    main: Option<String>,
    temp: Option<String>,
) -> Result<DeviceProvisionBundle, Box<dyn Error>> {
    validate_relay_base_url(url, false)?;
    let url = reqwest::Url::parse(url)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("需要不含用户信息、查询参数和片段的 HTTPS 驿站地址".into());
    }
    validate_opaque_id(device, "device_id")?;
    let main = main.unwrap_or_else(|| id("mbx"));
    let temp = temp.unwrap_or_else(|| id("inv"));
    validate_opaque_id(&main, "mailbox_handle")?;
    validate_opaque_id(&temp, "temp_mailbox_handle")?;
    if main == temp {
        return Err("临时信箱不能复用永久信箱".into());
    }
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let ring = cfg.build_key_ring()?;
    let key = ring.active_key();
    let mint = |mb: &str, scope: CapabilityScope| {
        let private = matches!(scope, CapabilityScope::Read | CapabilityScope::Ack);
        let temporary = mb != main;
        sign_capability_token(
            &CapabilityClaims {
                version: PROTOCOL_VERSION,
                token_id: id("tok"),
                key_version: key.key_version,
                relay_id: cfg.relay_id.clone(),
                mailbox_handle: mb.to_owned(),
                device_id: private.then(|| device.to_owned()),
                scope,
                issued_at_ms: now,
                expires_at_ms: now
                    + if temporary {
                        MAX_ENVELOPE_TTL_MS
                    } else {
                        90 * 86_400_000
                    },
                max_payload_bytes: Some(if temporary {
                    cfg.limits.temp_invite_max_payload_bytes
                } else {
                    cfg.limits.max_envelope_bytes
                }),
            },
            key,
        )
    };
    let write = |grant| CapabilityScope::Write { grant };
    let binding = id("grp");
    let mut additional_invites = Vec::new();
    for _ in 1..8 {
        let mb = id("inv");
        additional_invites.push(weiyi_protocol::provision::TempGrant {
            read_token: mint(&mb, CapabilityScope::Read)?,
            ack_token: mint(&mb, CapabilityScope::Ack)?,
            write_token: mint(&mb,write(WriteGrantKind::TempInvite {max_envelopes: 1}))?,
            mailbox_handle: mb,
        });
    }
    Ok(DeviceProvisionBundle {
        version: PROTOCOL_VERSION,
        device_id: device.into(),
        base_url: url.as_str().trim_end_matches('/').into(),
        relay_id: cfg.relay_id.clone(),
        read_token: mint(&main, CapabilityScope::Read)?,
        ack_token: mint(&main, CapabilityScope::Ack)?,
        contact_write_token: mint(&main, write(WriteGrantKind::Contact))?,
        group_write_token: mint(
            &main,
            write(WriteGrantKind::Group {
                group_binding_hash: binding.clone(),
            }),
        )?,
        group_receipt_write_token: mint(
            &main,
            write(WriteGrantKind::GroupReceipt {
                group_binding_hash: binding,
            }),
        )?,
        temp_read_token: mint(&temp, CapabilityScope::Read)?,
        temp_ack_token: mint(&temp, CapabilityScope::Ack)?,
        temp_write_token: mint(
            &temp,
            write(WriteGrantKind::TempInvite { max_envelopes: 1 }),
        )?,
        mailbox_handle: main,
        temp_mailbox_handle: temp,
        additional_invites,
    })
}

pub fn write_private(path: &Path, bundle: &DeviceProvisionBundle) -> Result<(), Box<dyn Error>> {
    #[cfg(unix)]
    {
        use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};
        let data = serde_json::to_vec(bundle)?;
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(&data)?;
        f.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (path, bundle);
        Err("离线签发需要 Unix 私有文件权限；请在驿站 Linux 主机运行".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weiyi_protocol::{verify_capability_token, EmptyRevocationLookup};

    #[test]
    fn issued_bundle_uses_node_signatures_and_separate_grants() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = RelayConfig::for_test("relay-test-n1", dir.path().into());
        let b = issue(&cfg, "https://node.example", "device_alice", None, None).unwrap();
        let ring = cfg.build_key_ring().unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        for (token, mailbox, expected_scope) in [
            (&b.read_token, &b.mailbox_handle, CapabilityScope::Read),
            (&b.ack_token, &b.mailbox_handle, CapabilityScope::Ack),
            (
                &b.temp_read_token,
                &b.temp_mailbox_handle,
                CapabilityScope::Read,
            ),
            (
                &b.temp_ack_token,
                &b.temp_mailbox_handle,
                CapabilityScope::Ack,
            ),
            (
                &b.temp_write_token,
                &b.temp_mailbox_handle,
                CapabilityScope::Write {
                    grant: WriteGrantKind::TempInvite { max_envelopes: 1 },
                },
            ),
            (
                &b.contact_write_token,
                &b.mailbox_handle,
                CapabilityScope::Write {
                    grant: WriteGrantKind::Contact,
                },
            ),
        ] {
            let c =
                verify_capability_token(token, &ring, &cfg.relay_id, now, &EmptyRevocationLookup)
                    .unwrap();
            assert_eq!(&c.mailbox_handle, mailbox);
            assert_eq!(c.scope, expected_scope);
            assert_eq!(
                c.device_id.is_some(),
                matches!(c.scope, CapabilityScope::Read | CapabilityScope::Ack)
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.path().join("device.json");
            write_private(&p, &b).unwrap();
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o077,
                0
            );
            assert!(write_private(&p, &b).is_err());
        }
    }
}

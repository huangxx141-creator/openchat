use serde::{Deserialize, Serialize};

/// Operator-to-device secret, never a public invitation or a relay API response.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceProvisionBundle {
    pub version: u8,
    pub device_id: String,
    pub relay_id: String,
    pub base_url: String,
    pub mailbox_handle: String,
    pub read_token: String,
    pub ack_token: String,
    pub contact_write_token: String,
    pub group_write_token: String,
    pub group_receipt_write_token: String,
    pub temp_mailbox_handle: String,
    pub temp_read_token: String,
    pub temp_ack_token: String,
    pub temp_write_token: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_invites: Vec<TempGrant>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TempGrant {
    pub mailbox_handle: String,
    pub read_token: String,
    pub ack_token: String,
    pub write_token: String,
}

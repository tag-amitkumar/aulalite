// crates/core-types/src/lib.rs
use serde::{Deserialize, Serialize};

pub mod live_room;
pub mod quiz;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TenantRole {
    OrgAdmin,
    Teacher,
    Ta,
    Student,
    Parent,
}

impl TenantRole {
    pub fn as_str(self) -> &'static str {
        match self {
            TenantRole::OrgAdmin => "org_admin",
            TenantRole::Teacher => "teacher",
            TenantRole::Ta => "ta",
            TenantRole::Student => "student",
            TenantRole::Parent => "parent",
        }
    }
}

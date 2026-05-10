// crates/shell-web/src/contexts.rs
use core_types::TenantRole;
use dioxus::prelude::*;
use features_courses::api::UserDto;

#[derive(Clone, Debug, PartialEq)]
pub struct UserContext {
    pub user_id: String,
    pub display_name: String,
    pub email: String,
    pub tenant_role: Option<TenantRole>,
    pub is_platform_admin: bool,
}

impl UserContext {
    pub fn is_teacher(&self) -> bool {
        matches!(
            self.tenant_role,
            Some(TenantRole::Teacher) | Some(TenantRole::OrgAdmin) | Some(TenantRole::Ta)
        ) || self.is_platform_admin
    }

    pub fn from_dto(dto: UserDto) -> Self {
        let role = dto.tenant_role.as_deref().and_then(parse_role);
        Self {
            user_id: dto.user_id,
            display_name: dto.display_name.unwrap_or_else(|| dto.email.clone()),
            email: dto.email,
            tenant_role: role,
            is_platform_admin: dto.is_platform_admin,
        }
    }
}

fn parse_role(s: &str) -> Option<TenantRole> {
    match s {
        "org_admin" => Some(TenantRole::OrgAdmin),
        "teacher" => Some(TenantRole::Teacher),
        "ta" => Some(TenantRole::Ta),
        "student" => Some(TenantRole::Student),
        "parent" => Some(TenantRole::Parent),
        _ => None,
    }
}

/// Provided at the App root by the App scaffold (Task 5). Routes read via
/// `use_context::<UserContextSignal>()`.
pub type UserContextSignal = Signal<Option<UserContext>>;

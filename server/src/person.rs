//! Who is signed in, which is also the scope of what they may see: the admin every device, a
//! member the devices given to them.

use hangar_backup_protocol::people::Role;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Person {
    Admin,
    /// By id. No id is ever given to another member.
    Member(i64),
}

impl Person {
    /// As the database has it: `None` is the admin.
    pub fn member_id(self) -> Option<i64> {
        match self {
            Self::Admin => None,
            Self::Member(id) => Some(id),
        }
    }

    pub fn from_member_id(id: Option<i64>) -> Self {
        id.map_or(Self::Admin, Self::Member)
    }

    pub fn role(self) -> Role {
        match self {
            Self::Admin => Role::Admin,
            Self::Member(_) => Role::Member,
        }
    }
}

/// In a query: whether the device in `$device` is in the scope of the person whose
/// [`Person::member_id`] is bound as `$who`. The view `granted` leaves out members that are locked
/// or have no password.
macro_rules! in_scope {
    ($device:literal, $who:literal) => {
        concat!(
            "(",
            $who,
            " IS NULL OR ",
            $device,
            " IN (SELECT device_id FROM granted WHERE member_id = ",
            $who,
            "))"
        )
    };
}
pub(crate) use in_scope;

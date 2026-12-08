//! The presence's seven roles and what each can do in this build, fixed before any window opens. A
//! role with no backend wired here is unavailable, and its requests are refused before any effect.

/// What the presence asks of its platform, in seven parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Paint and drawing surfaces, their stack order and their capture exclusion.
    Surfaces,
    /// Where the pointer is, and the sources that set the screen watch.
    Pointer,
    /// The work area and placement, the hit band and mask, typing focus.
    Dock,
    /// The tray icon, its menu and Retry's state.
    Tray,
    /// The hold chord, the double tap and the chord's own Esc.
    Keys,
    /// Plain Esc, held while a drawing shows (a dock drag's hold is the pointer's, not gated here).
    /// Apart from `Keys`, since a system can give it without the permission the hold chord needs.
    Escape,
    /// The renderer's drawing stage: its host, painter and preparation threads.
    Drawing,
}

/// What a role can do here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// A backend is wired: its requests can be asked, which isn't to say they succeed.
    Available,
    /// The role can't be used, for a fixed reason.
    Unavailable(Reason),
}

/// Why a role is unavailable: fixed and content-free, never a foreign error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// This build has no backend for it.
    NoBackend,
}

/// One capability per role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report([Capability; 7]);

impl Report {
    /// `wired` available and every other role unavailable with no backend.
    pub const fn wired(wired: &[Role]) -> Self {
        let mut roles = [Capability::Unavailable(Reason::NoBackend); 7];
        let mut at = 0;
        while at < wired.len() {
            roles[index(wired[at])] = Capability::Available;
            at += 1;
        }
        Self(roles)
    }

    pub fn get(self, role: Role) -> Capability {
        self.0[index(role)]
    }
}

const fn index(role: Role) -> usize {
    match role {
        Role::Surfaces => 0,
        Role::Pointer => 1,
        Role::Dock => 2,
        Role::Tray => 3,
        Role::Keys => 4,
        Role::Drawing => 5,
        Role::Escape => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Role; 7] = [
        Role::Surfaces,
        Role::Pointer,
        Role::Dock,
        Role::Tray,
        Role::Keys,
        Role::Drawing,
        Role::Escape,
    ];

    #[test]
    fn only_the_wired_roles_are_available() {
        let report = Report::wired(&[Role::Surfaces, Role::Tray, Role::Drawing, Role::Escape]);
        let none = Capability::Unavailable(Reason::NoBackend);
        assert_eq!(
            ALL.map(|role| report.get(role)),
            [
                Capability::Available,
                none,
                none,
                Capability::Available,
                none,
                Capability::Available,
                Capability::Available
            ]
        );
        assert_eq!(
            ALL.map(|role| Report::wired(&[]).get(role)),
            [none; 7],
            "nothing wired, nothing available"
        );
    }
}

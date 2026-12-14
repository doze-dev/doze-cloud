//! Where the server is reached: told once, when the gateway listens, and the one owner of that fact. A service never learns it from
//! the calls it serves, and never keeps it on disk: a record made through one address (a private port, a template applied by
//! doze) would hand out URLs at it after the server moved.

use std::sync::OnceLock;

/// The address before the gateway is told where it listens ([`crate::Peers::set_address`]): its default.
pub const DEFAULT: &str = "http://127.0.0.1:4566";

/// Where the gateway listens, and the address clients are told (`--advertise`; empty when nothing is).
#[derive(Debug, Default)]
pub(crate) struct Address(OnceLock<(String, String)>);

impl Address {
    /// Tells where the gateway listens (`bound`) and what clients are told (`advertised`). A second call changes nothing.
    pub(crate) fn set(&self, bound: &str, advertised: &str) {
        // WHY: told once, when the gateway listens; a second call changes nothing.
        drop(self.0.set((
            bound.trim_end_matches('/').to_owned(),
            advertised.trim_end_matches('/').to_owned(),
        )));
    }

    /// The address a client is told to use: the advertised one when there is one, else the one the gateway is bound to.
    pub(crate) fn endpoint(&self) -> String {
        match self.0.get() {
            Some((_, advertised)) if !advertised.is_empty() => advertised.clone(),
            Some((bound, _)) => bound.clone(),
            None => DEFAULT.to_owned(),
        }
    }

    /// The address the gateway is bound to.
    pub(crate) fn bound(&self) -> String {
        self.0
            .get()
            .map_or_else(|| DEFAULT.to_owned(), |(bound, _)| bound.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::Address;

    #[test]
    fn the_advertised_address_wins_and_the_first_telling_stays() {
        let a = Address::default();
        assert_eq!(
            (a.endpoint(), a.bound()),
            (
                "http://127.0.0.1:4566".into(),
                "http://127.0.0.1:4566".into()
            )
        );
        a.set("http://127.0.0.1:52144/", "");
        assert_eq!(a.endpoint(), "http://127.0.0.1:52144");
        a.set("http://127.0.0.1:1", "http://aws.shop.doze");
        assert_eq!(a.endpoint(), "http://127.0.0.1:52144");
        let b = Address::default();
        b.set("http://127.0.0.1:52144", "http://aws.shop.doze/");
        assert_eq!(
            (b.endpoint(), b.bound()),
            (
                "http://aws.shop.doze".into(),
                "http://127.0.0.1:52144".into()
            )
        );
    }
}

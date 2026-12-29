//! The second way of a pairing, with no second code.
//!
//! The person typed the code of a device here, so this device controls that one. While that pairing is fresh the
//! person here can also let that device control this one ("Mutual control"). Both halves travel on the link that the
//! code already proved, where each side knows the key of the other:
//!
//! 1. This device asks for the public key of the other one (`KEY`) and lets it in, with the level chosen here.
//! 2. It says where it is, its account and its own host key (`ACCEPT`, `Offer`).
//! 3. The other device connects there with that host key pinned, logs in with its own key, and asks who answers. Only
//!    when the answer is the key of this very device does it save this one.
//!
//! Only the device that gives access decides it, on its own screen: nothing in these messages carries a permission,
//! and a device that is asked gains control and gives none. It answers only the device that paired with its code
//! within `FRESH`, so a device paired long ago can never put itself, or an address, in the list of another one. The id of
//! that device is only what it says, so it can never take the place of a device that is in the list already: the host key
//! has to be the pinned one.

use super::{
    controlled::is_ip,
    destination::{valid_user, Destination},
    identity::parse_public_key,
    known_hosts::HostKey,
};
use serde::{Deserialize, Serialize};
use std::{net::Ipv4Addr, time::Duration};

/// Asks a device for its public key.
pub const KEY: &str = "getPairBackKey";
/// Tells a device where this one is, so that it controls it from now on.
pub const ACCEPT: &str = "acceptPairBack";
/// How long after a code was proved its pairing can go both ways.
pub const FRESH: Duration = super::pairing::WINDOW;
/// How long the other device may take to give its key.
pub const KEY_WAIT: Duration = Duration::from_secs(20);
/// How long it may take to try the addresses. The other device tries each one for up to its own `ssh::TRY_TIMEOUT`, which is
/// 20 seconds on the slowest system.
pub const ACCEPT_WAIT: Duration = Duration::from_secs(20 * MAX_HOSTS as u64 + 10);
/// The most addresses of one offer: a Bonjour name, the address in this network, and the one in the tailnet.
pub const MAX_HOSTS: usize = 3;

/// Where the sender is, as it says itself. It is checked before use, and trusted only after `KEY` came back from there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Offer {
    /// The first one is the name to keep. All of them are tried at the port of SSH, which an offer cannot change.
    pub hosts: Vec<String>,
    /// Nothing when no device can dial the sender: it keeps a link open itself (`super::control_link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<Door>,
}

/// What another device needs to log in to the sender.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Door {
    pub account: String,
    /// The `ssh-ed25519` host key, with no comment.
    pub host_key: String,
}

/// A Bonjour name or the address of another machine, as `Destination` writes it.
fn valid_host(host: &str) -> bool {
    let usual = Destination::new("x", host, None).is_ok_and(|at| at.host() == host);
    let elsewhere = match host.parse::<Ipv4Addr>() {
        Ok(address) => !(address.is_loopback() || address.is_unspecified() || address.is_multicast() || address.is_broadcast()),
        Err(_) => !is_ip(host) && super::ssh::is_local_name(host),
    };
    usual && elsewhere
}

impl Offer {
    /// The offer of a device at `hosts`, less the ones that cannot be used.
    pub fn new(hosts: impl IntoIterator<Item = String>, door: Option<Door>) -> Result<Self, &'static str> {
        let mut kept: Vec<String> = Vec::new();
        for host in hosts.into_iter().map(|host| host.to_ascii_lowercase()).filter(|host| valid_host(host)) {
            if !kept.contains(&host) && kept.len() < MAX_HOSTS {
                kept.push(host);
            }
        }
        let offer = Self { hosts: kept, door };
        offer.validate().map(|()| offer)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let hosts = (1..=MAX_HOSTS).contains(&self.hosts.len()) && self.hosts.iter().all(|host| valid_host(host));
        let door = self.door.as_ref().is_none_or(|door| valid_user(&door.account) && door.key().is_ok());
        (hosts && door).then_some(()).ok_or("badMessage")
    }
}

impl Door {
    pub fn key(&self) -> Result<HostKey, &'static str> {
        if parse_public_key(&self.host_key).as_deref() != Ok(self.host_key.as_str()) {
            return Err("badMessage");
        }
        let (kind, key) = self.host_key.split_once(' ').ok_or("badMessage")?;
        HostKey::new(kind, key).map_err(|_| "badMessage")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::pake::testing::HOST_KEY;

    fn door() -> Door {
        Door { account: "ana".into(), host_key: HOST_KEY.into() }
    }

    #[test]
    fn an_offer_names_other_machines_only_and_never_a_port() {
        let offer = Offer::new(["Studio.local", "192.168.1.7", "192.168.1.7", "100.64.0.9"].map(str::to_owned), Some(door())).unwrap();
        assert_eq!(offer.hosts, ["studio.local", "192.168.1.7", "100.64.0.9"]);
        for host in ["127.0.0.1", "0.0.0.0", "224.0.0.1", "255.255.255.255", "::1", "localhost", "example.com", "studio.local:2222", "-oProxyCommand=x.local", "a b.local", ""] {
            assert_eq!(Offer { hosts: vec![host.into()], door: Some(door()) }.validate(), Err("badMessage"), "{host}");
            assert!(Offer::new([host.to_owned()], None).is_err(), "{host}");
        }
        let many = Offer { hosts: (1..=4).map(|last| format!("192.168.1.{last}")).collect(), door: None };
        assert_eq!(many.validate(), Err("badMessage"));
        assert!(serde_json::from_str::<Offer>(r#"{"hosts":["studio.local"],"port":2222}"#).is_err());
    }

    #[test]
    fn a_door_is_a_plain_account_and_one_host_key() {
        let with = |account: &str, key: &str| Offer { hosts: vec!["studio.local".into()], door: Some(Door { account: account.into(), host_key: key.into() }) };
        assert_eq!(with("ana", HOST_KEY).validate(), Ok(()));
        for (account, key) in [("-oProxyCommand", HOST_KEY), ("a b", HOST_KEY), ("", HOST_KEY), ("ana", ""), ("ana", "ssh-ed25519 AAAA"), ("ana", &format!("{HOST_KEY} comment"))] {
            assert_eq!(with(account, key).validate(), Err("badMessage"), "{account} {key}");
        }
    }
}

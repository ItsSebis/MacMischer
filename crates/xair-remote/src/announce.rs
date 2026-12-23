//! Announces the web remote on the local network as a `_macmischer._tcp` service (Bonjour /
//! DNS-SD), so native clients (the iOS app) find it on whatever network they share with it,
//! without anyone typing or remembering an address. Design: docs/IOS.md, "D1".

use mdns_sd::{ServiceDaemon, ServiceInfo};

pub const SERVICE_TYPE: &str = "_macmischer._tcp.local.";
/// Lifetime of the service records in other devices' caches. Short, so a server that died without
/// saying goodbye (crash, kill) drops out of client lists within minutes instead of the default
/// 75; a normal shutdown withdraws the service at once.
const RECORD_TTL: u32 = 120;

/// Version of the remote protocol (docs/REMOTE.md), announced in TXT `v`, `hello` and `/api/info`.
pub const PROTOCOL_VERSION: u32 = 1;

/// What is announced. A change re-announces; `None` withdraws the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advert {
    /// Shown in the iOS app's list (the computer's name).
    pub instance: String,
    /// Stable server ID (survives network changes and renames).
    pub id: String,
    pub port: u16,
    /// Name of the connected mixer, empty if none.
    pub mixer: String,
    pub pin: bool,
}

impl Advert {
    pub fn txt(&self) -> Vec<(&'static str, String)> {
        vec![
            ("v", PROTOCOL_VERSION.to_string()),
            ("id", self.id.clone()),
            ("mixer", self.mixer.clone()),
            ("pin", if self.pin { "1" } else { "0" }.into()),
        ]
    }

    /// Internal host name for the service's address records. Never shown; distinct from the
    /// computer's own `.local` name so the two never clash.
    pub fn host_name(&self) -> String {
        let id: String = self.id.chars().filter(char::is_ascii_alphanumeric).take(12).collect();
        format!("macmischer-{}.local.", if id.is_empty() { "x".into() } else { id.to_ascii_lowercase() })
    }

    /// The instance label is limited to 63 bytes; cut at a character boundary.
    fn instance_label(&self) -> String {
        let name = self.instance.trim();
        let mut out = String::new();
        for c in (if name.is_empty() { "MacMischer" } else { name }).chars() {
            if out.len() + c.len_utf8() > 63 {
                break;
            }
            out.push(c);
        }
        out
    }

    pub fn service_info(&self) -> Result<ServiceInfo, String> {
        let ips = crate::lan_addresses();
        let txt = self.txt();
        let mut info = ServiceInfo::new(SERVICE_TYPE, &self.instance_label(), &self.host_name(), &ips[..], self.port, &txt[..])
            .map(ServiceInfo::enable_addr_auto)
            .map_err(|e| e.to_string())?;
        info.set_other_ttl(RECORD_TTL).map_err(|e| e.to_string())?;
        Ok(info)
    }
}

/// Keeps the announcement in step with the wanted [`Advert`]. The mDNS daemon (its own thread) is
/// started on first use.
#[derive(Default)]
pub(crate) struct Announcer {
    daemon: Option<ServiceDaemon>,
    daemon_failed: bool,
    /// Announced advert and its full service name (for unregistering).
    current: Option<(Advert, String)>,
    /// Last advert that failed to register (not retried until it changes).
    failed: Option<Advert>,
}

impl Announcer {
    pub fn update(&mut self, want: Option<Advert>) {
        if self.current.as_ref().map(|(a, _)| a) == want.as_ref() || (want.is_some() && self.failed == want) {
            return;
        }
        let Some(want) = want else {
            self.withdraw();
            return;
        };
        let info = match want.service_info() {
            Ok(i) => i,
            Err(e) => {
                tracing::warn!("network search: cannot describe the service: {e}");
                self.failed = Some(want);
                return;
            }
        };
        let full = info.get_fullname().to_string();
        // A new instance name or port is a different service: withdraw the old one first.
        if self.current.as_ref().is_some_and(|(_, f)| *f != full) {
            self.withdraw();
        }
        let Some(d) = self.daemon() else { return };
        match d.register(info) {
            Ok(()) => {
                tracing::info!("network search: announcing \"{}\" on port {}", want.instance, want.port);
                self.failed = None;
                self.current = Some((want, full));
            }
            Err(e) => {
                tracing::warn!("network search: cannot announce: {e}");
                self.failed = Some(want);
            }
        }
    }

    fn daemon(&mut self) -> Option<&ServiceDaemon> {
        if self.daemon.is_none() && !self.daemon_failed {
            match ServiceDaemon::new() {
                Ok(d) => self.daemon = Some(d),
                Err(e) => {
                    tracing::warn!("network search unavailable: {e}");
                    self.daemon_failed = true;
                }
            }
        }
        self.daemon.as_ref()
    }

    fn withdraw(&mut self) {
        if let (Some((_, full)), Some(d)) = (self.current.take(), self.daemon.as_ref()) {
            // Wait briefly for the goodbye to go out, so quitting right after still withdraws it.
            if let Ok(rx) = d.unregister(&full) {
                let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
            }
            tracing::info!("network search: withdrawn");
        }
        self.failed = None;
    }

    /// Withdraw the service and stop the daemon thread.
    pub fn shutdown(&mut self) {
        self.withdraw();
        if let Some(d) = self.daemon.take() {
            let _ = d.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advert() -> Advert {
        Advert { instance: "Sebis MacBook".into(), id: "7F3C-a91b_0042x".into(), port: 8018, mixer: "SEBIS-XR18".into(), pin: true }
    }

    #[test]
    fn txt_carries_version_id_mixer_and_pin() {
        let txt = advert().txt();
        assert_eq!(
            txt,
            vec![("v", "1".into()), ("id", "7F3C-a91b_0042x".into()), ("mixer", "SEBIS-XR18".into()), ("pin", "1".into())]
        );
    }

    #[test]
    fn host_name_is_internal_and_valid() {
        assert_eq!(advert().host_name(), "macmischer-7f3ca91b0042.local.");
        assert_eq!(Advert { id: String::new(), ..advert() }.host_name(), "macmischer-x.local.");
    }

    #[test]
    fn service_info_describes_the_service() {
        let info = advert().service_info().unwrap();
        assert_eq!(info.get_type(), SERVICE_TYPE);
        assert_eq!(info.get_port(), 8018);
        assert_eq!(info.get_fullname(), "Sebis MacBook._macmischer._tcp.local.");
        assert_eq!(info.get_property_val_str("id"), Some("7F3C-a91b_0042x"));
        assert_eq!(info.get_property_val_str("pin"), Some("1"));
        assert!(info.is_addr_auto());
    }

    #[test]
    fn long_and_empty_instance_names() {
        let long = Advert { instance: "ä".repeat(40), ..advert() };
        assert!(long.instance_label().len() <= 63);
        assert_eq!(Advert { instance: "  ".into(), ..advert() }.instance_label(), "MacMischer");
    }
}

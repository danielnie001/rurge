//! Sections that are parsed and kept but have no behaviour in this version.

use crate::text::{Entry, Profile};
use crate::value::starts_with_ci;

const DEFERRED: &[&str] = &[
    "Port Forwarding",
    "Ponte",
    "Testing",
    "DHCP",
    "Snell Server",
    "MTProto",
];

pub fn is_deferred(name: &str) -> bool {
    DEFERRED.iter().any(|d| d.eq_ignore_ascii_case(name)) || starts_with_ci(name, "Tailscale ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeferredSection {
    pub name: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeferredSections {
    pub sections: Vec<DeferredSection>,
}

impl DeferredSections {
    pub fn get(&self, name: &str) -> Option<&DeferredSection> {
        self.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }
    pub fn collect(profile: &Profile) -> DeferredSections {
        DeferredSections {
            sections: profile
                .sections
                .iter()
                .filter(|s| is_deferred(&s.name))
                .map(|s| DeferredSection {
                    name: s.name.clone(),
                    entries: s.active_entries().cloned().collect(),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{Origin, parse_str};
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn prefix_and_membership_matching() {
        // typed since phase 4 M2
        assert!(!is_deferred("MITM"));
        assert!(!is_deferred("mitm"));
        // typed since phase 4 M3a
        assert!(!is_deferred("URL Rewrite"));
        assert!(!is_deferred("header rewrite"));
        // typed since phase 4 M3b
        assert!(!is_deferred("Body Rewrite"));
        assert!(!is_deferred("Map Local"));
        // typed since phase 5 M2a
        assert!(!is_deferred("Script"));
        // typed since phase 6 M2
        assert!(!is_deferred("Panel"));
        // still deferred
        assert!(is_deferred("Tailscale home"));
        assert!(is_deferred("Tailscale "));
        assert!(!is_deferred("Tailscale"));
        // typed since phase 2 M4
        assert!(!is_deferred("WireGuard home"));
        // typed since phase 3 M1
        assert!(!is_deferred("SSID Setting"));
        assert!(!is_deferred("ssid setting"));
        assert!(!is_deferred("Rule"));
        assert!(!is_deferred("General"));
        assert!(!is_deferred("Proxy"));
    }

    #[test]
    fn collect_keeps_only_active_entries_and_get_is_case_insensitive() {
        let (mut profile, d) = parse_str(
            "[Testing]\nhostname = *.example.com\nskip-server-cert-verify = true\n",
            Arc::from(Path::new("d.conf")),
            Origin::Main,
        );
        assert!(d.is_empty(), "{:?}", d.into_vec());
        profile.section_mut("Testing").unwrap().entries[1].disabled = true;
        let deferred = DeferredSections::collect(&profile);
        assert_eq!(deferred.sections.len(), 1);
        let testing = deferred.get("testing").unwrap();
        assert_eq!(testing.entries.len(), 1);
        assert_eq!(testing.entries[0].raw, "hostname = *.example.com");
    }

    #[test]
    fn non_ascii_names_do_not_panic() {
        assert!(!is_deferred("中文中文中文"));
        assert!(is_deferred("Tailscale 家里"));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub kind: u8,
    pub mask: u32,
    pub flags: u8,
    pub sid: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Access {
    pub owner: Vec<u8>,
    pub control: u16,
    pub entries: Vec<Entry>,
}
impl Access {
    pub(crate) fn same_policy(&self, other: &Self) -> bool {
        use windows_sys::Win32::Security::{SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED};
        self.owner == other.owner
            && (self.control ^ other.control) & !(SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ)
                == 0
            && self.entries == other.entries
    }

    // CreateFile can collapse identical explicit entries when a protected
    // backup freezes both a grant and its inherited copy. Keep first-seen order.
    pub(crate) fn matches_backup(&self, other: &Self) -> bool {
        use windows_sys::Win32::Security::{INHERITED_ACE, SE_DACL_PROTECTED};
        fn unique(access: &Access) -> impl Iterator<Item = (u8, u32, u8, &[u8])> {
            let mut seen = std::collections::HashSet::new();
            access
                .entries
                .iter()
                .map(|e| {
                    (
                        e.kind,
                        e.mask,
                        e.flags & !(INHERITED_ACE as u8),
                        e.sid.as_slice(),
                    )
                })
                .filter(move |entry| seen.insert(*entry))
        }
        self.owner == other.owner
            && other.control & SE_DACL_PROTECTED != 0
            && unique(self).eq(unique(other))
    }

    pub fn matches(&self, other: &Self, require_protected: bool) -> bool {
        use windows_sys::Win32::Security::{INHERITED_ACE, SE_DACL_PROTECTED};
        let inherited = INHERITED_ACE as u8;
        self.owner == other.owner
            && (!require_protected || other.control & SE_DACL_PROTECTED != 0)
            && self.entries.len() == other.entries.len()
            && self.entries.iter().zip(&other.entries).all(|(a, b)| {
                a.kind == b.kind
                    && a.mask == b.mask
                    && a.sid == b.sid
                    && (a.flags ^ b.flags) & !inherited == 0
            })
    }
}
#[cfg(test)]
impl Access {
    pub(crate) fn replacement_diagnostic(&self, after: &Self) -> String {
        use std::fmt::Write;
        let mut message = format!(
            "owner_changed={} control={:#06x}->{:#06x} entries={}->{}",
            self.owner != after.owner,
            self.control,
            after.control,
            self.entries.len(),
            after.entries.len()
        );
        // Assign local ordinals across both lists so changes in order and
        // repeated principals are visible without printing any SID bytes.
        let mut principals = std::collections::BTreeMap::new();
        for (label, access) in [("before", self), ("after", after)] {
            for (index, entry) in access.entries.iter().enumerate() {
                let next = principals.len();
                let principal = principals.entry(&entry.sid).or_insert(next);
                write!(
                    message,
                    "\n{label}[{index}] principal={principal} kind={} flags={:#04x} mask={:#010x}",
                    entry.kind, entry.flags, entry.mask
                )
                .unwrap();
            }
        }
        message
    }
}
pub(crate) fn check_attributes(attributes: u32) -> std::io::Result<()> {
    #[cfg(windows)]
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ENCRYPTED;
    #[cfg(not(windows))]
    const FILE_ATTRIBUTE_ENCRYPTED: u32 = 0x4000;
    if attributes & FILE_ATTRIBUTE_ENCRYPTED != 0 {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_attributes_refuse_plaintext_copies() {
        for other in [0, 1, 0x20, 0x21] {
            check_attributes(other).unwrap();
            assert_eq!(
                check_attributes(other | 0x4000).unwrap_err().kind(),
                std::io::ErrorKind::Unsupported
            );
        }
    }

    #[test]
    fn replacement_diagnostic_identifies_changes_without_identities() {
        let before = Access {
            owner: vec![111, 222],
            control: 0,
            entries: vec![
                Entry {
                    kind: 1,
                    mask: 2,
                    flags: 16,
                    sid: vec![123, 234],
                },
                Entry {
                    kind: 0,
                    mask: 3,
                    flags: 16,
                    sid: vec![111, 222],
                },
            ],
        };
        let mut after = before.clone();
        after.owner = vec![123, 234];
        after.control = 4096;
        after.entries.reverse();
        after.entries[0].flags = 0;
        after.entries[1].mask = 7;
        let message = before.replacement_diagnostic(&after);
        assert!(message.contains("owner_changed=true"));
        assert!(message.contains("control=0x0000->0x1000"));
        assert!(message.contains("entries=2->2"));
        assert!(message.contains("principal=1 kind=0 flags=0x00 mask=0x00000003"));
        assert!(message.contains("principal=0 kind=1 flags=0x10 mask=0x00000007"));
        for private in ["111", "222", "123", "234"] {
            assert!(!message.contains(private));
        }
    }

    #[test]
    fn backup_collapses_only_identical_grants_in_first_seen_order() {
        let entry = Entry {
            kind: 0,
            mask: 7,
            flags: 0,
            sid: vec![1],
        };
        let mut original = Access {
            owner: vec![1],
            control: 0x8004,
            entries: vec![
                entry.clone(),
                Entry {
                    sid: vec![2],
                    ..entry
                },
            ],
        };
        let mut backup = original.clone();
        backup.control |= 0x1000;
        for mut entry in backup.entries.clone() {
            entry.flags |= 0x10;
            original.entries.push(entry);
        }
        assert!(original.matches_backup(&backup));
        assert!(!original.same_policy(&backup));
        backup.entries.reverse();
        assert!(!original.matches_backup(&backup));
        backup.entries.reverse();
        for change in ["kind", "mask", "sid", "flags"] {
            let mut changed = original.clone();
            let entry = &mut changed.entries[2];
            match change {
                "kind" => entry.kind = 1,
                "mask" => entry.mask = 3,
                "sid" => entry.sid = vec![3],
                _ => entry.flags |= 1,
            }
            assert!(!changed.matches_backup(&backup), "{change}");
        }
    }

    #[test]
    fn compare_owner_protection_and_ordered_aces() {
        let a = Access {
            owner: vec![1],
            control: 0x1000,
            entries: vec![
                Entry {
                    kind: 1,
                    mask: 1,
                    flags: 3,
                    sid: vec![2],
                },
                Entry {
                    kind: 0,
                    mask: 7,
                    flags: 3,
                    sid: vec![1],
                },
            ],
        };
        for (change, required, expected) in [
            ("auto", true, true),
            ("inherited", true, true),
            ("none", true, true),
            ("unprotected", false, true),
            ("unprotected", true, false),
            ("owner", true, false),
            ("type", true, false),
            ("mask", true, false),
            ("flags", true, false),
            ("sid", true, false),
            ("order", true, false),
            ("extra", true, false),
            ("missing", true, false),
        ] {
            let mut b = a.clone();
            match change {
                "auto" => b.control |= 0x400,
                "inherited" => b.entries[0].flags |= 0x10,
                "unprotected" => b.control = 0,
                "owner" => b.owner.push(2),
                "type" => b.entries[0].kind = 0,
                "mask" => b.entries[0].mask = 3,
                "flags" => b.entries[0].flags = 1,
                "sid" => b.entries[0].sid.push(3),
                "order" => b.entries.reverse(),
                "extra" => b.entries.push(b.entries[0].clone()),
                "missing" => {
                    b.entries.pop();
                }
                _ => {}
            }
            assert_eq!(a.matches(&b, required), expected, "{change}");
            assert_eq!(
                a.same_policy(&b),
                matches!(change, "none" | "auto"),
                "{change}"
            );
            assert_eq!(
                a.matches_backup(&b),
                matches!(change, "none" | "auto" | "inherited" | "extra"),
                "{change}"
            );
        }
    }
}

//! Restrict new objects at creation, before another process can open them.
use crate::access::{Access, Entry};
use std::{
    ffi::OsStr,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        Threading::*,
    },
};

pub(crate) fn wide(s: &OsStr) -> io::Result<Vec<u16>> {
    let mut w: Vec<_> = s.encode_wide().collect();
    if w.contains(&0) {
        return Err(io::Error::other("Embedded NUL"));
    }
    w.push(0);
    Ok(w)
}
pub(crate) fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
struct Local(HLOCAL);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns one LocalAlloc allocation returned by a security API.
        unsafe {
            LocalFree(self.0);
        }
    }
}
pub(crate) fn sid() -> io::Result<String> {
    let mut handle = null_mut();
    // SAFETY: current process pseudo-handle, writable token output.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) })?;
    // SAFETY: successful OpenProcessToken transfers ownership of this handle.
    let token = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut size = 0;
    // SAFETY: zero-length sizing query, writable length.
    unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size);
    }
    if (size as usize) < size_of::<TOKEN_USER>() {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    // SAFETY: word-aligned, at least size bytes, with a separate length output.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buf.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    })?;
    // SAFETY: successful TokenUser query populated the header and its referenced SID.
    let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut ptr = null_mut();
    // SAFETY: SID lives in buf and ptr receives a LocalAlloc string.
    check(unsafe { ConvertSidToStringSidW(sid, &mut ptr) })?;
    let _string = Local(ptr.cast());
    let mut len = 0;
    // SAFETY: successful conversion returns a NUL-terminated UTF-16 string.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            ptr, len,
        )))
    }
}
pub(crate) struct Descriptor(Local);
const INFO: u32 = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
impl Descriptor {
    pub(crate) fn private(user: &str, rights: u32, inherit: bool) -> io::Result<Self> {
        let flags = if inherit { "OICI" } else { "" };
        let s =
            format!("O:{user}D:P(A;{flags};0x{rights:x};;;{user})(A;{flags};0x{rights:x};;;SY)");
        Self::from_sddl(&s)
    }
    pub(crate) fn from_sddl(s: &str) -> io::Result<Self> {
        let w = wide(s.as_ref())?;
        let mut ptr = null_mut();
        // SAFETY: terminated SDDL and writable descriptor output, optional size omitted.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w.as_ptr(),
                SDDL_REVISION_1,
                &mut ptr,
                null_mut(),
            )
        })?;
        Ok(Self(Local(ptr)))
    }
    pub(crate) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }
    pub(crate) fn read(handle: &impl AsRawHandle, kind: SE_OBJECT_TYPE) -> io::Result<Self> {
        let mut ptr = null_mut();
        // SAFETY: borrowed live object and writable descriptor output, no borrowed component outputs.
        let rc = unsafe {
            GetSecurityInfo(
                handle.as_raw_handle(),
                kind,
                INFO,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut ptr,
            )
        };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        Ok(Self(Local(ptr)))
    }
    fn acl(&self) -> io::Result<*mut ACL> {
        let (mut present, mut defaulted, mut acl) = (0, 0, null_mut());
        // SAFETY: descriptor owns all components. Outputs are distinct and writable.
        check(unsafe {
            GetSecurityDescriptorDacl(self.0.0, &mut present, &mut acl, &mut defaulted)
        })?;
        // SAFETY: the non-null ACL belongs to the live descriptor.
        if present == 0 || acl.is_null() || unsafe { IsValidAcl(acl) } == 0 {
            return Err(io::Error::other("Missing or invalid DACL"));
        }
        Ok(acl)
    }
    fn ace(&self, index: u32) -> io::Result<*mut ACE_HEADER> {
        let mut ptr = null_mut();
        let acl = self.acl()?;
        // SAFETY: GetAce bounds-checks the index in the validated ACL.
        check(unsafe { GetAce(acl, index, &mut ptr) })?;
        Ok(ptr.cast())
    }
    pub(crate) fn protect(&mut self) -> io::Result<()> {
        // Validate every entry before editing this private, in-memory copy.
        let access = self.access()?;
        for i in 0..access.entries.len() {
            let ptr = self.ace(i as u32)?;
            // SAFETY: exclusive descriptor borrow. GetAce returned a live
            // header. Changing one flag leaves the size and entry order intact.
            unsafe {
                (*ptr).AceFlags &= !(INHERITED_ACE as u8);
            }
        }
        // SAFETY: the descriptor is uniquely owned. Prevent the staging
        // directory's permissions from being added during creation.
        check(unsafe {
            SetSecurityDescriptorControl(self.0.0, SE_DACL_PROTECTED, SE_DACL_PROTECTED)
        })
    }
    // SetSecurityInfo obtains inherited entries from the parent. Passing
    // them as explicit entries would pin the parent's grants on the file.
    pub(crate) fn set_dacl(self, file: &std::fs::File, protected: bool) -> io::Result<()> {
        let acl = self.acl()?;
        let flag = if protected {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            for (index, entry) in self.access()?.entries.iter().enumerate().rev() {
                if entry.flags & INHERITED_ACE as u8 != 0 {
                    // SAFETY: self owns the validated ACL exclusively. Descending
                    // indices remain valid and no ACE pointers survive deletion.
                    check(unsafe { DeleteAce(acl, index as u32) })?;
                }
            }
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        // SAFETY: live WRITE_DAC handle and non-null ACL owned by self through
        // the call. Only the DACL is selected, even when it has zero entries.
        let rc = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | flag,
                null_mut(),
                null_mut(),
                acl,
                null_mut(),
            )
        };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        Ok(())
    }
    pub(crate) fn access(&self) -> io::Result<Access> {
        let (mut control, mut rev, mut defaulted, mut owner) = (0, 0, 0, null_mut());
        // SAFETY: live descriptor and distinct writable scalar outputs.
        check(unsafe { GetSecurityDescriptorControl(self.0.0, &mut control, &mut rev) })?;
        // SAFETY: the descriptor retains ownership of the returned SID.
        check(unsafe { GetSecurityDescriptorOwner(self.0.0, &mut owner, &mut defaulted) })?;
        // SAFETY: a non-null owner points into the system-provided descriptor.
        if owner.is_null() || unsafe { IsValidSid(owner) } == 0 {
            return Err(io::Error::other("Missing owner SID"));
        }
        // SAFETY: GetLengthSid counts bytes for this validated SID, copied while live.
        let owner =
            unsafe { std::slice::from_raw_parts(owner.cast::<u8>(), GetLengthSid(owner) as usize) }
                .to_vec();
        let acl = self.acl()?;
        // SAFETY: the validated ACL and its header live in self.
        let count = unsafe { (*acl).AceCount };
        let mut entries = Vec::with_capacity(count as usize);
        for i in 0..count {
            let ptr = self.ace(i.into())?;
            // SAFETY: GetAce returned an ACE header inside a validated ACL.
            let h = unsafe { ptr.read_unaligned() };
            let size = h.AceSize as usize;
            const OFFSET: usize = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
            const _: () = assert!(OFFSET == std::mem::offset_of!(ACCESS_DENIED_ACE, SidStart));
            if !matches!(
                u32::from(h.AceType),
                ACCESS_ALLOWED_ACE_TYPE | ACCESS_DENIED_ACE_TYPE
            ) || size < OFFSET + 8
            {
                return Err(io::Error::other("Unsupported access entry"));
            }
            // SAFETY: both supported ACE layouts have a mask after the header
            // and a variable SID at OFFSET. IsValidAcl checked the ACE extent.
            let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) };
            let sid = &bytes[OFFSET..];
            // SID header is eight bytes followed by SubAuthorityCount DWORDs.
            if sid.len() != 8 + 4 * usize::from(sid[1]) {
                return Err(io::Error::other("Invalid entry SID length"));
            }
            let mask = u32::from_le_bytes(bytes[4..OFFSET].try_into().unwrap());
            entries.push(Entry {
                kind: h.AceType,
                flags: h.AceFlags,
                mask,
                sid: sid.to_vec(),
            });
        }
        Ok(Access {
            owner,
            control,
            entries,
        })
    }
    pub(crate) fn verify(&self, handle: &impl AsRawHandle, kind: SE_OBJECT_TYPE) -> io::Result<()> {
        let expected = self.access()?;
        let actual = Self::read(handle, kind)?.access()?;
        if !expected.matches(
            &actual,
            kind == SE_FILE_OBJECT && expected.control & SE_DACL_PROTECTED != 0,
        ) {
            return Err(io::Error::other("Unexpected owner or access rules"));
        }
        Ok(())
    }
}

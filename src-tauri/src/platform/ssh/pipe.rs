//! Named pipes that only this Windows account can open.
use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const BUFFER: u32 = 256 * 1024;

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Lets in the signed-in user and Windows itself. Without it everybody on the
/// PC could read from a pipe.
pub(super) struct OwnerOnly(*mut c_void);

// SAFETY: the descriptor is never changed after it was made.
unsafe impl Send for OwnerOnly {}
unsafe impl Sync for OwnerOnly {}

impl OwnerOnly {
    pub(super) fn new() -> io::Result<Self> {
        let sddl = wide(&format!("D:P(A;;FA;;;SY)(A;;FA;;;{})", own_sid()?));
        let mut descriptor = ptr::null_mut();
        // SAFETY: a NUL-terminated text and a place for the result.
        let made = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        if made == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    pub(super) fn create(
        &self,
        options: &mut ServerOptions,
        name: &str,
    ) -> io::Result<NamedPipeServer> {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        };
        options.reject_remote_clients(true);
        // SAFETY: the attributes and the descriptor in them outlive the call.
        unsafe { options.create_with_security_attributes_raw(name, (&raw mut attributes).cast()) }
    }
}

impl Drop for OwnerOnly {
    fn drop(&mut self) {
        // SAFETY: made by Windows with LocalAlloc and freed once.
        unsafe { LocalFree(self.0) };
    }
}

fn own_sid() -> io::Result<String> {
    // SAFETY: every pointer is to a live local of the right size. The token is
    // closed by its owner, and the text is copied before it is freed.
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        // TOKEN_USER and the longest SID, aligned for the pointer in front.
        let mut buffer = [0_u64; 32];
        let mut length = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let length = (0..).take_while(|&n| *text.add(n) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(sid)
    }
}

/// A pipe for a standard handle of a child: our end, and the end it gets. Both
/// work with overlapped IO, which ssh.exe needs to read more than 2 KB at once.
pub(super) async fn for_child(
    security: &OwnerOnly,
    child_reads: bool,
) -> io::Result<(NamedPipeServer, OwnedHandle)> {
    let name = random_name()?;
    let ours = security.create(
        ServerOptions::new()
            .access_inbound(!child_reads)
            .access_outbound(child_reads)
            .first_pipe_instance(true)
            .max_instances(1)
            .in_buffer_size(BUFFER)
            .out_buffer_size(BUFFER),
        &name,
    )?;
    let access = if child_reads {
        GENERIC_READ
    } else {
        GENERIC_WRITE
    };
    // SAFETY: a NUL-terminated name; the handle is checked and owned once.
    let theirs = unsafe {
        let handle = CreateFileW(
            wide(&name).as_ptr(),
            access,
            FILE_SHARE_NONE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(handle)
    };
    ours.connect().await?;
    Ok((ours, theirs))
}

pub(super) fn random_name() -> io::Result<String> {
    // SAFETY: Windows makes the id and returns it by value.
    let id = unsafe { windows::Win32::System::Com::CoCreateGuid() }?;
    Ok(format!(r"\\.\pipe\projectpane-{:032x}", id.to_u128()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{
        Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SE_KERNEL_OBJECT,
        },
        DACL_SECURITY_INFORMATION,
    };

    /// Who may do what, in the short form of Windows.
    fn text_of(descriptor: *mut c_void) -> String {
        let mut text = ptr::null_mut();
        // SAFETY: a live descriptor and a place for the text, which is freed once.
        unsafe {
            let made = ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                ptr::null_mut(),
            );
            assert_ne!(made, 0);
            let length = (0..).take_while(|&n| *text.add(n) != 0).count();
            let access = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            access
        }
    }

    /// The same as Windows writes it. It has short names for some users, such
    /// as LA for the administrator every PC has.
    fn as_written(access: &str) -> String {
        let mut descriptor = ptr::null_mut();
        // SAFETY: a NUL-terminated text and a place for the result, which is freed
        // once.
        unsafe {
            let made = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(access).as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            );
            assert_ne!(made, 0);
            let access = text_of(descriptor);
            LocalFree(descriptor);
            access
        }
    }

    fn access(pipe: &NamedPipeServer) -> String {
        let mut descriptor = ptr::null_mut();
        // SAFETY: a live handle and a place for the result, which is freed once.
        unsafe {
            let failed = GetSecurityInfo(
                pipe.as_raw_handle(),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            );
            assert_eq!(failed, 0);
            let access = text_of(descriptor);
            LocalFree(descriptor);
            access
        }
    }

    #[tokio::test]
    async fn only_the_user_and_windows_may_open_a_pipe() {
        let security = OwnerOnly::new().unwrap();
        let wanted = as_written(&format!("D:P(A;;FA;;;SY)(A;;FA;;;{})", own_sid().unwrap()));
        for child_reads in [true, false] {
            let (ours, _theirs) = for_child(&security, child_reads).await.unwrap();
            assert_eq!(access(&ours), wanted);
        }
    }

    #[tokio::test]
    async fn a_pipe_for_a_child_goes_one_way_and_ends_with_either_end() {
        use std::{fs::File, io::Read};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let security = OwnerOnly::new().unwrap();
        let (mut ours, theirs) = for_child(&security, true).await.unwrap();
        ours.write_all("보냄".as_bytes()).await.unwrap();
        drop(ours);
        let read = tokio::task::spawn_blocking(move || {
            let mut text = [0; 6];
            let mut theirs = File::from(theirs);
            theirs.read_exact(&mut text).map(|()| text)
        });
        assert_eq!(&read.await.unwrap().unwrap(), "보냄".as_bytes());

        let (mut ours, theirs) = for_child(&security, false).await.unwrap();
        drop(theirs);
        assert_eq!(ours.read(&mut [0; 8]).await.unwrap_or(0), 0);
    }
}

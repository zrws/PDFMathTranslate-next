//! A provider can itself run an external translator. Include it in the
//! cancellation boundary before the worker receives any settings.
use anyhow::Result;
use tokio::process::{Child, Command};

#[cfg(unix)]
pub struct ProcessTree(libc::pid_t);
#[cfg(unix)]
impl ProcessTree {
    pub fn spawn(command: &mut Command) -> Result<(Child, Self)> {
        let child = command.process_group(0).spawn()?;
        let group = child.id().expect("newly spawned worker") as libc::pid_t;
        Ok((child, Self(group)))
    }
}
#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        // SAFETY: process_group(0) made this worker a new group leader.
        // Only use a negative group id, never our own group or all processes.
        if self.0 > 1 {
            unsafe {
                libc::kill(-self.0, libc::SIGKILL);
            }
        }
    }
}

#[cfg(windows)]
pub struct ProcessTree {
    _job: std::os::windows::io::OwnedHandle,
}
#[cfg(windows)]
impl ProcessTree {
    pub fn spawn(command: &mut Command) -> Result<(Child, Self)> {
        use std::{
            io,
            mem::{size_of_val, zeroed},
            os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
            ptr::null,
        };
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: new non-inheritable handle, owned exactly once; Windows
        // copies the limits before returning. Child waits for our bootstrap.
        unsafe {
            let raw = CreateJobObjectW(null(), null());
            if raw.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let job = OwnedHandle::from_raw_handle(raw);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&info) as u32,
            ) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            let child = command.spawn()?;
            if AssignProcessToJobObject(
                job.as_raw_handle(),
                child.raw_handle().expect("newly spawned worker"),
            ) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            Ok((child, Self { _job: job }))
        }
    }
}

#[cfg(not(any(windows, unix)))]
pub struct ProcessTree;
#[cfg(not(any(windows, unix)))]
impl ProcessTree {
    pub fn spawn(command: &mut Command) -> Result<(Child, Self)> {
        Ok((command.spawn()?, Self))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{process::Stdio, time::Duration};
    use tokio::{io::AsyncReadExt, time::timeout};

    #[tokio::test]
    async fn closing_group_stops_worker_and_descendants() -> Result<()> {
        let mut cmd = Command::new("/bin/sh");
        // The second process holds a copy of stdout. Killing just the
        // immediate child would leave the reader below waiting for EOF.
        cmd.args(["-c", "sleep 60 & printf r; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let (mut child, tree) = ProcessTree::spawn(&mut cmd)?;
        let mut stream = child.stdout.take().unwrap();
        let limit = Duration::from_secs(10);
        assert_eq!(timeout(limit, stream.read_u8()).await??, b'r');
        drop(tree);
        assert!(!timeout(limit, child.wait()).await??.success());
        assert_eq!(timeout(limit, stream.read(&mut [0u8])).await??, 0);
        Ok(())
    }
}
